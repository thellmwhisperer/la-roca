//! Resolve an owner/repository to a checksummed archive. A repository
//! checkout is acceptable only for data-only packages.
use super::*;
use crate::update;
use std::{
    env,
    process::{Command, Stdio},
};

const LIMIT: usize = 256 << 20;
const PLATFORMS: [&str; 4] = ["darwin-arm64", "linux-x64", "linux-arm64", "windows-x64"];

pub(super) struct Scratch(pub(super) PathBuf);
impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
impl Scratch {
    fn create(root: &Path) -> Result<Self> {
        db::mkdir(root)?;
        let name = root.join(format!("source-{}", crate::audit::id()));
        fs::DirBuilder::new()
            .mode(0o700)
            .create(&name)
            .map_err(err)?;
        Ok(Self(name))
    }
}
fn repository(reference: &str) -> bool {
    reference
        .split_once('/')
        .is_some_and(|(a, b)| safe_name(a) && safe_name(b))
}
fn extract(bytes: &[u8], target: &Path) -> Result<()> {
    if bytes.len() > LIMIT {
        return Err(format!("archive expands beyond {LIMIT} bytes"));
    }
    let mut gzip = Command::new("/usr/bin/gzip")
        .arg("-dc")
        .env_remove("GZIP")
        .env_remove("GITHUB_TOKEN")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(err)?;
    let mut input = gzip.stdin.take().unwrap();
    let mut out = gzip.stdout.take().unwrap();
    std::thread::scope(|scope| {
        let writer = scope.spawn(move || input.write_all(bytes));
        let result = unpack(&mut out, target);
        if result.is_err() {
            let _ = gzip.kill();
        }
        drop(out);
        let status = gzip.wait().map_err(err)?;
        result?;
        writer
            .join()
            .map_err(|_| "gzip input interrupted")?
            .map_err(err)?;
        if !status.success() {
            return Err("open gzip stream: gzip: invalid header".into());
        }
        Ok(())
    })
}
fn field(b: &[u8]) -> Result<&str> {
    std::str::from_utf8(b.split(|&b| b == 0).next().unwrap_or_default()).map_err(err)
}
fn octal(b: &[u8]) -> Result<u64> {
    u64::from_str_radix(field(b)?.trim(), 8)
        .map_err(|_| "read tar stream: archive/tar: invalid tar header".into())
}
// PAX extended attributes are bytes and may include NULs or newlines.
// Interpret only the fields that affect the following regular file.
#[derive(Default)]
struct Pax {
    path: Option<String>,
    size: Option<u64>,
}
fn pax(mut bytes: &[u8]) -> Result<Pax> {
    const INVALID: &str = "read tar stream: archive/tar: invalid tar header";
    let mut fields = Pax::default();
    while !bytes.is_empty() {
        let space = bytes.iter().position(|&b| b == b' ').ok_or(INVALID)?;
        let length = std::str::from_utf8(&bytes[..space])
            .map_err(|_| INVALID)?
            .parse::<usize>()
            .map_err(|_| INVALID)?;
        let record = bytes
            .get(space + 1..length)
            .and_then(|line| line.strip_suffix(b"\n"))
            .ok_or(INVALID)?;
        let eq = record.iter().position(|&b| b == b'=').ok_or(INVALID)?;
        let value = &record[eq + 1..];
        match &record[..eq] {
            b"path" => {
                fields.path = Some(std::str::from_utf8(value).map_err(|_| INVALID)?.to_owned())
            }
            b"size" => {
                fields.size = Some(
                    std::str::from_utf8(value)
                        .map_err(|_| INVALID)?
                        .parse()
                        .map_err(|_| INVALID)?,
                )
            }
            b"" | b"linkpath" => return Err(INVALID.into()),
            key if key.starts_with(b"GNU.sparse.") => return Err(INVALID.into()),
            _ => (),
        }
        bytes = &bytes[length..];
    }
    Ok(fields)
}

