use std::{fs, path::Path};

// On Linux a concurrent fork can inherit a writable descriptor from
// fs::copy until exec. The kernel then rejects the fixture's first exec
// with ETXTBSY. Open the destination in a child, outside the test runner.
// Keep a private inode so bundling and self-update cannot alter Cargo's binary.
pub fn copy_to(path: &Path) {
    copy_from(Path::new(env!("CARGO_BIN_EXE_roca")), path);
}

pub fn copy_from(source: &Path, path: &Path) {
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
