//! Local HTTPS release channel. The core under test performs the download,
//! checksum validation, atomic replacement, and artifact refresh.
use super::resident::Process;
use super::*;
use std::{
    io::{BufRead, BufReader},
    os::unix::fs::symlink,
    process::Stdio,
};

struct Mirror {
    _server: Process,
    address: String,
    ca: PathBuf,
}
impl Mirror {
    fn new(h: &Home, tag: &str, asset: Option<&Path>) -> Self {
        let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/release_server.py");
        let mut c = Command::new("/usr/bin/python3");
        c.env_clear()
            .env("HOME", &h.0)
            .env("TMPDIR", h.path("tmp"))
            .current_dir(&h.0)
            .args(["-I", "-B"])
            .arg(script)
            .arg(tag)
            .stdout(Stdio::piped());
        if let Some(file) = asset {
            c.arg(file);
        }
        let mut server = Process(c.spawn().unwrap());
        let mut address = String::new();
        BufReader::new(server.0.stdout.take().unwrap())
            .read_line(&mut address)
            .unwrap();
        assert!(address.starts_with("https://127.0.0.1:"), "{address}");
        Self {
            _server: server,
            address: address.trim().to_owned(),
            ca: h.path("tls-ca.pem"),
        }
    }
    fn update(&self, h: &Home, args: &[&str]) -> Output {
        h.cmd(&["update", "--api", &self.address, "--repo", "example/roca"])
            .args(args)
            .env("SSL_CERT_FILE", &self.ca)
            .env("no_proxy", "127.0.0.1")
            .env("https_proxy", "http://127.0.0.1:1")
            .output()
            .unwrap()
    }
}

#[test]
fn update_examples() {
    let server = Home::new();
    let mirror = Mirror::new(&server, "v99.0.0", None);
    let (human, value) = paired(
        mirror.update(&prepared(), &["--check"]),
        mirror.update(&prepared(), &["--check", "--json"]),
    );
    has(&human, &["v99.0.0"]);
    assert_eq!(value["latest"], "v99.0.0");

    // skill.feature: register a removed prompt, an absent authorship hook
    // and an independently edited skill. Only the edit survives two updates.
    let h = prepared();
    for _ in 0..2 {
        h.ok(&["hooks", "install", "claude"]);
    }
    h.ok(&["skill", "install", "codex"]);
    let skill = h.file(
        ".codex/skills/roca/SKILL.md",
        skills::zoned("operator SYSTEM edit\n", ""),
    );
    h.file(CONFIG, h.read(CONFIG) + "artifact_refresh = true\n");
    let refresh = h.ok(&["_artifacts", "--executable", h.exe().to_str().unwrap()]);
    lacks(&refresh, &["\"missing\""]);
    let prompt = h.path(".roca/prompt.md");
    fs::remove_file(&prompt).unwrap();
    let other =
        r#"{"hooks":{"PreToolUse":[{"hooks":[{"type":"command","command":"other-tool"}]}]}}"#;
    let settings = h.file(".claude/settings.json", other);
    let current = Mirror::new(&h, VERSION, None);
    let first = current.update(&h, &[]);
    let registry = h.read(skills::REG);
    let entries = parse(&registry);
    let rows = entries["artifacts"].as_array().unwrap();
    assert!(!rows.iter().any(|r| r["path"] == json!(prompt)));
    assert!(
        rows.iter()
            .any(|r| r["kind"] == "hook" && r["path"] == json!(settings) && r["withdrawn"] == true)
    );
    let second = current.update(&h, &[]);
    let all1 = success(&first) + &stderr(&first);
    let all2 = success(&second) + &stderr(&second);
    for path in [&prompt, &settings] {
        let s = path.to_str().unwrap();
        assert_eq!(all1.matches(s).count(), 1, "{all1}");
        has(
            &stderr(&first),
            &[&format!(
                "{s} was removed after La Roca registered it and is no longer tracked"
            )],
        );
        lacks(&all2, &[s]);
    }
    lacks(&all2, &["roca hooks install claude"]);
    for out in [&first, &second] {
        has(
            &stderr(out),
            &[&format!("{} has edits in its SYSTEM zone", skill.display())],
        );
    }
    assert!(!prompt.exists());
    assert_eq!(fs::read_to_string(settings).unwrap(), other);
}

// Build the same CLI with an earlier version stamp without the optional native
// vector feature. Keep the project's manifest and lockfile and use cached crates.
fn earlier(h: &Home) -> PathBuf {
    let repo = Path::new(env!("CARGO_MANIFEST_DIR"));
    let target = h.path("previous/target");
    let r = Command::new(env!("CARGO"))
        .current_dir(&h.0)
        .args([
            "build",
            "--locked",
            "--offline",
            "--bin",
            "roca",
            "--manifest-path",
        ])
        .arg(repo.join("Cargo.toml"))
        .arg("--target-dir")
        .arg(&target)
        .env("ROCA_BUILD_VERSION", "v0.9.0")
        .env("ROCA_BUILD_DATE", "unknown")
        .env("ROCA_BUILD_COMMIT", "previous")
        .env("CARGO_PROFILE_DEV_DEBUG", "0")
        .env("TMPDIR", h.path("tmp"))
        .env_remove("CARGO_MAKEFLAGS")
        .env_remove("MAKEFLAGS")
        .env_remove("CARGO_ENCODED_RUSTFLAGS")
        .env_remove("RUSTFLAGS")
        .output()
        .unwrap();
    success(&r);
    target.join("debug/roca")
}

