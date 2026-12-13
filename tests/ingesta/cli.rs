use super::lab::Home;
use rusqlite::Connection;
use serde_json::Value;
use std::process::Command;
impl Home {
    pub fn run(&self, args: &[&str]) -> Value {
        let result = Command::new(env!("CARGO_BIN_EXE_roca"))
            .env_clear()
            .env("HOME", &self.0)
            .env("USERPROFILE", &self.0)
            .env("TMPDIR", &self.0)
            .env("TEMP", &self.0)
            .env("TMP", &self.0)
            .env("ROCA_VECTOR_OFFLINE", "1")
            .env("ROCA_MODELS_ORDER", "none")
            .current_dir(&self.0)
            .args(args)
            .args(["--json", "--db-path"])
            .arg(self.0.join(".roca/roca.db"))
            .output()
            .unwrap();
        assert!(result.status.success(), "command {args:?}: {result:?}");
        serde_json::from_slice(&result.stdout).unwrap()
    }
    pub fn init(&self) {
        self.run(&["init"]);
    }
    pub fn ingest(&self) -> Value {
        self.run(&["ingest"])
    }
    pub fn corpus(&self) -> Connection {
        Connection::open_with_flags(
            self.0.join(".roca/plugins/roca-corpus/roca-corpus.db"),
            rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE,
        )
        .unwrap()
    }
    pub fn count(&self, table: &str) -> i64 {
        self.corpus()
            .query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r.get(0))
            .unwrap()
    }
}
