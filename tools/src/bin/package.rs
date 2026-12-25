//! Build the executable plugin directory consumed by the release installer.
use roca::platform::fs::{DirBuilderExt, OpenOptionsExt};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::{env, fs, io::Write, path::Path};
type Result<T> = std::result::Result<T, String>;
fn write(path: &Path, bytes: &[u8], mode: u32) -> Result<()> {
    fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .mode(mode)
        .open(path)
        .and_then(|mut f| f.write_all(bytes))
        .map_err(|e| format!("write {}: {e}", path.display()))
}
fn package(binary: &str, output: &str, version: &str, os: &str) -> Result<()> {
    if [binary, output, version, os]
        .iter()
        .any(|s| s.trim().is_empty())
    {
        return Err("binary, out, version, and target OS are required".into());
    }
    let name = if os == "windows" {
        "roca-vector.exe"
    } else {
        "roca-vector"
    };
    let dir = Path::new(output);
    if dir.is_symlink() {
        return Err("package output may not be a symlink".into());
    }
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)
        .map_err(|e| e.to_string())?;
    let dir = dir.canonicalize().map_err(|e| e.to_string())?;
    if dir.parent().is_none() {
        return Err("package output may not be a filesystem root".into());
    }
    let mut previous = vec![];
    for item in fs::read_dir(&dir).map_err(|e| e.to_string())? {
        let item = item.map_err(|e| e.to_string())?;
        if !item.file_type().is_ok_and(|t| t.is_file())
            || ![name, "plugin.json", "checksums.txt"]
                .iter()
                .any(|v| item.file_name() == *v)
        {
            return Err(format!(
                "package output contains an unmanaged entry {}",
                item.path().display()
            ));
        }
        previous.push(item.path());
    }
    let exe = fs::read(binary).map_err(|e| format!("open binary: {e}"))?;
    let metadata = format!(
        "{:#}\n",
        json!({"kind":"executable","name":"roca-vector","schema":1,"state_directory":"state","version":version})
    );
    for file in previous {
        fs::remove_file(file).map_err(|e| e.to_string())?
    }
    write(&dir.join(name), &exe, 0o700)?;
    write(&dir.join("plugin.json"), metadata.as_bytes(), 0o600)?;
    let sums = format!(
        "{:x}  plugin.json\n{:x}  {name}\n",
        Sha256::digest(metadata),
        Sha256::digest(exe)
    );
    write(&dir.join("checksums.txt"), sums.as_bytes(), 0o600)
}
fn run() -> Result<()> {
    let mut args = env::args().skip(1);
    let (mut binary, mut output, mut version, mut os) = (
        String::new(),
        String::new(),
        "dev".into(),
        env::consts::OS.to_owned(),
    );
    while let Some(arg) = args.next() {
        let (key, value) = arg
            .split_once('=')
            .map_or_else(|| (arg.as_str(), args.next()), |(k, v)| (k, Some(v.into())));
        let target = match key.trim_start_matches('-') {
            "binary" => &mut binary,
            "out" => &mut output,
            "version" => &mut version,
            "target-os" => &mut os,
            _ => return Err(format!("flag provided but not defined: {key}")),
        };
        *target = value.ok_or_else(|| format!("flag needs an argument: {key}"))?;
    }
    package(&binary, &output, &version, &os)
}
fn main() {
    if let Err(e) = run() {
        eprintln!("error: {e}");
        std::process::exit(1)
    }
}
