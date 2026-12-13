//! Keep the llama context on a single owner thread. A slow open, decode or
//! cancellation must never free the native context under a running call.
use super::setup;
use std::{
    ffi::{CStr, CString, c_char, c_void},
    path::{Path, PathBuf},
    ptr,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};
type Result<T> = std::result::Result<T, String>;
unsafe extern "C" {
    fn roca_llama_open(
        path: *const c_char,
        threads: i32,
        layers: i32,
        accelerated: *mut i32,
        error: *mut *mut c_char,
    ) -> *mut c_void;
    fn roca_llama_embed(
        handle: *mut c_void,
        text: *const c_char,
        len: usize,
        embedding: *mut *mut f32,
        dim: *mut i32,
        tokens: *mut i32,
        error: *mut *mut c_char,
    ) -> i32;
    fn roca_llama_close(handle: *mut c_void);
    fn roca_llama_release(memory: *mut c_void);
    fn roca_llama_request_abort();
    fn roca_llama_clear_abort();
}
fn selected(layers: i32, accelerated: bool) -> (&'static str, &'static str) {
    match (layers > 0, accelerated) {
        (false, _) => ("cpu", ""),
        (true, true) => ("metal", ""),
        _ => ("cpu", "accelerator unavailable"),
    }
}
pub struct Policy {
    layers: i32,
    reason: &'static str,
}
impl Policy {
    pub fn reader() -> Self {
        Self {
            layers: if cfg!(target_os = "macos") { 99 } else { 0 },
            reason: "",
        }
    }
    pub fn writer(bulk: bool, args: &[String]) -> Self {
        let env = std::env::var("ROCA_VECTOR_WRITER_GPU").unwrap_or_default();
        Self::resolve(cfg!(target_os = "macos"), bulk, args, &env)
    }
    fn resolve(available: bool, bulk: bool, args: &[String], env: &str) -> Self {
        if !available {
            return Self {
                layers: 0,
                reason: "",
            };
        }
        let flag = args.iter().rev().find_map(|a| {
            if a == "--accelerate" {
                Some("true")
            } else {
                a.strip_prefix("--accelerate=")
            }
        });
        let (layers, reason) = match flag.unwrap_or(env).trim().to_ascii_lowercase().as_str() {
            "1" | "true" | "on" | "yes" => (99, "operator requested accelerator"),
            "0" | "false" | "off" | "no" => (0, "operator requested cpu"),
            _ if bulk => (99, "bulk build default"),
            _ => (0, "indexing leaves the accelerator for live search"),
        };
        Self { layers, reason }
    }
}
pub struct Engine {
    handle: *mut c_void,
    pub backend: &'static str,
    reason: &'static str,
}
impl Drop for Engine {
    fn drop(&mut self) {
        unsafe { roca_llama_close(self.handle) }
    }
}
unsafe fn message(p: *mut c_char) -> String {
    if p.is_null() {
        return "unknown native error".into();
    }
    // SAFETY: the wrapper allocates each error with strdup.
    unsafe {
        let s = CStr::from_ptr(p).to_string_lossy().into_owned();
        roca_llama_release(p.cast());
        s
    }
}
impl Engine {
    pub fn open(path: &Path, threads: i32, layers: i32) -> Result<Self> {
        let path = CString::new(path.as_os_str().as_encoded_bytes()).map_err(|e| e.to_string())?;
        let mut error = ptr::null_mut();
        let mut accelerated = 0;
        // SAFETY: wrapper borrows the terminated path only until open returns.
        let handle = unsafe {
            roca_llama_clear_abort();
            roca_llama_open(path.as_ptr(), threads, layers, &mut accelerated, &mut error)
        };
        if handle.is_null() {
            return Err(format!("open the embedding model: {}", unsafe {
                message(error)
            }));
        }
        let (backend, reason) = selected(layers, accelerated != 0);
        Ok(Self {
            handle,
            backend,
            reason,
        })
    }
    pub fn preferred(path: &Path, policy: Policy) -> Result<Self> {
        let threads = thread::available_parallelism().map_or(1, |n| n.get() as i32);
        match Self::open(path, threads, policy.layers) {
            Ok(mut e) => {
                if e.reason.is_empty() {
                    e.reason = policy.reason;
                }
                Ok(e)
            }
            Err(err) if policy.layers > 0 => Self::open(path, threads, 0)
                .map(|mut e| {
                    e.reason = "accelerator init failed";
                    e
                })
                .map_err(|_| err),
            Err(err) => Err(err),
        }
    }
    pub fn one(&mut self, text: &str) -> Result<(Vec<f32>, i32)> {
        let (mut out, mut error) = (ptr::null_mut(), ptr::null_mut());
        let (mut dim, mut count) = (0, 0);
        // SAFETY: exclusive live context, byte length includes internal NULs.
        unsafe {
            roca_llama_clear_abort();
            if roca_llama_embed(
                self.handle,
                text.as_ptr().cast(),
                text.len(),
                &mut out,
                &mut dim,
                &mut count,
                &mut error,
            ) != 0
            {
                return Err(format!("embed: {}", message(error)));
            }
            let v = std::slice::from_raw_parts(out, dim as usize).to_vec();
            roca_llama_release(out.cast());
            Ok((v, count))
        }
    }
}

