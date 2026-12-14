use sha2::{Digest, Sha256};
use std::{env, fs, process};
const MAGIC: &[u8] = b"ROCA_VECTOR_V1\0\0";
fn fail(msg: &str, status: i32) -> ! {
    eprintln!("error: {msg}");
    process::exit(status)
}
fn usage() {
    eprintln!(
        "Usage of {}:\n  -binary string\n    \tcore roca binary\n  -payload string\n    \troca-vector executable",
        env::args().next().unwrap()
    );
}
fn io_error(action: &str, path: &str, e: std::io::Error) -> ! {
    let reason = e
        .to_string()
        .split(" (os error")
        .next()
        .unwrap()
        .to_lowercase();
    fail(&format!("{action}: open {path}: {reason}"), 1)
}
fn main() {
    let (mut bin, mut src) = (String::new(), String::new());
    let mut args = env::args().skip(1);
    while let Some(arg) = args.next() {
        if !arg.starts_with('-') || arg == "--" {
            break;
        }
        let arg = arg.trim_start_matches('-');
        let (k, v) = arg
            .split_once('=')
            .map_or((arg, None), |(k, v)| (k, Some(v.to_owned())));
        let target = match k {
            "binary" => &mut bin,
            "payload" => &mut src,
            "help" | "h" => {
                usage();
                return;
            }
            _ => {
                eprintln!("flag provided but not defined: -{k}");
                usage();
                process::exit(2)
            }
        };
        *target = v.or_else(|| args.next()).unwrap_or_else(|| {
            eprintln!("flag needs an argument: -{k}");
            usage();
            process::exit(2)
        });
    }
    if bin.is_empty() || src.is_empty() {
        fail("binary and payload are required", 2)
    }
    let mut core = fs::read(&bin).unwrap_or_else(|e| io_error("read core binary", &bin, e));
    if core.len() >= 56 {
        let n = core.len() - 56;
        if &core[n..n + 16] == MAGIC {
            let size = u64::from_le_bytes(core[n + 16..n + 24].try_into().unwrap()) as usize;
            if size > 0 && size <= n {
                core.truncate(n - size)
            }
        }
    }
    let payload = fs::read(&src).unwrap_or_else(|e| io_error("read vector executable", &src, e));
    if payload.is_empty() {
        fail("vector executable is empty", 1)
    }
    core.extend_from_slice(&payload);
    core.extend_from_slice(MAGIC);
    core.extend_from_slice(&(payload.len() as u64).to_le_bytes());
    core.extend_from_slice(&Sha256::digest(&payload));
    fs::write(&bin, core).unwrap_or_else(|e| io_error("write bundled core binary", &bin, e));
}
