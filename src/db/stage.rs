//! Temporary plugin directories belong to a single writer. Their newest
//! descendant, not just the directory mtime, determines when they are stale.
use super::*;

use std::{
    collections::BTreeMap,
    fs::{File, OpenOptions, TryLockError},
    io::{Read, Seek, SeekFrom},
    time::SystemTime,
};

use roca::VECTOR_PROGRAM as PROGRAM;
const VECTOR: &str = "roca-vector";
const PLUGINS: [&str; 4] = ["roca-ops", "roca-corpus", "roca-cron", VECTOR];
const MAX_AGE: Duration = Duration::from_secs(3600);

#[derive(Default)]
struct Inventory {
    bytes: u64,
    latest: Option<SystemTime>,
    directories: Vec<(PathBuf, SystemTime)>,
}
impl Inventory {
    fn add(&mut self, path: &Path) -> io::Result<()> {
        let meta = fs::symlink_metadata(path)?;
        let time = meta.modified()?;
        self.latest = self.latest.max(Some(time));
        if meta.is_dir() {
            self.directories.push((path.to_owned(), time));
            for entry in fs::read_dir(path)? {
                self.add(&entry?.path())?;
            }
        } else {
            self.bytes += meta.len();
        }
        Ok(())
    }
}

fn cause(action: &str, path: &Path, e: &io::Error) -> String {
    let msg = e.to_string();
    let detail = msg
        .split(" (os error")
        .next()
        .unwrap_or_default()
        .to_lowercase();
    format!("{action} {}: {detail}", path.display())
}
// After a failed recursive removal, report the deepest surviving child.
// Do not traverse symlinks or make a second destructive attempt.
fn leftover(path: &Path) -> PathBuf {
    if !path.is_symlink()
        && let Ok(dir) = fs::read_dir(path)
        && let Some(child) = dir.flatten().map(|e| e.path()).min()
    {
        return leftover(&child);
    }
    path.to_owned()
}
fn same(file: &File, path: &Path) -> bool {
    roca::still_same(file, path).unwrap_or(false)
}
fn inspect(path: &Path, remove: bool) -> Option<Value> {
    let mut report = Inventory::default();
    let mut issue = report.add(path).err().map(|e| cause("read", path, &e));
    if report.latest?.elapsed().ok()? <= MAX_AGE {
        return None;
    }
    let held = path.join(".held");
    let _guard = match OpenOptions::new()
        .read(true)
        .write(true)
        .custom_flags(roca::NOFOLLOW)
        .open(&held)
    {
        Ok(file) => match file.try_lock() {
            Ok(()) if same(&file, &held) => Some(file),
            Ok(()) | Err(TryLockError::WouldBlock) => return None,
            Err(TryLockError::Error(e)) => {
                issue = Some(cause("lock", &held, &e));
                None
            }
        },
        Err(e) if e.kind() == io::ErrorKind::NotFound => None,
        Err(e) => {
            issue = Some(cause("open", &held, &e));
            None
        }
    };
    if issue.is_none() && remove {
        if let Err(e) = fs::remove_dir_all(path) {
            // A partial removal can change mtimes. Preserve the original age
            // so subsequent doctor calls continue to explain the failure.
            for (dir, time) in &report.directories {
                if let Ok(handle) = File::open(dir) {
                    let _ = handle.set_modified(*time);
                }
            }
            issue = Some(cause("unlinkat", &leftover(path), &e));
            report = Inventory::default();
            let _ = report.add(path);
        } else {
            return None;
        }
    }
    Some(
        json!({"path":path,"bytes":report.bytes,"cause":issue.unwrap_or_else(||"read-only mode".into())}),
    )
}
pub(super) fn sweep(root: &Path, name: &str, remove: bool) -> Vec<Value> {
    let entries = match fs::read_dir(root) {
        Ok(entries) => entries,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return vec![],
        Err(e) => return vec![json!({"path":root,"bytes":0,"cause":cause("read",root,&e)})],
    };
    let prefixes = [
        format!(".{name}-schema-preflight-"),
        format!(".{name}-bundle-"),
    ];
    let mut paths = entries
        .flatten()
        .filter(|e| {
            e.file_type().is_ok_and(|kind| kind.is_dir())
                && prefixes
                    .iter()
                    .any(|prefix| e.file_name().to_string_lossy().starts_with(prefix))
        })
        .map(|e| e.path())
        .collect::<Vec<_>>();
    paths.sort();
    paths
        .into_iter()
        .filter_map(|path| inspect(&path, remove))
        .collect()
}
pub fn plugin_staging(paths: &Paths, read_only: bool) -> Vec<Value> {
    PLUGINS
        .into_iter()
        .flat_map(|name| sweep(&paths.plugins, name, !read_only))
        .collect()
}