const STALLED: &str = "semantic search stalled while preparing embeddings";
type Reply = Result<(Vec<f32>, &'static str, &'static str)>;
struct Request {
    text: Option<String>,
    answer: mpsc::Sender<Reply>,
    cancelled: Arc<AtomicBool>,
}
pub struct Native {
    sender: Option<mpsc::Sender<Request>>,
    handle: Option<thread::JoinHandle<()>>,
    owner: Mutex<()>,
    timeout: Duration,
    trapped: Mutex<Option<String>>,
    logs: PathBuf,
    loaded: Mutex<Option<(&'static str, &'static str)>>,
}
impl Drop for Native {
    fn drop(&mut self) {
        // Drain the context before Metal releases its process-global resources.
        self.sender.take();
        if self.loaded.get_mut().unwrap().is_some() && self.trapped.get_mut().unwrap().is_none() {
            let _ = self.handle.take().unwrap().join();
        }
    }
}
impl Native {
    pub fn new(db: &str, policy: Policy) -> Self {
        let db = PathBuf::from(db);
        let logs = db.parent().unwrap_or(Path::new(".")).join("logs");
        Self::start(logs, Duration::from_secs(600), move || {
            let path = setup::local_model(&db)?;
            let mut e = Engine::preferred(&path, policy)
                .map_err(|_| "the embedding model failed to load".to_owned())?;
            Ok(move |text: Option<&str>| {
                let v = match text {
                    Some(t) => e.one(t)?.0,
                    None => Vec::new(),
                };
                Ok((v, e.backend, e.reason))
            })
        })
    }
    pub(super) fn start<E: FnMut(Option<&str>) -> Reply + 'static>(
        logs: PathBuf,
        timeout: Duration,
        open: impl FnOnce() -> Result<E> + Send + 'static,
    ) -> Self {
        let (sender, rx) = mpsc::channel::<Request>();
        let handle = thread::spawn(move || {
            let mut engine = None;
            let mut open = Some(open);
            for req in rx {
                if req.cancelled.load(Ordering::Acquire) {
                    continue;
                }
                let call = engine.get_or_insert_with(|| open.take().unwrap()());
                let result = match call {
                    Ok(f) => f(req.text.as_deref()),
                    Err(e) => Err(e.clone()),
                };
                let _ = req.answer.send(result);
            }
        });
        Self {
            sender: Some(sender),
            handle: Some(handle),
            owner: Mutex::new(()),
            timeout,
            trapped: Mutex::new(None),
            logs,
            loaded: Mutex::new(None),
        }
    }
    pub(super) fn trap(&self) -> Option<Stall> {
        self.trapped.lock().unwrap().clone().map(Stall)
    }
    pub(super) fn unusable(&self) -> bool {
        self.trapped.lock().unwrap().is_some()
    }
    pub fn accelerated(&self) -> bool {
        self.loaded.lock().unwrap().is_some_and(|p| p.0 == "metal")
    }
    pub fn embed(&self, model: &str, texts: &[String], operation: &str) -> Result<Vec<Vec<f32>>> {
        if model != setup::MODEL {
            return Err(format!(
                "embedding model {model:?} is not supported by this engine"
            ));
        }
        self.batch(texts, operation, None, &AtomicBool::new(false))
    }
    fn batch(
        &self,
        texts: &[String],
        operation: &str,
        deadline: Option<Instant>,
        cancel: &AtomicBool,
    ) -> Result<Vec<Vec<f32>>> {
        let check = || -> Result<()> {
            if cancel.load(Ordering::Acquire) {
                return Err("context canceled".into());
            }
            if deadline.is_some_and(|d| Instant::now() >= d) {
                return Err("context deadline exceeded".into());
            }
            if self.trapped.lock().unwrap().is_some() {
                return Err(STALLED.into());
            }
            Ok(())
        };
        let start = Instant::now();
        let _guard = loop {
            check()?;
            if let Ok(g) = self.owner.try_lock() {
                break g;
            }
            if start.elapsed() >= self.timeout {
                return Err(STALLED.into());
            }
            thread::sleep(Duration::from_millis(1))
        };
        let call = |text: Option<&String>| -> Result<(_, _, _)> {
            check()?;
            let (answer, rx) = mpsc::channel();
            let cancelled = Arc::new(AtomicBool::new(false));
            let started = Instant::now();
            self.sender
                .as_ref()
                .unwrap()
                .send(Request {
                    text: text.cloned(),
                    answer,
                    cancelled: cancelled.clone(),
                })
                .map_err(|_| STALLED)?;
            loop {
                let result = rx.recv_timeout(Duration::from_millis(5));
                if let Err(e) = check() {
                    cancelled.store(true, Ordering::Release);
                    unsafe { roca_llama_request_abort() };
                    return Err(e);
                }
                match result {
                    Ok(answer) => return answer,
                    Err(mpsc::RecvTimeoutError::Disconnected) => return Err(STALLED.into()),
                    _ if started.elapsed() >= self.timeout => {
                        use sha2::{Digest, Sha256};
                        let item = text.or_else(|| texts.first()).map_or("", String::as_str);
                        *self.trapped.lock().unwrap() = Some(format!(
                            "sha256:{:.16}",
                            format!("{:x}", Sha256::digest(item))
                        ));
                        unsafe { roca_llama_request_abort() };
                        return Err(STALLED.into());
                    }
                    _ => {}
                }
            }
        };
        if self.loaded.lock().unwrap().is_none() {
            let began = Instant::now();
            let (_, backend, reason) = call(None)?;
            *self.loaded.lock().unwrap() = Some((backend, reason));
            self.record("load", "", began, 0);
        }
        let began = Instant::now();
        let vectors = texts
            .iter()
            .map(|t| call(Some(t)).map(|r| r.0))
            .collect::<Result<Vec<_>>>()?;
        self.record(
            if vectors.len() > 1 { "batch" } else { "embed" },
            operation,
            began,
            vectors.len(),
        );
        Ok(vectors)
    }
    fn record(&self, kind: &str, operation: &str, began: Instant, size: usize) {
        if self.logs.as_os_str().is_empty() || std::fs::create_dir_all(&self.logs).is_err() {
            return;
        }
        let now = chrono::Utc::now();
        let (backend, reason) = self.loaded.lock().unwrap().unwrap();
        let elapsed = began.elapsed();
        let mut v = serde_json::json!({"timestamp":now.to_rfc3339_opts(chrono::SecondsFormat::AutoSi,true),"kind":kind,"backend":backend,"duration_ms":elapsed.as_millis()});
        if !reason.is_empty() {
            v["fallback_reason"] = reason.into()
        }
        if size > 0 {
            v["operation"] = operation.into();
            v["batch_size"] = size.into();
            v["throughput"] = (size as f64 / elapsed.as_secs_f64()).into()
        }
        let _ = roca::log_stream::append(&self.logs, "engine", &v.to_string(), true);
    }
}
#[cfg(test)]
#[path = "../../../tests/native/embedding.rs"]
mod tests;

