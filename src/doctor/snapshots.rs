//! Inspect temporary snapshots from older releases once. Only a positive
//! interactive answer permits removal, and never outside this inventory.
use super::{Value, json};
use std::{
    fs,
    io::{self, BufRead, IsTerminal},
    path::{Path, PathBuf},
};
const PREFIX: &str = "roca-read-only-snapshot-";
pub(super) struct Snapshots {
    root: PathBuf,
    entries: Vec<(PathBuf, fs::Metadata)>,
    bytes: u64,
}
fn size(root: &Path) -> u64 {
    let mut bytes = 0;
    let mut pending = vec![root.to_owned()];
    while let Some(dir) = pending.pop() {
        let Ok(files) = fs::read_dir(dir) else {
            continue;
        };
        for file in files.flatten() {
            if let Ok(meta) = file.path().symlink_metadata() {
                if meta.is_dir() {
                    pending.push(file.path());
                } else {
                    bytes += meta.len();
                }
            }
        }
    }
    bytes
}
fn render(root: &Path, count: usize, bytes: u64) -> String {
    if count == 0 {
        return format!(
            "read-only snapshots: none leftover under {}",
            root.display()
        );
    }
    format!(
        "read-only snapshots: {count} leftover directories · {bytes} bytes under {}\n      remedy: an interactive \x60roca doctor\x60 offers to delete abandoned copies",
        root.display()
    )
}
impl Snapshots {
    pub(super) fn inspect(root: PathBuf) -> Self {
        let mut entries = Vec::new();
        let mut bytes = 0;
        if let Ok(files) = fs::read_dir(&root) {
            for file in files.flatten() {
                if file.file_name().to_string_lossy().starts_with(PREFIX)
                    && let Ok(meta) = file.path().symlink_metadata()
                    && meta.is_dir()
                {
                    bytes += size(&file.path());
                    entries.push((file.path(), meta));
                }
            }
        }
        Self {
            root,
            entries,
            bytes,
        }
    }
    pub(super) fn json(&self) -> Value {
        json!({"root":self.root,"count":self.entries.len(),"bytes":self.bytes})
    }
    pub(super) fn text(&self) -> String {
        render(&self.root, self.entries.len(), self.bytes)
    }
    pub(super) fn offer(&self) -> Result<(), String> {
        if !self.entries.is_empty() && io::stdin().is_terminal() {
            eprint!(
                "Delete {} leftover read-only snapshot directories ({} bytes)? [y/N] ",
                self.entries.len(),
                self.bytes
            );
            if let Some(summary) = self.confirm(io::stdin().lock())? {
                println!("{summary}");
            }
        }
        Ok(())
    }
    fn confirm(&self, mut input: impl BufRead) -> Result<Option<String>, String> {
        let mut line = String::new();
        if input
            .read_line(&mut line)
            .map_err(|e| format!("read snapshot cleanup consent: {e}"))?
            == 0
        {
            return Err("read snapshot cleanup consent: EOF".into());
        }
        match line.trim().to_ascii_lowercase().as_str() {
            "" | "n" | "no" => return Ok(None),
            "y" | "yes" => {}
            _ => {
                return Err(format!(
                    "snapshot cleanup {:?} is not valid; answer yes or no",
                    line.trim()
                ));
            }
        }
        let (mut removed, mut bytes) = (0, 0);
        for (path, previous) in &self.entries {
            let Ok(meta) = path.symlink_metadata() else {
                continue;
            };
            if !meta.is_dir() {
                continue;
            }
            #[cfg(unix)]
            {
                use std::os::unix::fs::MetadataExt;
                if meta.ino() != previous.ino() || meta.dev() != previous.dev() {
                    continue;
                }
            }
            #[cfg(windows)]
            if meta.created().ok() != previous.created().ok() {
                continue;
            }
            let n = size(path);
            if fs::remove_dir_all(path).is_ok() {
                removed += 1;
                bytes += n;
            }
        }
        Ok(Some(format!(
            "removed {removed} leftover read-only snapshot directories · {bytes} bytes"
        )))
    }
}

#[cfg(test)]
#[path = "../../tests/cli/snapshots.rs"]
mod tests;
