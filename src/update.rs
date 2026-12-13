//! HTTPS channel, authenticated only through stdin. Check both the staging
//! file and the file in its final location before discarding the old binary.
use crate::{Invocation, Paths, VERSION, capture, distribution, print_json};
use roca::platform::fs::OpenOptionsExt;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    env, fs,
    io::{ErrorKind, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
};
mod summary;
type Result<T> = std::result::Result<T, String>;
const MAX: usize = 256 << 20;
fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}
pub(crate) fn platform(os: &str, cpu: &str) -> Result<&'static str> {
    match (os, cpu) {
        ("macos" | "darwin", "aarch64" | "arm64") => Ok("darwin-arm64"),
        ("linux", "x86_64" | "amd64") => Ok("linux-x64"),
        ("linux", "aarch64" | "arm64") => Ok("linux-arm64"),
        ("windows", "x86_64" | "amd64") => Ok("windows-x64"),
        _ => Err(format!(
            "there is no published artefact for {os}/{cpu}: the release channel builds darwin-arm64, linux-x64, linux-arm64 and windows-x64"
        )),
    }
}
fn artifact(version: &str, platform: &str) -> String {
    format!(
        "roca-{version}-{platform}{}",
        if platform.starts_with("windows") {
            ".exe"
        } else {
            ""
        }
    )
}
pub(crate) fn origin(url: &str) -> Option<&str> {
    let host = url.strip_prefix("https://")?.split('/').next()?;
    (!host.is_empty()
        && !url.contains(['@', '?', '#', '\\', '\r', '\n', ' '])
        && !url.contains("/../"))
    .then_some(host)
}
pub(crate) fn get(url: &str, repo: &str, what: &str, asset: bool) -> Result<Vec<u8>> {
    Channel::new(false).get(url, repo, what, asset)
}
struct Channel {
    curl: PathBuf,
    token: String,
    bounded: bool,
}
impl Channel {
    fn new(bounded: bool) -> Self {
        Self {
            curl: "/usr/bin/curl".into(),
            token: env::var("GITHUB_TOKEN").unwrap_or_default(),
            bounded,
        }
    }
    fn get(&self, url: &str, repo: &str, what: &str, asset: bool) -> Result<Vec<u8>> {
        if repo.trim().is_empty() {
            return Err("name a release repository with --repo owner/name".into());
        }
        let accept = if asset {
            "application/octet-stream"
        } else {
            "application/vnd.github+json"
        };
        let mut curl = Command::new(&self.curl);
        curl.args([
            "-q",
            "-sS",
            "--globoff",
            "--proto",
            "=https",
            "--max-time",
            "60",
            "--max-filesize",
            "268435456",
            "--write-out",
            "%{http_code}",
            "-H",
            &format!("Accept: {accept}"),
        ]);
        if let Some(path) = env::var_os("SSL_CERT_FILE") {
            curl.arg("--cacert").arg(path);
        }
        if asset {
            curl.args([
                "--location",
                "--proto-redir",
                "=https",
                "--max-redirs",
                if self.bounded { "3" } else { "9" },
            ]);
        }
        let token = &self.token;
        if token.contains(['\r', '\n']) {
            return Err("invalid release credential".into());
        }
        if !token.is_empty() {
            curl.args(["-H", "@-"]);
        }
        let mut child = curl
            .arg("--url")
            .arg(url)
            .env_remove("GITHUB_TOKEN")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(err)?;
        if !token.is_empty() {
            writeln!(child.stdin.take().unwrap(), "Authorization: Bearer {token}").map_err(err)?
        }
        let out = child.wait_with_output().map_err(err)?;
        if asset && self.bounded && out.status.code() == Some(47) {
            return Err(
                "release channel refused more than 3 redirects. Nothing was replaced".into(),
            );
        }
        if !out.status.success() || out.stdout.len() < 3 {
            if asset {
                return Err(format!(
                    "download {what}: the transfer was cut. Nothing was replaced: {}",
                    String::from_utf8_lossy(&out.stderr).trim()
                ));
            }
            return Err(format!(
                "ask the release channel: Get {url:?}: {}",
                String::from_utf8_lossy(&out.stderr).trim()
            ));
        }
        let mut bytes = out.stdout;
        let status = bytes.split_off(bytes.len() - 3);
        match status.as_slice() {
            b"200" => (),
            b"404" if token.is_empty() => {
                return Err(format!(
                    "the release channel answered 404 for {what}: if the repository is private, export GITHUB_TOKEN with a token that can read it"
                ));
            }
            b"404" => {
                return Err(format!(
                    "the release channel answered 404 for {what}: the credential travelled with the request, so either {repo} does not publish that or the token cannot read it"
                ));
            }
            _ => {
                return Err(format!(
                    "the release channel answered {} for {what}",
                    String::from_utf8_lossy(&status)
                ));
            }
        }
        if bytes.len() > MAX {
            return Err(format!(
                "{what} is larger than the {MAX} bytes this version will download. Nothing was replaced"
            ));
        }
        Ok(bytes)
    }
    fn download(&self, base: &str, repo: &str, file: &Value) -> Result<Vec<u8>> {
        let url = file["url"].as_str().unwrap_or("");
        if origin(url) != origin(base) {
            return Err("the release asset URL must use the selected HTTPS release origin".into());
        }
        let name = file["name"].as_str().unwrap_or("");
        let data = self.get(url, repo, name, true)?;
        let size = file["size"].as_u64().unwrap_or_default();
        if size > 0 && size != data.len() as u64 {
            return Err(format!(
                "{name} came down {} bytes and the channel declared {size}: the transfer was cut. Nothing was replaced",
                data.len()
            ));
        }
        Ok(data)
    }
}
pub(crate) fn download(base: &str, repo: &str, file: &Value) -> Result<Vec<u8>> {
    Channel::new(false).download(base, repo, file)
}
pub(crate) fn verify(data: &[u8], sums: &[u8], file: &str) -> Result<()> {
    for line in String::from_utf8_lossy(sums).lines() {
        let f = line.split_whitespace().collect::<Vec<_>>();
        if f.len() != 2
            || Path::new(f[1].trim_start_matches('*')).file_name() != Some(file.as_ref())
        {
            continue;
        }
        let hash = format!("{:x}", Sha256::digest(data));
        if !f[0].eq_ignore_ascii_case(&hash) {
            return Err(format!(
                "the checksum of {file} does not match: the channel published {} and what came down is {hash}. Nothing was replaced",
                f[0]
            ));
        }
        return Ok(());
    }
    Err(format!(
        "checksums.txt has no line for {file}: nothing was replaced"
    ))
}
fn replace(path: &Path, raw: &[u8], name: &str, tag: &str) -> Result<()> {
    replace_with(path, raw, name, tag, |program| Command::new(program))
}
fn replace_with(
    path: &Path,
    raw: &[u8],
    name: &str,
    tag: &str,
    command: impl Fn(&Path) -> Command,
) -> Result<()> {
    let dir = path.parent().ok_or("no release directory")?;
    // Only collect known staging names. A failed rollback may have left
    // the operator's sole copy of the previous binary in this directory.
    #[cfg(unix)]
    let _guard = {
        let directory = fs::File::open(dir).map_err(err)?;
        directory
            .try_lock()
            .map_err(|e| format!("cannot lock {}: {e}. Nothing was replaced", dir.display()))?;
        directory
    };
    let temporary = regex::Regex::new(r"^\.roca-update(-[0-9]+|\.qf_[0-9a-f]{16,24})$").unwrap();
    for entry in fs::read_dir(dir).into_iter().flatten().flatten() {
        if entry.path() != path
            && entry.file_type().is_ok_and(|t| t.is_file())
            && temporary.is_match(&entry.file_name().to_string_lossy())
        {
            let _ = fs::remove_file(entry.path());
        }
    }
    let staged = dir.join(format!(".roca-update.{}", crate::audit::id()));
    let previous = dir.join(format!(".roca-update.{}.previous", crate::audit::id()));
    if previous.exists() {
        return Err(format!(
            "a previous binary is kept at {}",
            previous.display()
        ));
    }
    let mut f = fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .mode(0o755)
        .open(&staged)
        .map_err(|e| {
            format!(
                "cannot stage update in {}: {e}. Nothing was replaced",
                dir.display()
            )
        })?;
    let result = (|| {
        if name.ends_with(".tar.gz") {
            // Stream exactly the named member to an already-open file.
            let mut tar = Command::new("/usr/bin/tar")
                .args(["-xzOf", "-", "roca"])
                .stdin(Stdio::piped())
                .stdout(Stdio::from(f))
                .stderr(Stdio::piped())
                .spawn()
                .map_err(err)?;
            tar.stdin.take().unwrap().write_all(raw).map_err(err)?;
            if !tar.wait_with_output().map_err(err)?.status.success() {
                return Err(format!("the artefact {name} carries no \"roca\" inside it"));
            }
        } else {
            f.write_all(raw).map_err(err)?;
            f.sync_all().map_err(err)?;
            drop(f)
        }
        let version = |file: &Path| -> Result<()> {
            // A concurrent fork can retain the staged writer until exec, even
            // after this process closes it. Retry only a refused spawn, never
            // a running probe or plugin installation. Total sleep is 255 ms.
            let mut delays = [1, 2, 4, 8, 16, 32, 64, 128].into_iter();
            let child = loop {
                let start = command(file)
                    .arg("--version")
                    .stdin(Stdio::null())
                    .stdout(Stdio::piped())
                    .stderr(Stdio::piped())
                    .spawn();
                match start {
                    Err(e) if e.kind() == ErrorKind::ExecutableFileBusy => {
                        let Some(ms) = delays.next() else {
                            return Err(err(e));
                        };
                        std::thread::sleep(std::time::Duration::from_millis(ms));
                    }
                    other => break other.map_err(err)?,
                }
            };
            let answer = child.wait_with_output().map_err(err)?;
            if !answer.status.success() {
                return Err(format!(
                    "exit status {}: {}",
                    answer.status.code().unwrap_or(1),
                    String::from_utf8_lossy(&answer.stderr).trim()
                ));
            }
            Ok(())
        };
        version(&staged).map_err(|e| {
            format!("the downloaded binary does not answer: {e}. Nothing was replaced")
        })?;
        fs::rename(path, &previous).map_err(err)?;
        let install = (|| {
            fs::rename(&staged, path).map_err(err)?;
            version(path)?;
            let answer = command(path)
                .args(["_install-bundled-plugins", "--json"])
                .env("ROCA_PREFIX", dir)
                .output()
                .map_err(err)?;
            let text = String::from_utf8_lossy(&answer.stderr);
            if !answer.status.success() && !text.contains("unknown command") {
                return Err(format!(
                    "roca {tag} bundled plugins could not be placed: exit status {}: {}",
                    answer.status.code().unwrap_or(1),
                    text.trim()
                ));
            }
            Ok(())
        })();
        if let Err(e) = install {
            let reason = if fs::rename(&previous, path).is_ok() {
                ". The previous one is back".into()
            } else {
                format!(
                    ". Your previous binary is kept at {}: put it back at {} yourself",
                    previous.display(),
                    path.display()
                )
            };
            return Err(format!(
                "the new binary stopped answering once in place: {e}{reason}"
            ));
        }
        fs::remove_file(&previous).map_err(err)
    })();
    let _ = fs::remove_file(staged);
    result
}
struct Source {
    repo: String,
    api: String,
    bounded: bool,
}
fn source(
    cli: &Invocation,
    cfg: &toml::Table,
    get: impl Fn(&str) -> Option<String>,
) -> Result<Source> {
    let setting = |flag: &str, key: &str, base: &str| {
        cli.flag(flag)
            .map(str::to_owned)
            .filter(|s| !s.is_empty())
            .or_else(|| get(key).filter(|v| !v.is_empty()))
            .unwrap_or_else(|| base.to_owned())
    };
    let repo = setting(
        "repo",
        "ROCA_REPO",
        cfg.get("defaults")
            .and_then(|s| s.get("release_repo"))
            .and_then(|v| v.as_str())
            .unwrap_or("thellmwhisperer/la-roca"),
    );
    let api = setting("api", "ROCA_GITHUB_API", "https://api.github.com");
    if repo.split('/').count() != 2
        || repo.split('/').any(|p| {
            matches!(p, "" | "." | "..")
                || !p
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b))
        })
    {
        return Err("the release repository must have the shape owner/name".into());
    }
    if origin(&api).is_none()
        || api[8..].contains("//")
        || api.split('/').any(|s| matches!(s, "." | ".."))
    {
        return Err("the release API mirror must be an https base URL without credentials, query, or fragment".into());
    }
    let bounded = cfg
        .get("features")
        .and_then(|f| f.get("release_redirects"))
        .and_then(toml::Value::as_bool)
        .unwrap_or(false);
    Ok(Source { repo, api, bounded })
}
fn release_build(version: &str) -> bool {
    regex::Regex::new(r"^v?[0-9]+\.[0-9]+\.[0-9]+$")
        .unwrap()
        .is_match(version)
}
fn replacement_allowed(version: &str, tag: &str) -> Result<()> {
    if release_build(version) {
        return Ok(());
    }
    Err(format!(
        "this build is {version}, which is not a published release, so `roca update` will not replace it. {tag} is published: install it with install.sh, or build from a clean release tag"
    ))
}
fn capability_command(installed: &Path, db: &Path) -> Command {
    let mut cmd = Command::new(installed);
    cmd.args(["_capabilities", "--json", "--db-path"]).arg(db);
    cmd
}
fn count(v: &Value) -> Result<u64> {
    v["pending"]
        .as_u64()
        .ok_or_else(|| "missing pending count in capability response".to_owned())
}
fn pending_line(n: u64) -> String {
    let label = if n == 1 {
        "capability needs"
    } else {
        "capabilities need"
    };
    format!("{n} new {label} a look: run `roca doctor`")
}