// Extract to newly-created regular files only. Never ask tar to follow
// an archive path, interpret a link, or restore ownership.
fn unpack(input: &mut impl Read, target: &Path) -> Result<()> {
    let mut expanded = 0u64;
    let mut block = [0u8; 512];
    let mut next = None;
    let mut metadata_size = 0u64;
    for n in 0..=1024 {
        input.read_exact(&mut block).map_err(err)?;
        if block.iter().all(|&b| b == 0) {
            let mut tail = Vec::new();
            input.take(1 << 20).read_to_end(&mut tail).map_err(err)?;
            if next.is_some() || tail.len() >= 1 << 20 || tail.iter().any(|&b| b != 0) {
                return Err("read tar stream: invalid trailer".into());
            }
            return Ok(());
        }
        if n == 1024 {
            return Err("archive contains more than 1024 entries".into());
        }
        let checksum = octal(&block[148..156])?;
        block[148..156].fill(b' ');
        if block.iter().map(|&b| b as u64).sum::<u64>() != checksum {
            return Err("read tar stream: archive/tar: invalid tar header".into());
        }
        let size = octal(&block[124..136])?;
        if block[156] == b'x' {
            metadata_size = metadata_size.saturating_add(size);
            if next.is_some() || size > 1 << 20 || metadata_size > LIMIT as u64 {
                return Err("read tar stream: invalid PAX header".into());
            }
            let mut bytes = vec![0; (size as usize).next_multiple_of(512)];
            input.read_exact(&mut bytes).map_err(err)?;
            next = Some(pax(&bytes[..size as usize])?);
            continue;
        }
        let fields = next.take().unwrap_or_default();
        let raw = fields.path.as_deref().unwrap_or(field(&block[..100])?);
        let name = raw.strip_prefix("./").unwrap_or(raw);
        if block[156] == b'5' && matches!(name, "" | ".") {
            continue;
        }
        if !safe_file(name) || !field(&block[345..500])?.is_empty() {
            return Err(format!("entry {raw:?} is not a package-root file"));
        }
        if !matches!(block[156], b'0' | 0) {
            return Err(format!("entry {raw:?} is not a regular file"));
        }
        let size = fields.size.unwrap_or(size);
        expanded = expanded.saturating_add(size);
        if expanded > LIMIT as u64 {
            return Err(format!("archive expands beyond {LIMIT} bytes"));
        }
        let mode = if octal(&block[100..108])? & 0o111 != 0 {
            0o700
        } else {
            0o600
        };
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(mode)
            .open(target.join(name))
            .map_err(err)?;
        if io::copy(&mut input.take(size), &mut file).map_err(err)? != size {
            return Err(format!("extract file {name}: unexpected EOF"));
        }
        input
            .read_exact(&mut block[..(512 - size as usize % 512) % 512])
            .map_err(err)?;
    }
    unreachable!()
}

fn latest(api: &str, reference: &str) -> Result<Option<Value>> {
    let url = format!("{api}/repos/{reference}/releases/latest");
    match update::get(&url, reference, "latest release", false) {
        Ok(raw) => serde_json::from_slice(&raw).map(Some).map_err(err),
        Err(e) if e.contains("answered 404") => Ok(None),
        Err(e) => Err(e),
    }
}

fn published(
    api: &str,
    reference: &str,
    dir: &Path,
    release: Option<Value>,
    download: impl Fn(&Value) -> Result<Vec<u8>>,
) -> Result<bool> {
    let Some(found) = release else {
        return Ok(false);
    };
    let tag = text(&found, "tag_name");
    let assets = found["assets"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default();
    let matches = |asset: &Value, p: &str| {
        ["tar.gz", "tgz"]
            .iter()
            .any(|e| text(asset, "name").ends_with(&format!("-{p}.{e}")))
    };
    if !assets
        .iter()
        .any(|a| PLATFORMS.iter().any(|p| matches(a, p)))
    {
        return Ok(false);
    }
    let platform = update::platform(env::consts::OS, env::consts::ARCH)?;
    let repo = reference.rsplit('/').next().unwrap_or_default();
    let select = |name: &str| assets.iter().find(|a| a["name"] == name);
    let choices = assets
        .iter()
        .filter(|a| matches(a, platform))
        .collect::<Vec<_>>();
    let archive = [tag, tag.trim_start_matches('v')]
        .iter()
        .find_map(|v| select(&format!("{repo}-{v}-{platform}.tar.gz")))
        .or_else(|| {
            if choices.len() == 1 {
                Some(choices[0])
            } else {
                choices
                    .iter()
                    .copied()
                    .find(|a| text(a, "name").starts_with(&format!("{repo}-")))
            }
        })
        .ok_or_else(|| format!("release {tag} publishes no plugin archive for {platform}"))?;
    let sums = select(SUMS).ok_or_else(|| {
        format!("release {tag} publishes no checksums.txt: nothing is installed unverified")
    })?;
    for asset in [archive, sums] {
        if update::origin(api).is_none()
            || update::origin(text(asset, "url")) != update::origin(api)
        {
            return Err("the release asset URL must use the selected HTTPS release origin".into());
        }
    }
    let payload = download(archive)?;
    let checksums = download(sums)?;
    let name = text(archive, "name");
    update::verify(&payload, &checksums, name)?;
    extract(&payload, dir).map_err(|e| format!("extract plugin release archive {name}: {e}"))?;
    Ok(true)
}

pub(super) fn resolve(reference: &str, api: &str, remote: &str, paths: &Paths) -> Result<Scratch> {
    if !repository(reference) {
        return Err("the release repository must have the shape owner/name".into());
    }
    let scratch = Scratch::create(&env::temp_dir())?;
    let api = api.trim_end_matches('/');
    populate(
        &scratch.0,
        paths,
        reference,
        || {
            published(
                api,
                reference,
                &scratch.0,
                latest(api, reference)?,
                |asset| update::download(api, reference, asset),
            )
        },
        || {
            let out = Command::new("git")
                .args(["clone", "--depth", "1", "--", remote])
                .arg(&scratch.0)
                .env_remove("GITHUB_TOKEN")
                .output()
                .map_err(err)?;
            if !out.status.success() {
                return Err(format!(
                    "clone plugin source {reference}: exit status {}: {}",
                    out.status.code().unwrap_or(1),
                    String::from_utf8_lossy(&out.stderr).trim()
                ));
            }
            Ok(())
        },
    )?;
    Ok(scratch)
}

fn populate(
    dir: &Path,
    paths: &Paths,
    reference: &str,
    fetch: impl FnOnce() -> Result<bool>,
    checkout: impl FnOnce() -> Result<()>,
) -> Result<()> {
    if !fetch()? {
        checkout()?;
        let candidate = Package::inspect(dir.to_str().ok_or("invalid source path")?, paths)?;
        if candidate.receipt["risk"] != "data-only" {
            let mut message = format!(
                "{reference} published no plugin release archive; the repository tree is only a fallback for a release-less data-only plugin"
            );
            if env::var("GITHUB_TOKEN")
                .unwrap_or_default()
                .trim()
                .is_empty()
            {
                message.push_str("; if the repository is private, export GITHUB_TOKEN with a token that can read its releases");
            }
            return Err(message);
        }
    }
    Ok(())
}
// A direct archive may follow HTTP(S) redirects. It has no relationship
// to the release API and must never receive its credentials.
fn download(url: &str) -> Result<Vec<u8>> {
    let mut command = Command::new("/usr/bin/curl");
    command.args([
        "-q",
        "-sS",
        "--globoff",
        "--proto",
        "=http,https",
        "--location",
        "--max-redirs",
        "9",
        "--max-time",
        "60",
        "--max-filesize",
        &LIMIT.to_string(),
        "--write-out",
        "%{http_code}",
    ]);
    if let Some(ca) = env::var_os("SSL_CERT_FILE") {
        command.arg("--cacert").arg(ca);
    }
    let result = command
        .args(["--url", url])
        .env_remove("GITHUB_TOKEN")
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("download plugin archive: {e}"))?;
    if !result.status.success() || result.stdout.len() < 3 {
        let message = String::from_utf8_lossy(&result.stderr);
        return Err(format!("download plugin archive: {}", message.trim()));
    }
    let mut bytes = result.stdout;
    let status = bytes.split_off(bytes.len() - 3);
    if status[0] != b'2' {
        let reason = match status.as_slice() {
            b"400" => " Bad Request",
            b"401" => " Unauthorized",
            b"403" => " Forbidden",
            b"404" => " Not Found",
            b"500" => " Internal Server Error",
            _ => "",
        };
        return Err(format!(
            "download plugin archive: server returned {}{reason}",
            String::from_utf8_lossy(&status)
        ));
    }
    Ok(bytes)
}