#[test]
fn TestReleaseUpgrades() {
    let build = Home::new();
    let previous = earlier(&build);
    shared_skill(&previous);
    tar_gz(&previous);
}

// The artefact is a .tar.gz: the update unpacks it in process, takes only the
// member named "roca" and installs it where the running binary lives.
fn tar_gz(previous: &Path) {
    let h = prepared();
    let published = h.path("release");
    fs::copy(h.exe(), &published).unwrap();
    bundle(&h, &published);
    let binary = fs::read(&published).unwrap();
    let archive = h.path("release.tar.gz");
    let mut tar = tar::Builder::new(flate2::write::GzEncoder::new(
        fs::File::create(&archive).unwrap(),
        flate2::Compression::fast(),
    ));
    let mut other = tar::Header::new_gnu();
    other.set_size(5);
    other.set_mode(0o644);
    other.set_cksum();
    tar.append_data(&mut other, "README", &b"other"[..])
        .unwrap();
    let mut member = tar::Header::new_gnu();
    member.set_size(binary.len() as u64);
    member.set_mode(0o755);
    member.set_cksum();
    tar.append_data(&mut member, "roca", &binary[..]).unwrap();
    tar.into_inner().unwrap().finish().unwrap();
    fs::copy(previous, h.exe()).unwrap();
    has(&h.ok(&["--version"]), &["roca v0.9.0 "]);
    let installed = fs::read(h.exe()).unwrap();

    // An archive with no "roca" inside is refused and nothing is replaced.
    let empty = h.path("empty.tar.gz");
    let mut tar = tar::Builder::new(flate2::write::GzEncoder::new(
        fs::File::create(&empty).unwrap(),
        flate2::Compression::fast(),
    ));
    tar.append_data(&mut other, "README", &b"other"[..])
        .unwrap();
    tar.into_inner().unwrap().finish().unwrap();
    let mut bad_crc = fs::read(&archive).unwrap();
    let crc = bad_crc.len() - 8;
    bad_crc[crc] ^= 1;
    let corrupt = h.file("corrupt.tar.gz", bad_crc);
    for (file, message) in [
        (&empty, "carries no \"roca\" inside it"),
        (&corrupt, "read the artefact"),
    ] {
        let mirror = Mirror::new(&h, VERSION, Some(file));
        has(&failure(&mirror.update(&h, &[])), &[message]);
        assert_eq!(fs::read(h.exe()).unwrap(), installed);
    }

    let mirror = Mirror::new(&h, VERSION, Some(&archive));
    let out = mirror.update(&h, &[]);
    let all = success(&out) + &stderr(&out);
    has(&all, &[&format!("roca {VERSION} installed at ")]);
    assert_eq!(fs::read(h.exe()).unwrap(), binary);
    assert_eq!(
        h.ok(&["--version"]).split_whitespace().nth(1),
        Some(VERSION)
    );
}

fn shared_skill(previous: &Path) {
    let h = prepared();
    let published = h.path("release");
    fs::copy(h.exe(), &published).unwrap();
    bundle(&h, &published);
    fs::copy(previous, h.exe()).unwrap();
    has(&h.ok(&["--version"]), &["roca v0.9.0 "]);
    let old = "Skill text from before either runtime was refreshed.\n";
    let shared = h.mkdir("shared-skill");
    let user = "Local instructions for both runtimes.\n";
    let file = h.file("shared-skill/SKILL.md", skills::zoned(old, user));
    let mut registry = parse(&h.read(skills::REG));
    for runtime in ["claude", "codex"] {
        let parent = h.mkdir(&format!(".{runtime}/skills"));
        let link = parent.join("roca");
        symlink(&shared, &link).unwrap();
        registry["artifacts"].as_array_mut().unwrap().push(json!({"kind":"skill","runtime":runtime,"path":link.join("SKILL.md"),"installed_version":"v0.9.0","system_sha256":digest(old),"format":"zoned-v1"}));
    }
    h.file(skills::REG, registry.to_string());
    h.ok(&["skill", "install", "codex"]);
    h.file(CONFIG, h.read(CONFIG) + "artifact_refresh = true\n");
    // The other runtime has a stale checksum. The shared file is already
    // current, so the update must touch only the registration.
    let before = file.metadata().unwrap().modified().unwrap();
    let mirror = Mirror::new(&h, VERSION, Some(&published));
    let out = mirror.update(&h, &[]);
    let all = success(&out) + &stderr(&out);
    has(&all, &[&format!("roca {VERSION} installed at ")]);
    lacks(&all, &["has edits in its SYSTEM zone"]);
    assert_eq!(file.metadata().unwrap().modified().unwrap(), before);
    assert_eq!(
        h.ok(&["--version"]).split_whitespace().nth(1),
        Some(VERSION)
    );
    let registry = parse(&h.read(skills::REG));
    for runtime in ["claude", "codex"] {
        let path = format!(".{runtime}/skills/roca/SKILL.md");
        let entry = registry["artifacts"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| {
                r["kind"] == "skill" && r["runtime"] == runtime && r["path"] == json!(h.path(&path))
            })
            .unwrap();
        assert_eq!(h.read(&path), skills::zoned(skills::PAYLOAD, user));
        assert_eq!(entry["installed_version"], VERSION);
        assert_eq!(entry["system_sha256"], digest(skills::PAYLOAD));
    }
}