pub(super) fn payload() -> Res<Vec<u8>> {
    let mut file = File::open(env::current_exe().map_err(err)?).map_err(err)?;
    read_payload(&mut file)
}
fn read_payload(file: &mut File) -> Res<Vec<u8>> {
    const MISSING: &str = "running roca binary does not carry a bundled vector executable";
    let mut trailer = [0; 56];
    let end = file.seek(SeekFrom::End(-56)).map_err(|_| MISSING)?;
    file.read_exact(&mut trailer).map_err(err)?;
    let size = u64::from_le_bytes(trailer[16..24].try_into().unwrap());
    if trailer[..16] != *b"ROCA_VECTOR_V1\0\0" || size == 0 || size > end {
        return Err(MISSING.into());
    }
    file.seek(SeekFrom::Start(end - size)).map_err(err)?;
    let mut body = vec![0; usize::try_from(size).map_err(err)?];
    file.read_exact(&mut body).map_err(err)?;
    if Sha256::digest(&body)[..] != trailer[24..] {
        return Err("bundled vector executable checksum mismatch".into());
    }
    Ok(body)
}

pub(super) fn lock_file(path: &Path, busy: &str) -> Res<File> {
    let file = roca::index_lock::open(path).map_err(err)?;
    match file.try_lock() {
        Ok(()) if same(&file, path) => Ok(file),
        Err(TryLockError::Error(e)) => Err(err(e)),
        _ => Err(busy.to_owned()),
    }
}

// A reused PID is not evidence that a previous worker is still running.
#[cfg(target_os = "macos")]
fn start_id(pid: i32) -> Option<String> {
    use std::ffi::c_void;
    unsafe extern "C" {
        fn sysctlnametomib(name: *const i8, mib: *mut i32, size: *mut usize) -> i32;
        fn sysctl(
            mib: *mut i32,
            n: u32,
            out: *mut c_void,
            len: *mut usize,
            new: *mut c_void,
            size: usize,
        ) -> i32;
    }
    let mut mib = [0; 8];
    let mut count = mib.len() - 1;
    // sysctlnametomib writes at most count integers, reserving one PID slot.
    if unsafe { sysctlnametomib(c"kern.proc.pid".as_ptr(), mib.as_mut_ptr(), &mut count) } != 0 {
        return None;
    }
    mib[count] = pid;
    let mut info = [0u8; 1024];
    let mut n = info.len();
    // Darwin kinfo_proc starts with p_starttime, a 64-bit timeval.
    if unsafe {
        sysctl(
            mib.as_mut_ptr(),
            (count + 1) as u32,
            info.as_mut_ptr().cast(),
            &mut n,
            std::ptr::null_mut(),
            0,
        )
    } != 0
    {
        return None;
    }
    if n == 0 {
        return Some(String::new());
    }
    if n < 12 {
        return None;
    }
    let secs = i64::from_ne_bytes(info[..8].try_into().ok()?);
    let micros = i32::from_ne_bytes(info[8..12].try_into().ok()?);
    Some((secs * 1_000_000_000 + i64::from(micros) * 1000).to_string())
}
#[cfg(target_os = "linux")]
fn start_id(pid: i32) -> Option<String> {
    let stat = match fs::read_to_string(format!("/proc/{pid}/stat")) {
        Ok(s) => s,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Some(String::new()),
        Err(_) => return None,
    };
    let ticks = stat.rsplit_once(')')?.1.split_whitespace().nth(19)?;
    let boot = fs::read_to_string("/proc/sys/kernel/random/boot_id").ok()?;
    Some(format!("{}:{ticks}", boot.trim()))
}
#[cfg(windows)]
use roca::platform::process_start as start_id;

