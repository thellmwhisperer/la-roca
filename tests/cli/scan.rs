#![allow(non_snake_case)]
use super::*;
use crate::cli_contracts::Fixture;
#[test]
fn TestIngestSourcesReadDeclaredPaths() {
    let f = Fixture::new();
    for (key, env, name, field) in [
        (
            "zcode_db_path",
            "ZCODE_DB_PATH",
            "declared-zcode.sqlite",
            "zcode_db",
        ),
        (
            "opencode_telegram_bot_logs",
            "OPENCODE_TELEGRAM_BOT_LOGS",
            "declared-bot-logs",
            "opencode_telegram_bot_logs",
        ),
    ] {
        let file = f.0.home.join(name);
        let text = format!("[defaults]\n{key} = {file:?}\n");
        let cfg = toml::from_str(&text).unwrap();
        let paths = roots(&f.0.home, &cfg, "linux", |var| {
            (var == env).then(|| "/synthetic/environment-value".into())
        });
        assert_eq!(paths[field], file);
    }
}
#[test]
fn TestIngestSourcesResolveConfiguredRemoteRoots() {
    let f = Fixture::new();
    let mirror = f.0.home.join("mirror");
    let file =
        mirror.join(".claude/projects/-synthetic/22222222-2222-2222-2222-222222222222.jsonl");
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    fs::write(&file, "{}\n").unwrap();
    let cfg = toml::from_str(&format!(
        "[[sources.remote]]\nmachine = \"mini\"\nroot = {mirror:?}\n"
    ))
    .unwrap();
    let plan = Plan::build(&f.0.home, cfg, None, "linux", |_| None).unwrap();
    let items = plan.targets.iter().filter(|t| t.remote).collect::<Vec<_>>();
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].machine, "mini");
    assert_eq!(items[0].path, file);
}
