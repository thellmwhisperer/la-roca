use super::lab::Home;
use rusqlite::Connection;
use serde_json::Value;
use std::process::Command;
impl Home {
    pub fn raw(&self, args: &[&str]) -> std::process::Output {
        self.command(args).output().unwrap()
    }
    pub fn command(&self, args: &[&str]) -> Command {
        let mut cmd = self.plain(args);
        cmd.arg("--json");
        cmd
    }
    pub fn plain(&self, args: &[&str]) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_roca"));
        command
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
            .arg("--db-path")
            .arg(self.0.join(".roca/roca.db"));
        command
    }
    pub fn run(&self, args: &[&str]) -> Value {
        let result = self.raw(args);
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
        let db = Connection::open_with_flags(
            self.0.join(".roca/plugins/roca-corpus/roca-corpus.db"),
            rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE,
        )
        .unwrap();
        roca::payload::sqlite_functions(&db).unwrap();
        db
    }
    pub fn value<T: rusqlite::types::FromSql>(&self, sql: &str) -> T {
        self.corpus()
            .query_row(sql, [], |r| r.get(0))
            .unwrap_or_else(|e| panic!("{sql}: {e}"))
    }
    pub fn column(&self, sql: &str) -> Vec<String> {
        self.corpus()
            .prepare(sql)
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap()
    }
    pub fn count(&self, table: &str) -> i64 {
        self.corpus()
            .query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r.get(0))
            .unwrap()
    }
}