struct Worker {
    path: PathBuf,
    claim: File,
    _index: Option<File>,
}
impl Drop for Worker {
    fn drop(&mut self) {
        if same(&self.claim, &self.path) {
            let _ = fs::remove_file(&self.path);
        }
    }
}
fn reserve(state: &Path) -> Res<Option<Worker>> {
    if state.parent().is_some_and(Path::is_symlink) {
        return Err(format!(
            "vector state path {} is not a directory",
            state.display()
        ));
    }
    if !state.exists() {
        return Ok(None);
    }
    if !state.is_dir() || state.is_symlink() {
        return Err(format!(
            "vector state path {} is not a directory",
            state.display()
        ));
    }
    let path = state.join(".worker");
    for _ in 0..2 {
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&path)
        {
            Ok(file) => {
                let mut worker = Worker {
                    path,
                    claim: file,
                    _index: None,
                };
                writeln!(worker.claim, "{}", std::process::id()).map_err(err)?;
                worker.claim.sync_all().map_err(err)?;
                let lock = state.join("vector.db.index.lock");
                worker._index = Some(lock_file(
                    &lock,
                    &format!(
                        "vector index is active at {}; retry the update after it finishes",
                        lock.display()
                    ),
                )?);
                return Ok(Some(worker));
            }
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
                let mut file = OpenOptions::new()
                    .read(true)
                    .custom_flags(roca::NOFOLLOW)
                    .open(&path)
                    .map_err(err)?;
                let mut text = String::new();
                file.read_to_string(&mut text).map_err(err)?;
                let fields = text.split_whitespace().collect::<Vec<_>>();
                let stale = if let [pid, _, identity] = fields.as_slice()
                    && let Ok(pid) = pid.parse::<i32>()
                    && pid > 0
                {
                    start_id(pid).is_some_and(|current| current != *identity)
                } else {
                    file.metadata()
                        .and_then(|m| m.modified())
                        .ok()
                        .and_then(|t| t.elapsed().ok())
                        .is_some_and(|age| age >= Duration::from_secs(300))
                };
                if !stale || !same(&file, &path) {
                    return Err(format!(
                        "an active vector worker holds {}; retry the update after it finishes",
                        state.display()
                    ));
                }
                fs::remove_file(&path).map_err(err)?;
            }
            Err(e) => return Err(format!("reserve vector worker state: {e}")),
        }
    }
    Err("vector worker claim changed while it was inspected".into())
}

