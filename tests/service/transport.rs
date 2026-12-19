#![allow(non_snake_case)]
#[cfg(unix)]
#[path = "../../tests/port/socket_dir.rs"]
mod socket_dir;
use super::*;
use crate::memory::service_tests::Lab;

#[test]
fn TestHomeChangesWithConfigOrExecutable() {
    let p = Lab::empty();
    let exe = p.home.join("roca");
    let snapshot = || Home::snapshot(&p.config, Some(&exe));
    for mode in 0..4 {
        let config = "[features]\nvector=false\n";
        fs::write(&p.config, config).unwrap();
        fs::write(&exe, "build one").unwrap();
        let old = snapshot();
        match mode {
            0 => fs::write(&p.config, config).unwrap(),
            1 => fs::write(&p.config, "[features]\nvector=true\n").unwrap(),
            2 => fs::remove_file(&p.config).unwrap(),
            _ => {
                let next = exe.with_extension("new");
                fs::write(&next, "build one").unwrap();
                fs::rename(next, &exe).unwrap()
            }
        }
        assert_eq!(old != snapshot(), mode != 0)
    }
}
#[cfg(unix)]
#[test]
fn TestDialRefusesASocketWithGroupOrOtherBits() {
    let p = Lab::empty();
    let path = socket_dir::path(&p.home, "s");
    let listener = UnixListener::bind(&path).unwrap();
    listener.set_nonblocking(true).unwrap();
    for mode in [0o660, 0o606] {
        fs::set_permissions(&path, fs::Permissions::from_mode(mode)).unwrap();
        assert!(
            dial(&p, false, &path)
                .unwrap_err()
                .contains("unsafe resident socket")
        );
        assert_eq!(
            listener.accept().unwrap_err().kind(),
            io::ErrorKind::WouldBlock
        )
    }
    socket_dir::remove(&p.home)
}
#[cfg(any(target_os = "macos", target_os = "linux"))]
#[test]
fn TestRetireStopsTheListeningProcess() {
    use std::os::unix::process::ExitStatusExt;
    if std::env::var_os("ROCA_TEST_RETIRE_CHILD").is_some() {
        let sock = UnixListener::bind(std::env::var_os("ROCA_TEST_RETIRE_SOCK").unwrap()).unwrap();
        println!("listening");
        let _keep = sock.accept().unwrap();
        thread::sleep(Duration::from_secs(12));
        panic!("not retired")
    }
    let p = Lab::empty();
    // A checkout can sit deeper than a Unix socket path allows, so the socket
    // lives in a short private directory of its own (see tests/port/socket_dir.rs).
    let path = socket_dir::path(&p.home, "test.sock");
    let mut child = Command::new(env::current_exe().unwrap())
        .env_clear()
        .current_dir(&p.home)
        .env("HOME", &p.home)
        .env("TMPDIR", &p.home)
        .env("ROCA_TEST_RETIRE_CHILD", "yes")
        .env("ROCA_TEST_RETIRE_SOCK", &path)
        .args(["TestRetireStopsTheListeningProcess", "--nocapture"])
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let ready = BufReader::new(child.stdout.take().unwrap())
        .lines()
        .any(|line| line.unwrap() == "listening");
    assert!(ready);
    stop_peer(UnixStream::connect(&path).unwrap());
    assert_eq!(child.wait().unwrap().signal(), Some(libc::SIGTERM));
    assert!(UnixStream::connect(path).is_err());
    socket_dir::remove(&p.home)
}

#[test]
fn TestResidentInitializationHonorsItsContext() {
    let p = Lab::empty();
    let cancelled = AtomicBool::new(true);
    let err = initialize(&p, false, &cancelled).unwrap_err();
    assert!(err.contains("context canceled"), "{err}");
    assert!(!p.db.exists() && !p.ops.exists() && !p.corpus.exists());
}
