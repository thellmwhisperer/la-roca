use super::lab::Home;
use serde_json::Value;
use std::fs;

const ZCODE: &str = ".zcode/cli/memories/projects/cobalt-harbor/memory/chart.md";
const GLOBAL: &str = ".grok/memory-v2/global/MEMORY.md";
const GROK: &str = ".grok/memory-v2/workspaces/cobalt-harbor/MEMORY.md";

fn reason(list: &Value, reason: &str) -> u64 {
    list.as_array()
        .unwrap()
        .iter()
        .find(|v| v["reason"] == reason)
        .and_then(|v| v["count"].as_u64())
        .unwrap_or(0)
}
fn assert_agents(report: &Value) {
    for agent in ["grok", "zcode"] {
        assert!(
            report["detected_agents"]
                .as_array()
                .unwrap()
                .iter()
                .any(|x| x == agent)
        );
    }
}
const HEADER: &str = "---\nname: synthetic-harbor\ndescription: how the synthetic harbor is kept\nmetadata:\n  type: feedback\n---\n";
pub(super) fn seed(h: &Home) -> std::path::PathBuf {
    let path = h.file(
        ZCODE,
        format!("{HEADER}Keep the synthetic harbor chart in cobalt ink.\n"),
    );
    h.file(".zcode/cli/memories/projects/synthetic-default/memory/note.md","---\nname: synthetic-default\ndescription: the other folder\n---\nA second synthetic ZCode fact.\n");
    h.file(GLOBAL, "Global synthetic tide table.\n");
    h.file(GROK, "Workspace synthetic tide table.\n");
    h.file(".grok/memory-v2/memory_state.sqlite", "not corpus");
    h.file(
        ".grok/memory-v2/workspaces/cobalt-harbor/memory_state.sqlite-wal",
        "not corpus",
    );
    path
}
#[test]
fn TestZCodeAndGrokMemoryFamiliesStayIncremental() {
    let h = Home::new();
    h.init();
    let path = seed(&h);
    h.file(
        ".grok/memory-v2/workspaces/cobalt-harbor/notes.txt",
        "not a memory file",
    );
    let dry = h.run(&["ingest", "--dry-run"]);
    assert_eq!(dry["scanned"]["zcode_memory_files"], 2);
    assert_eq!(dry["sources"]["grok"]["memories_inserted"], 2);
    assert!(dry["delta"].as_object().unwrap().values().all(|x| x == 0));
    assert_eq!(
        reason(
            &dry["coverage"]["records"]["excluded"],
            "Grok memory state database is not corpus content"
        ),
        2
    );
    assert_eq!(h.ingest()["errors"], 0);
    let census = || {
        for agent in ["zcode", "grok"] {
            assert_eq!(
                h.count(&format!("memories WHERE source_agent='{agent}'")),
                2
            )
        }
    };
    census();
    assert_eq!(
        h.count("memories WHERE source_agent='zcode' AND project='synthetic-default'"),
        1
    );
    assert_eq!(h.count("memories WHERE source_agent='zcode' AND project='cobalt-harbor' AND source_surface='ZCode' AND json_extract(metadata,'$.memory_name')='synthetic-harbor' AND json_extract(metadata,'$.memory_description')='how the synthetic harbor is kept'"),1);
    assert_eq!(h.count("memories WHERE source_agent='grok' AND project='global' AND source_surface='Grok Build'"),1);
    assert_eq!(
        h.count("memories WHERE content LIKE '%not corpus%' OR content LIKE '%not a memory file%'"),
        0
    );
    let record = || {
        h.corpus()
            .query_row(
                "SELECT id,content FROM memories WHERE json_extract(metadata,'$.file_path')=?",
                [path.to_string_lossy()],
                |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)),
            )
            .unwrap()
    };
    let id = record().0;
    let second = h.ingest();
    assert_eq!(second["errors"], 0);
    assert_eq!(second["delta"]["memories"], 0);
    for agent in ["zcode", "grok"] {
        assert_eq!(second["sources"][agent]["memories_inserted"], 0);
        assert_eq!(second["sources"][agent]["memories_updated"], 0);
    }
    h.file(
        ZCODE,
        format!("{HEADER}The synthetic harbor chart was revised.\n"),
    );
    h.file(GROK, "Workspace synthetic tide table, revised.\n");
    let third = h.ingest();
    for agent in ["zcode", "grok"] {
        assert_eq!(third["sources"][agent]["memories_updated"], 1)
    }
    census();
    assert_eq!(
        record(),
        (id, "The synthetic harbor chart was revised.".into())
    );
}
#[test]
fn TestMissingAgentMemoryDirectoriesAreNamed() {
    let h = Home::new();
    h.init();
    h.file(".zcode/cli/db/db.sqlite", "route marker");
    fs::create_dir_all(h.0.join(".grok/sessions")).unwrap();
    let dry = h.run(&["ingest", "--dry-run"]);
    for why in [
        "ZCode project memory directory is absent",
        "Grok memory-v2 directory is absent",
    ] {
        assert_eq!(reason(&dry["coverage"]["files"]["skip_reasons"], why), 1);
    }
    assert_agents(&dry);
}
#[test]
fn TestMemoryDirectoriesDetectTheirAgentsWithoutTheSessionStore() {
    let h = Home::new();
    h.init();
    h.file(ZCODE, "A synthetic ZCode fact.\n");
    h.file(GLOBAL, "Global synthetic note.\n");
    let report = h.run(&["ingest", "--dry-run"]);
    assert_agents(&report);
    for agent in ["zcode", "grok"] {
        assert_eq!(report["scanned"][format!("{agent}_memory_files")], 1);
    }
}