fn existing_vector(dir: &Path) -> Res<Option<Value>> {
    if !dir.exists() {
        return Ok(None);
    }
    let unmanaged = || {
        format!(
            "the bundled {VECTOR} plugin cannot replace an unmanaged directory at {}",
            dir.display()
        )
    };
    if dir.is_symlink() {
        return Err(unmanaged());
    }
    let manifest: Value = fs::read(dir.join(".roca-plugin.json"))
        .ok()
        .and_then(|raw| serde_json::from_slice(&raw).ok())
        .ok_or_else(unmanaged)?;
    if !matches!(manifest["name"].as_str(), Some(VECTOR | "vector"))
        || manifest["source"] != "bundled:roca"
    {
        return Err(format!(
            "the bundled {VECTOR} plugin collides with an installation from {}",
            manifest["source"]
        ));
    }
    let files: BTreeMap<String, String> =
        serde_json::from_value(manifest["files"].clone()).map_err(err)?;
    if manifest["checksum"] != bundles::package_hash(&files) {
        return Err(format!(
            "verify bundled {VECTOR} plugin: invalid package checksum"
        ));
    }
    for name in ["plugin.json", "rides.toml", PROGRAM] {
        let path = dir.join(name);
        if name == "rides.toml" && manifest["name"] == "vector" && !files.contains_key(name) {
            continue;
        }
        if path.is_symlink() {
            return Err(unmanaged());
        }
        let hash = bundles::digest(fs::read(path).map_err(err)?);
        if files.get(name) != Some(&hash) {
            return Err(format!(
                "verify bundled {VECTOR} plugin: checksum mismatch for {name}"
            ));
        }
    }
    Ok(Some(manifest))
}
fn executable(path: &Path, bytes: &[u8]) -> Res<()> {
    save(path, bytes)?;
    #[cfg(windows)]
    return Ok(());
    #[cfg(unix)]
    fs::set_permissions(path, fs::Permissions::from_mode(0o700)).map_err(err)
}
fn install_vector(dir: &Path, bin: &Path, body: &[u8]) -> Res<Value> {
    let plugin = json!({"kind":"executable","name":VECTOR,"schema":1,"state_directory":"state","version":crate::VERSION});
    let text = format!("{plugin:#}\n");
    let rides = include_bytes!("schema/rides.toml");
    let files = BTreeMap::from([
        ("plugin.json".to_owned(), bundles::digest(&text)),
        ("rides.toml".to_owned(), bundles::digest(rides)),
        (PROGRAM.to_owned(), bundles::digest(body)),
    ]);
    let sums = files
        .iter()
        .map(|(n, sum)| format!("{sum}  {n}\n"))
        .collect::<String>();
    let manifest = json!({"schema":1,"name":VECTOR,"source":"bundled:roca","version":crate::VERSION,
        "checksum":bundles::package_hash(&files),"kind":"executable","risk":"executable","custody":false,
        "executable":bin,"executable_file":PROGRAM,"state_directory":"state","files":files});
    save(&dir.join("plugin.json"), text)?;
    save(&dir.join("rides.toml"), rides)?;
    executable(&dir.join(PROGRAM), body)?;
    save(&dir.join("checksums.txt"), sums)?;
    save(&dir.join(".roca-plugin.json"), format!("{manifest:#}\n"))?;
    mkdir(&dir.join("state"))?;
    Ok(manifest)
}

fn check_executable(bin: &Path, old: Option<&Value>, candidate: &Value) -> Res<()> {
    let Some(previous) = old else {
        if bin.is_symlink() || bin.exists() {
            return Err(format!(
                "refusing to overwrite existing executable {}",
                bin.display()
            ));
        }
        return Ok(());
    };
    if previous["version"] == candidate["version"]
        && [
            "kind",
            "state_directory",
            "executable_file",
            "checksum",
            "files",
        ]
        .iter()
        .any(|key| previous[*key] != candidate[*key])
    {
        return Err(format!(
            "bundled plugin {VECTOR} version {} differs from its installed payload",
            crate::VERSION
        ));
    }
    let installed = previous["executable"].as_str().unwrap_or_default();
    if Path::new(installed) != bin {
        return Err(format!(
            "plugin executable path {installed} is outside the configured executable directory"
        ));
    }
    if bin.is_symlink()
        || (bin.exists()
            && bundles::digest(fs::read(bin).map_err(err)?) != previous["files"][PROGRAM])
    {
        return Err(format!(
            "plugin executable {} changed since install; refusing to overwrite or delete it",
            bin.display()
        ));
    }
    Ok(())
}

