use super::*;

use sha2::{Digest, Sha256};
const MIRROR: &str = ".roca/plugins/mirror/roca-mirror";
fn package(h: &Home, name: &str, body: &str, args: Option<&[&str]>) {
    let exe = format!("roca-{name}");
    let base = format!(".roca/plugins/{name}");
    let mut m = json!({"name":name,"schema":1,"version":"1.0.0","kind":"executable"});
    if let Some(args) = args {
        m["companion"] = json!({"executable":exe,"args":args})
    }
    h.write(&format!("{base}/plugin.json"), m.to_string());
    h.script(&format!("{base}/{exe}"), body);
    let mut files = std::collections::BTreeMap::new();
    for file in ["plugin.json", exe.as_str()] {
        let bytes = fs::read(h.path(&base).join(file)).unwrap();
        files.insert(file, format!("{:x}", Sha256::digest(bytes)));
    }
    let mut digest = Sha256::new();
    let mut sums = String::new();
    for (file, hash) in &files {
        sums.push_str(&format!("{hash}  {file}\n"));
        digest.update(format!("{file}\0{hash}\n"))
    }
    h.write(&format!("{base}/checksums.txt"), sums);
    let receipt = json!({"schema":1,"name":name,"kind":"executable","version":"1.0.0","source":"local-fixture","risk":"executable","executable_file":exe,"files":files,"checksum":format!("{:x}",digest.finalize())});
    h.write(&format!("{base}/.roca-plugin.json"), receipt.to_string());
}
const HOLD: &str = r#"echo $$ > "$HOME/started"
trap 'echo gone > "$HOME/stopped"' EXIT
while IFS= read -r line; do :; done"#;
fn mirror(body: &str, args: &[&str]) -> Home {
    let h = Home::new();
    package(&h, "mirror", body, Some(args));
    h
}
fn events(h: &Home) -> String {
    fs::read_dir(h.data("logs"))
        .unwrap()
        .flatten()
        .filter(|f| f.file_name().to_string_lossy().starts_with("companions-"))
        .map(|f| fs::read_to_string(f.path()).unwrap())
        .collect()
}
fn marked(h: &Home, file: &str) {
    until(file, || fs::read(h.path(file)).is_ok_and(|s| !s.is_empty()))
}
fn missing() -> Home {
    let h = mirror(HOLD, &[]);
    fs::remove_file(h.path(MIRROR)).unwrap();
    h
}
#[test]
fn TestPluginCompanionDiesWhenTheSessionClosesStdin() {
    let h = mirror(HOLD, &[]);
    let s = server(&h);
    let c = s.client();
    marked(&h, "started");
    assert!(!h.path("stopped").exists());
    drop(c);
    marked(&h, "stopped");
    assert_eq!(fs::read_to_string(h.path("stopped")).unwrap(), "gone\n")
}
#[test]
fn TestMissingCompanionLeavesServeQueriesUnaffected() {
    let h = missing();
    let s = server(&h);
    let mut c = s.client();
    until("missing", || {
        s.stderr().contains("plugin mirror companion did not start")
    });
    until("logged", || events(&h).contains(r#""event":"unavailable""#));
    for text in [s.stderr(), events(&h)] {
        assert!(!text.contains(h.0.to_str().unwrap()))
    }
    assert!(!h.path("started").exists());
    assert!(render(&c.call("roca_health", json!({}))).starts_with("health: pass"))
}
fn starts(h: &Home) -> usize {
    fs::read_to_string(h.path("starts"))
        .unwrap_or_default()
        .lines()
        .count()
}
#[test]
fn TestCompanionCrashRetriesThenStaysDown() {
    let h = mirror("echo $$ >> \"$HOME/starts\"\nexit 7", &[]);
    let s = server(&h);
    let _c = s.client();
    let notice = "plugin mirror companion stopped";
    until("retry limit", || s.stderr().contains(notice));
    until("stopped", || events(&h).contains(r#""event":"stopped""#));
    assert_eq!(s.stderr().matches(notice).count(), 1);
    assert_eq!(starts(&h), 4);
    assert_eq!(events(&h).matches("exit 7").count(), 4)
}
#[test]
fn TestCompanionCleanExitStopsWithoutCrashTelemetry() {
    let h = mirror("echo $$ >> \"$HOME/starts\"\nexit 0", &[]);
    let s = server(&h);
    let _c = s.client();
    until("exit", || events(&h).contains("exit 0"));
    thread::sleep(Duration::from_millis(300));
    assert_eq!(starts(&h), 1);
    assert!(!s.stderr().contains("companion stopped"));
    let body = events(&h);
    assert!(!body.contains("stopped"));
    assert!(body.contains(r#""event":"exited""#))
}
#[test]
fn TestCompanionNeverResolvesThroughPATH() {
    let h = missing();
    h.script("bin/roca-mirror", "echo hit > \"$HOME/path-hit\"");
    let s = server(&h);
    let _c = s.client();
    until("declined", || events(&h).contains("unavailable"));
    assert!(!h.path("path-hit").exists())
}
#[test]
fn TestCompanionArgsAreNotInterpretedByAShell() {
    let args = ["watch", "a; touch pwned"];
    let h = mirror(r#"printf '%s\n' "$@" > "$HOME/args""#, &args);
    let s = server(&h);
    let _c = s.client();
    marked(&h, "args");
    assert_eq!(
        fs::read_to_string(h.path("args")).unwrap(),
        format!("{}\n", args.join("\n"))
    );
    assert!(!h.path(".roca/plugins/mirror/pwned").exists())
}
#[test]
fn TestConcurrentCompanionsLeaveSingleFlightToThePlugin() {
    let h = mirror(
        r#"if /bin/mkdir "$HOME/lock" 2>/dev/null; then
echo $$ > "$HOME/holder"
trap '/bin/rmdir "$HOME/lock"' EXIT
else
echo $$ > "$HOME/standby"
fi
while IFS= read -r line; do :; done"#,
        &[],
    );
    let s = server(&h);
    let a = s.client();
    marked(&h, "holder");
    let b = s.client();
    marked(&h, "standby");
    let [first, second] = ["holder", "standby"].map(|n| fs::read_to_string(h.path(n)).unwrap());
    assert_ne!(first, second);
    drop(b);
    assert!(h.path("lock").is_dir());
    drop(a);
    until("lock released", || !h.path("lock").exists())
}
#[test]
fn TestCompanionMirrorsAWriteThenDiesWithServe() {
    let h = mirror(
        r#"while [ ! -f "$HOME/demo/note.md" ];do /bin/sleep 0.05; done
/bin/cat "$HOME/demo/note.md" > "$HOME/mirror.db"
trap 'echo done > "$HOME/synced"' EXIT
while IFS= read -r line; do :; done"#,
        &[],
    );
    let s = server(&h);
    let c = s.client();
    h.write("demo/note.md", "harbor lantern\n");
    marked(&h, "mirror.db");
    assert_eq!(
        fs::read_to_string(h.path("mirror.db")).unwrap(),
        "harbor lantern\n"
    );
    drop(c);
    marked(&h, "synced")
}
#[test]
fn TestServeConnectionOwnsSessionCompanions() {
    let h = mirror(HOLD, &[]);
    let s = server(&h);
    s.status();
    assert!(!h.path("started").exists());
    let mut c = s.raw();
    c.initialize("claude-code");
    marked(&h, "started");
    c.0.get_mut().shutdown(std::net::Shutdown::Write).unwrap();
    marked(&h, "stopped");
    assert_eq!(s.status()["pid"], s.child.id())
}
#[test]
fn TestSessionCompanionsReadInstalledPluginDeclarationsOnly() {
    let script = r#"printf '%s' "$1" > "$HOME/result-$$""#;
    let h = mirror(script, &["watch"]);
    package(&h, "quiet", script, None);
    package(&h, "worker", script, Some(&["serve"]));
    let s = server(&h);
    let _c = s.client();
    let files = || {
        fs::read_dir(&h.0)
            .unwrap()
            .flatten()
            .filter(|f| f.file_name().to_string_lossy().starts_with("result-"))
            .map(|f| fs::read_to_string(f.path()).unwrap())
            .collect::<Vec<_>>()
    };
    until("two session companions", || {
        files().iter().filter(|s| !s.is_empty()).count() == 2
    });
    let mut values = files();
    values.sort();
    assert_eq!(values, ["serve", "watch"])
}
#[test]
fn TestServeRaisesAndReapsPluginCompanions() {
    let h = mirror(
        r#"if /bin/mkdir "$HOME/owner" 2>/dev/null; then
echo $$ > "$HOME/holder"
trap '/bin/rmdir "$HOME/owner";echo done > "$HOME/exit-holder"' EXIT
while [ ! -f "$HOME/demo/note.md" ]; do /bin/sleep 0.05; done
/bin/cat "$HOME/demo/note.md" > "$HOME/mirrored"
else
echo $$ > "$HOME/standby"
trap 'echo done > "$HOME/exit-standby"' EXIT
fi
while IFS= read -r line;do :;done"#,
        &[],
    );
    let s = server(&h);
    let one = s.client();
    marked(&h, "holder");
    h.write("demo/note.md", "harbor lantern\n");
    marked(&h, "mirrored");
    assert_eq!(
        fs::read_to_string(h.path("mirrored")).unwrap(),
        "harbor lantern\n"
    );
    h.ok(&["health"]);
    let two = s.client();
    marked(&h, "standby");
    assert_ne!(
        fs::read(h.path("holder")).unwrap(),
        fs::read(h.path("standby")).unwrap()
    );
    drop(one);
    drop(two);
    marked(&h, "exit-holder");
    marked(&h, "exit-standby");
    assert!(!h.path("owner").exists())
}