#[cfg(target_os = "linux")]
#[test]
fn TestAgentMemoryUnchangedPassDoesNotOpenFiles() {
    use std::{
        ffi::CString,
        io::Read,
        os::fd::{AsRawFd, FromRawFd},
    };
    let h = Home::new();
    h.init();
    let paths = [ZCODE, GROK].map(|p| h.file(p, "alpha\n"));
    let first = h.ingest();
    assert_eq!(first["errors"], 0);
    assert_eq!(first["delta"]["memories"], 2);
    // SAFETY: this descriptor is owned only by the File below, and each
    // watch borrows a NUL-terminated path for the duration of the call.
    let fd = unsafe { libc::inotify_init1(libc::IN_NONBLOCK | libc::IN_CLOEXEC) };
    assert!(fd >= 0);
    let mut watcher = unsafe { fs::File::from_raw_fd(fd) };
    for path in &paths {
        let name = CString::new(path.as_os_str().as_encoded_bytes()).unwrap();
        assert!(
            unsafe { libc::inotify_add_watch(watcher.as_raw_fd(), name.as_ptr(), libc::IN_OPEN) }
                >= 0
        );
    }
    let second = h.ingest();
    assert_eq!(second["errors"], 0);
    assert_eq!(second["files_skipped"], 2);
    assert_eq!(second["delta"]["memories"], 0);
    let mut events = [0; 4096];
    assert_eq!(
        watcher.read(&mut events).unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
    for path in paths {
        let m = fs::metadata(&path).unwrap().modified().unwrap();
        fs::write(&path, "bravo\n").unwrap();
        fs::File::options()
            .write(true)
            .open(path)
            .unwrap()
            .set_modified(m)
            .unwrap();
    }
    assert!(watcher.read(&mut events).unwrap() > 0);
    let third = h.ingest();
    assert_eq!(third["errors"], 0);
    for agent in ["zcode", "grok"] {
        assert_eq!(third["sources"][agent]["memories_updated"], 1)
    }
    assert!(watcher.read(&mut events).unwrap() > 0);
    assert_eq!(h.count("memories WHERE content='bravo'"), 2);
}
