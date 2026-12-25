use std::{fs, path::Path};

// On Linux a concurrent fork can inherit a writable descriptor from
// fs::copy until exec. The kernel then rejects the fixture's first exec
// with ETXTBSY. Open the destination in a child, outside the test runner.
// Keep a private inode so bundling and self-update cannot alter Cargo's binary.
pub fn copy_to(path: &Path) {
    copy_from(Path::new(env!("CARGO_BIN_EXE_roca")), path);
}

// Share Cargo's inode with a home that only runs the binary. A copy for every
// test home leaves gigabytes of dirty pages, and on ext4 an fsync from any
// process waits for them: a resident spent its whole startup in one. A test that
// writes to the binary calls copy_to first. Other systems keep the copy: Windows
// cannot delete a link to a running program.
#[allow(dead_code)]
pub fn link_to(path: &Path) {
    let source = Path::new(env!("CARGO_BIN_EXE_roca"));
    if !cfg!(target_os = "linux") || fs::hard_link(source, path).is_err() {
        copy_from(source, path);
    }
}

pub fn copy_from(source: &Path, path: &Path) {
    // The old file may be a link to Cargo's binary: replace it, never write to it.
    match fs::remove_file(path) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => panic!("replace {path:?}: {e}"),
        _ => (),
    }
    if cfg!(target_os = "linux") {
        let output = std::process::Command::new("/bin/cp")
            .arg(source)
            .arg(path)
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
    } else {
        fs::copy(source, path).unwrap();
    }
}

// Packaging tools live in the roca-tools workspace member, so Cargo does not
// provide CARGO_BIN_EXE_* for them. Build the real binary and return its path.
pub fn tool(name: &str) -> std::path::PathBuf {
    let cargo = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
    let mut build = std::process::Command::new(cargo);
    build.current_dir(env!("CARGO_MANIFEST_DIR")).args([
        "build",
        "--locked",
        "--offline",
        "-p",
        "roca-tools",
    ]);
    if cfg!(feature = "vector") {
        build.args(["--features", "roca/vector"]);
    }
    let output = build.args(["--bin", name]).output().unwrap();
    assert!(output.status.success(), "{output:?}");
    let exe = std::env::current_exe().unwrap();
    // target/<profile>/deps/<test> -> target/<profile>/<name>
    exe.parent()
        .unwrap()
        .parent()
        .unwrap()
        .join(format!("{name}{}", std::env::consts::EXE_SUFFIX))
}