#[derive(Debug)]
pub(super) struct Stall(pub String);
impl std::fmt::Display for Stall {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{STALLED} at {}", self.0)
    }
}
impl std::error::Error for Stall {}
pub(super) const LEDGER: &str = "ROCA_VECTOR_NATIVE_TRAP_DEATHS";
impl Stall {
    pub(super) fn restart(
        &self,
        prior: &str,
        cancel: impl FnOnce(),
        replace: impl FnOnce(String) -> std::io::Error,
    ) -> String {
        let mut deaths = if prior.is_empty() {
            std::collections::BTreeMap::new()
        } else {
            match serde_json::from_str::<std::collections::BTreeMap<String, u8>>(prior) {
                Ok(m) if m.values().all(|n| *n <= 1) => m,
                _ => return format!("{self}: invalid worker restart ledger"),
            }
        };
        if deaths.get(&self.0) == Some(&1) {
            return format!("{self} after 1 worker restart");
        }
        if deaths.len() >= 64 && !deaths.contains_key(&self.0) {
            return format!("{self}: native restart ledger is full");
        }
        deaths.insert(self.0.clone(), 1);
        cancel();
        let error = replace(serde_json::to_string(&deaths).expect("string keys"));
        format!("restart vector worker after native stall: {error}")
    }
}
