//! Serialize append and rotation across processes. The executing client
//! creates the directory. A detached process must never recreate it.
use crate::platform::fs::OpenOptionsExt;
use chrono::{Datelike, Utc};
use std::{
    fs::{self, OpenOptions},
    io::{self, Write},
    path::Path,
};
const LIMIT: usize = 5 << 20;
pub fn append(dir: &Path, stream: &str, line: &str, engine: bool) -> io::Result<()> {
    let incoming = line.len() + 1;
    if incoming > LIMIT {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("{stream} log entry exceeds {LIMIT} bytes"),
        ));
    }
    let path = dir.join(if engine { "engine.lock" } else { ".roca.lock" });
    let lock = OpenOptions::new()
        .append(true)
        .create(engine)
        .mode(0o600)
        .custom_flags(crate::NOFOLLOW)
        .open(&path)?;
    lock.lock()?;
    if !crate::still_same(&lock, &path)? {
        return Err(io::ErrorKind::NotFound.into());
    }
    let today = Utc::now().date_naive();
    let stem = format!("{stream}-{today}");
    let current = dir.join(format!("{stem}.jsonl"));
    if fs::symlink_metadata(&current)
        .is_ok_and(|m| m.is_file() && m.len() + incoming as u64 > LIMIT as u64)
    {
        for i in 1u64.. {
            let dst = dir.join(format!("{stem}-{i}.jsonl"));
            match dst.symlink_metadata() {
                Err(e) if e.kind() == io::ErrorKind::NotFound => {
                    fs::rename(&current, dst)?;
                    break;
                }
                Err(e) => return Err(e),
                _ => (),
            }
        }
    }
    let mut file = OpenOptions::new()
        .append(true)
        .create(true)
        .mode(0o600)
        .custom_flags(crate::NOFOLLOW)
        .open(&current)?;
    file.write_all(format!("{line}\n").as_bytes())?;
    if dir.is_symlink() {
        return Ok(());
    }
    let cutoff = today.with_day(1).unwrap() - chrono::Months::new(3)
        + chrono::Days::new(today.day0() as u64);
    let mut keep = vec![];
    for entry in fs::read_dir(dir)?.flatten() {
        let name = entry.file_name();
        let Some(tail) = name
            .to_str()
            .and_then(|n| n.strip_prefix(&format!("{stream}-")))
            .and_then(|n| n.strip_suffix(".jsonl"))
        else {
            continue;
        };
        let Some(date) = tail
            .get(..10)
            .and_then(|s| chrono::NaiveDate::parse_from_str(s, "%Y-%m-%d").ok())
        else {
            continue;
        };
        if !entry.file_type().is_ok_and(|t| t.is_file())
            || tail.len() > 10
                && !tail[10..]
                    .strip_prefix('-')
                    .is_some_and(|n| n.parse::<u64>().is_ok())
        {
            continue;
        }
        if !engine && date < cutoff {
            let _ = fs::remove_file(entry.path());
        } else {
            keep.push(entry.path())
        }
    }
    let max = if engine { 6 } else { 200 };
    if keep.len() > max {
        keep.sort_by_cached_key(|p| {
            (
                p == &current,
                p.symlink_metadata().and_then(|m| m.modified()).ok(),
                p.clone(),
            )
        });
        for p in &keep[..keep.len() - max] {
            let _ = fs::remove_file(p);
        }
    }
    Ok(())
}