fn place(paths: &Paths) -> Res<()> {
    let bin_dir = env::var_os("ROCA_PREFIX")
        .filter(|x| !x.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| paths.home.join(".local/bin"));
    place_with(paths, &bin_dir, payload)
}
pub(super) fn place_with(
    paths: &Paths,
    bin_dir: &Path,
    payload: impl FnOnce() -> Res<Vec<u8>>,
) -> Res<()> {
    let root = &paths.plugins;
    let recovery = root.join(".roca-ops.recovery");
    if let Err(e) = fs::symlink_metadata(&recovery)
        && e.kind() != io::ErrorKind::NotFound
    {
        return Err(format!(
            "inspect update recovery tombstone: {}",
            cause("lstat", &recovery, &e)
        ));
    }
    mkdir(root)?;
    // Check that the very first data package can be staged before
    // acquiring any vector claims or publishing files.
    let probe = root.join(format!(".roca-ops-bundle-{}", std::process::id()));
    fs::DirBuilder::new()
        .mode(0o700)
        .create(&probe)
        .map_err(|e| format!("stage bundled plugin: {}", cause("mkdir", &probe, &e)))?;
    fs::remove_dir(&probe).map_err(err)?;
    let data = [bundles::OPS, bundles::CORPUS, bundles::CRON];
    for bundle in data {
        crate::packages::recovery::recover(root, bundle.name)?;
    }
    bundles::preflight(paths, &data)?;
    sweep(root, VECTOR, true);
    let _relocation = lock_file(
        &root.join(".roca-vector.relocation.lock"),
        "vector state is active; retry the update after vector commands finish",
    )?;
    let mut workers = ["vector", VECTOR, ".roca-vector.previous"]
        .into_iter()
        .map(|name| reserve(&root.join(name).join("state")))
        .collect::<Res<Vec<_>>>()?;
    let vector = root.join(VECTOR);
    let legacy = root.join("vector");
    if legacy.exists() && vector.exists() {
        return Err("both vector and roca-vector are installed".into());
    }
    let previous = if legacy.exists() { &legacy } else { &vector };
    let old = existing_vector(previous)?;
    let bin = bin_dir.join(PROGRAM);
    let body = payload().map_err(|e| format!("read bundled {VECTOR} executable: {e}"))?;
    // Verify the envelope, worker ownership, and managed targets before
    // installing any database. An unbundled development build stops above.
    let stage = root.join(format!(".{VECTOR}-bundle-{}", std::process::id()));
    fs::DirBuilder::new()
        .mode(0o700)
        .create(&stage)
        .map_err(err)?;
    let result = (|| {
        let _lock = lock_file(&stage.join(".held"), "plugin staging is held")?;
        let candidate = install_vector(&stage, &bin, &body)?;
        check_executable(&bin, old.as_ref(), &candidate)?;
        for bundle in data {
            bundles::ensure_for_install(paths, bundle, true)?;
        }
        mkdir(bin_dir)?;
        fs::remove_file(stage.join(".held")).map_err(err)?;
        let same_version = old.as_ref().is_some_and(|v| v["version"] == crate::VERSION);
        if legacy.exists() {
            // Keep the old manifest and index together until publication succeeds.
            if old.as_ref().is_none_or(|v| v["name"] != "vector") {
                return Err("unexpected legacy vector manifest".into());
            }
            fs::rename(&legacy, &vector).map_err(err)?;
            if let Err(e) = executable(&bin, &body) {
                fs::rename(&vector, &legacy).map_err(err)?;
                return Err(e);
            }
            if let Some(claim) = &mut workers[0] {
                claim.path = vector.join("state/.worker");
            }
            install_vector(&vector, &bin, &body)?;
        } else if old.is_none() {
            fs::rename(&stage, &vector).map_err(err)?;
        } else if !same_version {
            // Keep the installed state directory (including its index) intact.
            install_vector(&vector, &bin, &body)?;
        }
        if workers[0].is_none() && (!same_version || !bin.exists()) {
            executable(&bin, &body)?;
        }
        registry(paths).map_err(|e| format!("refresh vector declarations: {e}"))
    })();
    let _ = fs::remove_dir_all(&stage);
    result
}

// This internal command is the release installer even when ordinary
// application reads use read-only mode.
pub fn install_bundles(paths: &Paths, _read_only: bool, as_json: bool) -> Res<()> {
    let installed = !paths.home.as_os_str().is_empty();
    let report = if installed {
        place(paths)?;
        crate::mcp::retire(paths);
        let plugins = PLUGINS.map(|name| {
            json!({"name":name,"resident":matches!(name,"roca-ops"|"roca-corpus"),
            "risk":if name==VECTOR{"executable"}else{"data-only"},"version":crate::VERSION})
        });
        json!({"installed":true,"plugins":plugins})
    } else {
        json!({"installed":false,"plugins":PLUGINS,"reason":"no home directory"})
    };
    crate::capture(&report);
    if as_json {
        crate::print_json(&report);
    } else if installed {
        println!("bundled plugins roca-ops, roca-corpus, roca-cron and roca-vector installed");
    } else {
        println!("no home directory: bundled plugins were not placed");
    }
    Ok(())
}

#[cfg(all(test, unix))]
#[path = "../../tests/port/staging.rs"]
mod contract;