pub fn run(cli: &Invocation, p: &Paths) -> Result<()> {
    let cfg = crate::db::config_toml(p)?;
    let Source { repo, api, bounded } = source(cli, &cfg, |key| env::var(key).ok())?;
    let (spec, what) = if let Some(tag) = cli.flag("version").filter(|s| !s.is_empty()) {
        (format!("tags/{tag}"), format!("release {tag}"))
    } else {
        ("latest".to_owned(), "the latest release".to_owned())
    };
    let data = get(
        &format!("{}/repos/{repo}/releases/{spec}", api.trim_end_matches('/')),
        &repo,
        &what,
        false,
    )?;
    let release: Value = serde_json::from_slice(&data).map_err(|e| {
        format!(
            "the channel's answer is not a release: {}",
            crate::memory::json_error(&String::from_utf8_lossy(&data), e)
        )
    })?;
    let tag = release["tag_name"]
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or_else(|| format!("the channel published no version at {repo}/releases/{spec}"))?;
    let platform = platform(env::consts::OS, env::consts::ARCH)?;
    let current = tag == VERSION;
    let check = cli.has("check");
    let mut line = if current {
        format!("roca {VERSION} is already the latest version")
    } else {
        format!("roca {VERSION} is installed; {tag} is published. Run `roca update` to replace it")
    };
    let mut report = json!({"updated":false,"version":VERSION,"latest":tag,"reason":if current{"already at the latest version"}else{"a newer version is published"}});
    if !check {
        replacement_allowed(VERSION, tag)?;
        let installed = match cli.flag("binary") {
            Some(path) => PathBuf::from(path),
            None => env::current_exe().map_err(err)?,
        }
        .canonicalize()
        .map_err(err)?;
        if !current {
            let name = artifact(tag, platform);
            let find = |name: &str| {
                release["assets"]
                    .as_array()?
                    .iter()
                    .find(|f| f["name"] == name || f["name"] == format!("{name}.tar.gz"))
            };
            let asset = find(&name).ok_or_else(|| {
                format!("release {tag} publishes no artefact {name} for this platform")
            })?;
            let sums = find("checksums.txt").ok_or_else(|| {
                format!("release {tag} publishes no checksums.txt: nothing is installed unverified")
            })?;
            for a in [asset, sums] {
                if origin(a["url"].as_str().unwrap_or("")) != origin(&api) {
                    return Err(
                        "the release asset URL must use the selected HTTPS release origin".into(),
                    );
                }
            }
            let channel = Channel::new(bounded);
            let payload = channel.download(&api, &repo, asset)?;
            let found = asset["name"].as_str().unwrap();
            verify(&payload, &channel.download(&api, &repo, sums)?, found)?;
            replace(&installed, &payload, found, tag)?;
            report = json!({"updated":true,"version":tag,"previous":VERSION,"binary":installed});
            line = format!(
                "roca {tag} installed at {} (was {VERSION})",
                installed.display()
            );
        }
        // Ask the installed version about its own artifacts and capabilities.
        // When already current no subprocess is needed for either answer.
        let force = cli.has("force-artifacts");
        let mut pending = None;
        if current {
            match crate::session::skills::artifacts::refresh_report(p, force) {
                Ok(info) => report["artifacts"] = info,
                Err(e) => eprintln!("warning: registered artifacts could not be checked: {e}"),
            }
        } else {
            let run = |command: &mut Command| -> Result<Value> {
                let result = command.output().map_err(err)?;
                if !result.status.success() {
                    return Err(format!("exit status {}", result.status.code().unwrap_or(1)));
                }
                serde_json::from_slice(&result.stdout).map_err(err)
            };
            let mut refresh = Command::new(&installed);
            refresh
                .args(["_artifacts", "--json", "--db-path"])
                .arg(&p.db)
                .arg("--executable")
                .arg(&installed);
            if force {
                refresh.arg("--force");
            }
            match run(&mut refresh) {
                Ok(info) => report["artifacts"] = info,
                Err(e) => {
                    eprintln!("warning: the new binary could not refresh registered artifacts: {e}")
                }
            }
            let result = run(&mut capability_command(&installed, &p.db)).and_then(|v| count(&v));
            match result {
                Ok(n) => pending = Some(n),
                Err(e) => {
                    eprintln!("warning: the new binary could not count capability proposals: {e}")
                }
            }
        }
        let n = match pending {
            Some(n) => n,
            None => distribution::pending(p)?["pending"]
                .as_u64()
                .unwrap_or_default(),
        };
        report["capability_proposals"] = json!(n);
        if !cli.has("json") {
            println!("{line}");
            if let Some(info) = report.get("artifacts") {
                let (lines, warnings) = summary::artifacts(info);
                for line in lines {
                    println!("{line}");
                }
                for line in warnings {
                    eprintln!("{line}");
                }
            }
            println!("{}", pending_line(n));
            return Ok(());
        }
    }
    report.as_object_mut().unwrap().sort_keys();
    capture(&report);
    if cli.has("json") {
        print_json(&report)
    } else {
        println!("{line}")
    }
    Ok(())
}

#[cfg(test)]
#[test]
fn published_names() {
    let names = [
        ("darwin", "arm64"),
        ("linux", "amd64"),
        ("linux", "arm64"),
        ("windows", "amd64"),
    ]
    .map(|(os, cpu)| artifact("v9.8.7", platform(os, cpu).unwrap()));
    assert_eq!(
        names,
        [
            "roca-v9.8.7-darwin-arm64",
            "roca-v9.8.7-linux-x64",
            "roca-v9.8.7-linux-arm64",
            "roca-v9.8.7-windows-x64.exe"
        ]
    );
}

#[cfg(all(test, unix))]
#[path = "../tests/port/swap.rs"]
mod swap_contract;

#[cfg(all(test, unix))]
#[path = "../tests/port/channel.rs"]
mod channel_contract;

#[cfg(test)]
#[path = "../tests/cli/update.rs"]
mod cli_update;
