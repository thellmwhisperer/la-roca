//! Stage a model release. A local source is always read-only and is verified
//! before any artifact becomes visible in the destination.
use sha2::{Digest, Sha256};
use std::{env, fs, io, path::Path, process::Command};
const TAG: &str = "models-v1";
const FILE: &str = "nomic-embed-text-v2-moe.f16.gguf";
const LICENSE: &str = "LICENSE-model.txt";
const MODEL_SHA: &str = "a5db3381f2e514d3490a3a31fe70eb1a65e95016c85c6c2c23223b810806594f";
const LICENSE_SHA: &str = "cfc7749b96f63bd31c3c42b5c471bf756814053e847c10f3eb003417bc523d30";
type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
struct Asset<'a> {
    name: &'a str,
    local: Option<std::ffi::OsString>,
    url: &'a str,
    size: u64,
    sha: &'a str,
}
fn stage(dir: &Path, spec: &Asset) -> Result<()> {
    let Asset {
        name,
        ref local,
        url,
        size,
        sha,
    } = *spec;
    let dest = dir.join(name);
    let mut out = fs::File::create_new(&dest)?;
    if let Some(path) = local {
        io::copy(&mut fs::File::open(path)?, &mut out)?;
    } else {
        let status = Command::new("curl")
            .args([
                "-q",
                "--proto",
                "=https",
                "--proto-redir",
                "=https",
                "-fsSL",
                "--max-filesize",
                &size.to_string(),
                url,
            ])
            .stdout(out)
            .status()?;
        if !status.success() {
            return Err(format!("fetch {name}: {status}").into());
        }
    }
    let mut hash = Sha256::new();
    if io::copy(&mut fs::File::open(dest)?, &mut hash)? != size
        || format!("{:x}", hash.finalize()) != sha
    {
        return Err(
            format!("release asset {name} did not match its pinned size and SHA-256").into(),
        );
    }
    Ok(())
}
fn validate_tag(tag: &str) -> Result<()> {
    if tag != TAG {
        return Err(format!("model release tag is {tag:?}, want {TAG:?}").into());
    }
    Ok(())
}
fn run() -> Result<()> {
    let (mut tag, mut output) = (String::new(), String::new());
    let mut args = env::args().skip(1);
    while let Some(arg) = args.next() {
        let (key, value) = arg
            .split_once('=')
            .map_or_else(|| (arg.as_str(), args.next()), |(k, v)| (k, Some(v.into())));
        let target = match key.trim_start_matches('-') {
            "tag" => &mut tag,
            "out" => &mut output,
            _ => return Err(format!("flag provided but not defined: {key}").into()),
        };
        *target = value.ok_or("missing flag value")?
    }
    validate_tag(&tag)?;
    if output.is_empty() {
        return Err("--out is required".into());
    }
    publish(
        Path::new(&output),
        &[
            Asset {
                name: FILE,
                local: env::var_os("ROCA_RELEASE_MODEL"),
                url: &format!(
                    "https://huggingface.co/nomic-ai/nomic-embed-text-v2-moe-GGUF/resolve/main/{FILE}"
                ),
                size: 957680480,
                sha: MODEL_SHA,
            },
            Asset {
                name: LICENSE,
                local: env::var_os("ROCA_RELEASE_LICENSE"),
                url: "https://www.apache.org/licenses/LICENSE-2.0.txt",
                size: 11358,
                sha: LICENSE_SHA,
            },
        ],
    )?;
    println!("model release: {TAG}\nasset: {FILE}\nlicense: {LICENSE}\nchecksums: checksums.txt");
    Ok(())
}
fn publish(out: &Path, assets: &[Asset]) -> Result<()> {
    fs::create_dir_all(out)?;
    let dir = out.join(format!(".model-release-{}", std::process::id()));
    fs::create_dir(&dir)?;
    let result = (|| -> Result<()> {
        let mut sums = String::new();
        for asset in assets {
            stage(&dir, asset)?;
            sums += &format!("{}  {}\n", asset.sha, asset.name);
        }
        fs::write(dir.join("checksums.txt"), sums)?;
        for name in assets.iter().map(|a| a.name).chain(["checksums.txt"]) {
            fs::rename(dir.join(name), out.join(name))?
        }
        Ok(())
    })();
    let _ = fs::remove_dir_all(&dir);
    result
}
#[cfg(test)]
#[path = "../../../tests/port/model.rs"]
mod contract;
#[cfg(test)]
#[path = "../../../tests/port/lab.rs"]
mod lab;
fn main() {
    if let Err(e) = run() {
        eprintln!("error: {e}");
        std::process::exit(1)
    }
}
