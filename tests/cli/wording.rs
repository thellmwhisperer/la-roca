use super::*;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashSet};
type Terms = BTreeMap<usize, HashSet<[u8; 32]>>;
fn terms(manifest: bool) -> Terms {
    let mut raw = vec![
        (
            7,
            "2780b8eef998d6eaca5dbfe00e4043e626c79bc214195e1848af17a85d51519c",
        ),
        (
            7,
            "85ae1f03a63b435779b620be486c44c6c00b1c05119d777812129495b7f3fcd9",
        ),
        (
            8,
            "012fb99445b8720cab416e6f6d64c74c52904a27fcd74110c76eb1947faa73cd",
        ),
        (
            9,
            "6accd937d574615b71052b44f5df52a368034ab02198eff32d7212c64597608d",
        ),
        (
            8,
            "85707e2f9af7ce7ba04fba7bf95f559b6e2a87f5dfb18182553d9bb4dc34f482",
        ),
        (
            10,
            "fed758ce995c9a6706884ca28bbae8b94b406d0fb9b04b03eed9db17bda10939",
        ),
        (
            11,
            "7c54ce7909371ad25942beb9605e46e93e72635a7b6b3b53c9f6a458e942424c",
        ),
        (
            9,
            "0d7b01056c6dfd002ed80f90c355f50818ccf09eba6ec034ed316b627db58e3c",
        ),
        (
            4,
            "311fe3feed16b9cd8df0f8b1517be5cb86048707df4889ba8dc37d4d68866d02",
        ),
        (
            11,
            "65d91fda76fddba9fef2be5d135859ed5b4ba67d06fc6d824ae6c3e2eb81c964",
        ),
        (
            10,
            "def818538973d347ed9e659ce6853acd03990325249f45b7a93be413c0dd9752",
        ),
        (
            10,
            "a3a986080d63e70e8cf8a74556be320771fe374ff55d392c41c8f376ae6137a0",
        ),
        (
            10,
            "a1b2aab7bfa97e163a31d29858a3b97ec214eacd580c5348b8d47f8f17cbd0b6",
        ),
        (
            9,
            "a31f2e7f9f19a43bf20212a590f331382cd99750c335e110db8825c09363a25c",
        ),
        (
            5,
            "3608e4bd0e693177369e17f48cdf750eb962b86aaac1bf6b50c7a46d52f7d94b",
        ),
    ];
    if manifest {
        raw.extend([
            (
                5,
                "1b32c28cb38c05480eccc1bd60ff97029b57a05c96718b96dad7e9d84894f549",
            ),
            (
                6,
                "dd56de4137951d9c92681b03416ec15f886b4482a27e3a517d32f085244cbe5d",
            ),
            (
                8,
                "c53b5446a3cb2fe4501f964a9bc9c398db54f09963c3a0362b025b297c3c2eb5",
            ),
            (
                8,
                "3bed2cb3a3acf7b6a8ef408420cc682d5520e26976d354254f528c965612054f",
            ),
            (
                7,
                "3e44fb009899c0f900c1e74cd803b171d70a5d799d2cc933898d78e8d5fc17ca",
            ),
        ]);
    }
    let mut by_size = Terms::new();
    for (size, hex) in raw {
        let sum = std::array::from_fn(|i| u8::from_str_radix(&hex[2 * i..2 * i + 2], 16).unwrap());
        by_size.entry(size).or_default().insert(sum);
    }
    by_size
}
fn check(file: &Path, groups: &Terms) {
    let bytes = fs::read(file).unwrap();
    if bytes.contains(&0) {
        return;
    }
    let text = String::from_utf8_lossy(&bytes).to_lowercase();
    for (&size, sums) in groups {
        for (offset, bytes) in text.as_bytes().windows(size).enumerate() {
            let item: [u8; 32] = Sha256::digest(bytes).into();
            assert!(
                !sums.contains(&item),
                "private vocabulary in {file:?} at byte {offset}"
            );
        }
    }
}
fn product(dir: &Path, files: &mut Vec<PathBuf>) {
    for entry in fs::read_dir(dir).unwrap() {
        let entry = entry.unwrap();
        let p = entry.path();
        let kind = entry.file_type().unwrap();
        if kind.is_dir() {
            if matches!(
                entry.file_name().to_str(),
                Some(
                    ".git"
                        | ".tmp"
                        | ".worktrees"
                        | "bin"
                        | "dist"
                        | "vendor"
                        | "node_modules"
                        | ".opencode"
                        | ".claude"
                        | ".scratch"
                        | "target"
                        | "tests"
                )
            ) && !p.ends_with("src/bin")
            {
                continue;
            }
            product(&p, files);
        } else if kind.is_file()
            && ![".git", "CHANGELOG.md", ".atm.yaml", "scripts/deliver.sh"]
                .iter()
                .any(|name| p.ends_with(name))
        {
            files.push(p);
        }
    }
}
#[test]
fn TestProductVocabularyIsFreeOfInternalRoles() {
    let mut files = Vec::new();
    let groups = terms(false);
    product(Path::new(env!("CARGO_MANIFEST_DIR")), &mut files);
    assert!(files.iter().any(|f| f.ends_with("src/main.rs")));
    let next = AtomicUsize::new(0);
    std::thread::scope(|scope| {
        for _ in 0..4 {
            scope.spawn(|| {
                while let Some(file) = files.get(next.fetch_add(1, Ordering::Relaxed)) {
                    check(file, &groups);
                }
            });
        }
    });
}
#[test]
fn TestAgentPluginPackageMatchesThePublicContract() {
    let plugin = parse(include_str!("../../plugin.json"));
    let release = parse(include_str!("../../.release-please-manifest.json"));
    assert_eq!(
        plugin["$schema"],
        "https://agent-plugins.org/schemas/1.0.0/plugin.schema.json"
    );
    assert_eq!(plugin["name"], "roca");
    assert_eq!(plugin["version"], release["."]);
    assert!(!plugin["description"].as_str().unwrap().is_empty());
    let mcp = parse(include_str!("../../mcp.json"));
    assert_eq!(
        mcp["$schema"],
        "https://agent-plugins.org/schemas/1.0.0/mcp.schema.json"
    );
    let server = &mcp["mcpServers"]["roca"];
    assert_eq!(server["type"], "stdio");
    assert_eq!(server["command"], "roca");
    assert_eq!(server["args"], json!(["mcp", "serve"]));
    for file in ["plugin.json", "mcp.json"] {
        check(
            &Path::new(env!("CARGO_MANIFEST_DIR")).join(file),
            &terms(true),
        );
    }
}