fn remote_url(reference: &str, api: &str) -> Result<String> {
    if !repository(reference) {
        return Err("the release repository must have the shape owner/name".into());
    }
    if update::origin(api).is_none()
        || api.contains('%')
        || api.contains("/./")
        || api.trim_start_matches("https://").contains("//")
    {
        return Err("the release API mirror must be an https base URL without credentials, query, or fragment".into());
    }
    Ok(format!("https://github.com/{reference}.git"))
}
pub(super) fn inspect(reference: &str, paths: &Paths) -> Result<Package> {
    let reference = reference.trim();
    let path = Path::new(reference);
    let path_name = reference
        .split(['?', '#'])
        .next()
        .unwrap_or_default()
        .to_ascii_lowercase();
    let archive = path_name.ends_with(".tar.gz") || path_name.ends_with(".tgz");
    let (label, scratch) = if archive && path.is_file() {
        let scratch = Scratch::create(&env::temp_dir())?;
        let full = fs::canonicalize(path).map_err(err)?;
        let mut bytes = Vec::new();
        open(&full)?
            .take(LIMIT as u64 + 1)
            .read_to_end(&mut bytes)
            .map_err(err)?;
        extract(&bytes, &scratch.0)
            .map_err(|e| format!("extract plugin archive {}: {e}", full.display()))?;
        (full.display().to_string(), scratch)
    } else if archive && (reference.starts_with("https://") || reference.starts_with("http://")) {
        let scratch = Scratch::create(&env::temp_dir())?;
        extract(&download(reference)?, &scratch.0)
            .map_err(|e| format!("extract plugin archive {reference}: {e}"))?;
        (reference.to_string(), scratch)
    } else if !path.exists() && repository(reference) {
        let mut api = env::var("ROCA_GITHUB_API").unwrap_or_default();
        if api.is_empty() {
            api = "https://api.github.com".to_string()
        }
        let remote = remote_url(reference, &api)?;
        (
            reference.to_string(),
            resolve(reference, &api, &remote, paths)?,
        )
    } else {
        return Package::inspect(reference, paths);
    };
    let mut package = Package::inspect(scratch.0.to_str().ok_or("invalid source path")?, paths)?;
    package.scratch = Some(scratch);
    package.receipt["source"] = json!(label);
    Ok(package)
}

#[cfg(all(test, unix))]
#[path = "../../tests/port/sources.rs"]
mod contract;
