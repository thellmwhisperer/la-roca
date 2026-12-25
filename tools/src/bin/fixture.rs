//! Maintainer-only normalization of synthetic frozen release homes.
use rusqlite::Connection;
use std::{env, fs, path::Path};
fn open(path: &str) -> Result<Connection, Box<dyn std::error::Error>> {
    let path = Path::new(path).canonicalize()?;
    let scratch = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../.tmp")
        .canonicalize()?;
    if !path.starts_with(scratch) {
        return Err("expected a synthetic database below .tmp".into());
    }
    let db = Connection::open(path)?;
    roca::payload::sqlite_functions(&db)?;
    Ok(db)
}
fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args = env::args().skip(1).collect::<Vec<_>>();
    match args.as_slice() {
        [mode, path, file] if mode == "seed" => {
            open(path)?.execute_batch(&fs::read_to_string(file)?)?
        }
        [mode, paths @ ..] if mode == "compact" && !paths.is_empty() => {
            for path in paths {
                let db = open(path)?;
                db.execute_batch("VACUUM")?;
                let result: String = db.query_row("PRAGMA integrity_check", [], |r| r.get(0))?;
                if result != "ok" {
                    return Err(result.into());
                }
                db.close().map_err(|(_, e)| e)?;
                println!("fixture integrity: ok");
            }
        }
        _ => return Err("usage: fixture seed DB SQL | compact DB...".into()),
    }
    Ok(())
}
