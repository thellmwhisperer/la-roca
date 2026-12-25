#![cfg(unix)]
#[path = "port/lab.rs"]
mod lab;
use lab::Lab;
#[path = "port/executable.rs"]
mod executable;
use serde_json::{Value, json};
use std::{
    fs,
    os::unix::fs::PermissionsExt,
    path::Path,
    process::{Command, Output},
};
fn isolated(home: &Lab, program: impl AsRef<Path>) -> Command {
    let mut cmd = Command::new(program.as_ref());
    cmd.env_clear()
        .current_dir(&**home)
        .env("HOME", &**home)
        .env("TMPDIR", &**home)
        .env(
            "PATH",
            format!("{}/bin:/usr/bin:/bin:/usr/sbin:/sbin", home.display()),
        )
        .env("ROCA_PREFIX", home.join("bin"))
        .env("ROCA_RESIDENT_SOCKET", home.socket("m"))
        .env("ROCA_VECTOR_RESIDENT_SOCKET", home.socket("v"))
        .env("ROCA_VECTOR_OFFLINE", "1")
        .env("ROCA_MODELS_ORDER", "none")
        .env("ROCA_NO_UPDATE", "1");
    cmd
}
fn run(home: &Lab, args: &[&str]) -> Output {
    assert_ne!(args.first(), Some(&"uninstall"));
    isolated(home, env!("CARGO_BIN_EXE_roca"))
        .args(args)
        .output()
        .unwrap()
}
fn streams(o: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&o.stdout),
        String::from_utf8_lossy(&o.stderr)
    )
}
fn ok(o: Output) -> String {
    let s = streams(&o);
    assert!(o.status.success(), "{s}");
    s
}
fn cli(home: &Lab, args: &[&str]) -> Value {
    let o = run(home, args);
    assert!(o.status.success(), "{}", streams(&o));
    serde_json::from_slice(&o.stdout).unwrap_or_else(|e| panic!("{e}: {}", streams(&o)))
}
fn script(d: &Lab, name: &str, body: &str) {
    let p = d.put(name, format!("#!/bin/sh\nset -eu\n{body}\n"));
    fs::set_permissions(p, fs::Permissions::from_mode(0o700)).unwrap();
}
#[path = "port/removal.rs"]
mod removal;

#[path = "port/dragons.rs"]
mod dragons;

#[path = "port/release.rs"]
mod release;

#[path = "port/installer.rs"]
mod installer;

#[path = "port/coverage.rs"]
mod coverage;

#[path = "port/oracle.rs"]
mod oracle;

#[path = "port/acceptance.rs"]
mod acceptance;

#[path = "port/journey.rs"]
mod journey;

#[path = "port/migrate.rs"]
mod migrate;

#[path = "port/history.rs"]
mod history;

#[path = "port/bad_values.rs"]
mod bad_values;
