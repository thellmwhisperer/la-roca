#![allow(non_snake_case)]
use super::*;
use crate::port_lab::Lab;
use std::{os::unix::process::ExitStatusExt, time::Instant};
fn helper(mode: &str) -> Command {
    let mut cmd = Command::new(env::current_exe().unwrap());
    cmd.args(["--exact", "watchdog::contract::child"])
        .env("TEST_STALL_MODE", mode);
    cmd
}
#[test]
fn child() {
    let Ok(mode) = env::var("TEST_STALL_MODE") else {
        return;
    };
    if mode == "monitor" {
        let pid = unsafe { libc::getppid() };
        let args = vec![
            OP.into(),
            "1".into(),
            pid.to_string(),
            env::var("TEST_STALL_ID").unwrap(),
            "worker.log".into(),
            "beat".into(),
        ];
        assert!(handle(&args));
        return;
    }
    let id = process_start(std::process::id() as i32).unwrap();
    fs::write("beat", "active").unwrap();
    let mut monitor = helper("monitor")
        .env("TEST_STALL_ID", if mode == "reused" { "0" } else { &id })
        .spawn()
        .unwrap();
    let now = Instant::now();
    loop {
        if let Some(status) = monitor.try_wait().unwrap() {
            assert!(status.success());
            return;
        }
        if now.elapsed() > Duration::from_secs(6) {
            let _ = monitor.kill();
            let _ = monitor.wait();
            panic!("watchdog hung")
        }
        if mode == "beat" && now.elapsed() < Duration::from_millis(1600) {
            fs::write("beat", "active").unwrap()
        }
        if mode == "finish" {
            monitor.kill().unwrap();
            monitor.wait().unwrap();
            return;
        }
        thread::sleep(Duration::from_millis(40));
    }
}
fn check(mode: &str, kill: bool) -> Duration {
    let d = Lab::new();
    let now = Instant::now();
    let o = helper(mode).current_dir(&*d).output().unwrap();
    if kill {
        assert_eq!(o.status.signal(), Some(libc::SIGTERM), "{o:?}");
        assert!(
            fs::read_to_string(d.join("worker.log"))
                .unwrap()
                .contains("made no progress")
        )
    } else {
        assert!(o.status.success(), "{o:?}");
        assert!(!d.join("worker.log").exists())
    }
    now.elapsed()
}
#[test]
fn TestWorkerStallWatchdogKillsOrSparesAStuckProcess() {
    check("finish", false);
    check("stuck", true);
}

#[test]
fn TestWorkerStallWatchdogHeartbeatDelaysTermination() {
    assert!(check("beat", true) >= Duration::from_millis(2300))
}

#[test]
fn TestWatchdogSleepLeavesAReusedPidAlone() {
    check("reused", false);
}

#[test]
fn TestWatchdogSleepRejectsBadArgv() {
    assert!(!handle(&[]));
    assert!(!handle(&[OP.into()]));
    for a in [["bad", "2"], ["1", "bad"], ["0", "-1"]] {
        assert!(handle(&[OP.into(), a[0].into(), a[1].into(), "0".into()]))
    }
}
