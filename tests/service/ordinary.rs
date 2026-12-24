#![allow(non_snake_case)]
use super::*;
use crate::memory::service_tests::Lab;

#[path = "transcript.rs"]
mod transcript;
fn ingest(p: &Lab, export: Option<&str>, progress: &dyn Fn(&str)) -> Value {
    let index = db::prepare_core(&p.core(), p, progress).unwrap();
    let opts = Run {
        dry: false,
        read_only: false,
        interactive: false,
        index,
        progress,
    };
    let cfg = toml::Value::Table(toml::Table::new());
    let plan = Plan::build(&p.home, cfg, export, "macos", |_| None).unwrap();
    let v = harvest(p, plan, opts, Instant::now()).unwrap().data;
    assert_eq!(v["errors"], 0, "{v}");
    v
}
#[test]
fn TestPlainIngestAdoptsThePreviousSchemaAndFillsProvenance() {
    let p = Lab::empty();
    p.core()
        .execute_batch(include_str!(
            "../../tests/fixtures/provider/service/testdata/schema-v1.6.0.sql"
        ))
        .unwrap();
    transcript::seed(&p.home);
    let v = ingest(&p, None, &|_| {});
    assert_eq!(v["delta"]["exchanges"], 1);
    assert_eq!(p.num("SELECT count(*) FROM exchanges WHERE model='fixture-upgrade-model' AND coalesce(provider,'')='' AND tokens_in=3 AND tokens_out=2 AND tokens_reasoning IS NULL AND cost_usd IS NULL"),1);
}
#[test]
fn TestIngestOnAPreCleanupDatabaseInstallsNoExactPayloadGuards() {
    let p = Lab::new();
    for _ in 0..2 {
        p.core().execute_batch("INSERT INTO memories(layer,content,origin,status) VALUES ('project','duplicate fixture before the dedup apply','agent','active')").unwrap();
    }
    transcript::seed(&p.home);
    ingest(&p, None, &|_| {});
    assert_eq!(p.num("SELECT count(*) FROM exchanges"), 1);
    assert_eq!(
        p.num(
            "SELECT count(*) FROM memories WHERE content='duplicate fixture before the dedup apply'"
        ),
        2
    );
    assert_eq!(
        p.num(
            "SELECT count(*) FROM sqlite_master WHERE type='index' AND name LIKE '%_exact_payload'"
        ),
        0
    );
}
#[test]
fn TestInitBedrockIncludesTheDeclaredAnthropicExport() {
    let p = Lab::new();
    let dir = p.home.join("export");
    fs::create_dir(&dir).unwrap();
    let src = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/ingest/testdata/anthropic-export");
    for name in ["conversations.json", "memories.json"] {
        fs::copy(src.join(name), dir.join(name)).unwrap();
    }
    let answer = ingest(&p, Some(dir.to_str().unwrap()), &|_| {});
    assert_eq!(answer["scanned"]["claude_web_export_files"], 2);
    assert_eq!(
        db::bedrock(&p.core()).unwrap()["timestamp"],
        "2025-04-02T07:00:00.000Z"
    );
}
#[test]
fn TestFirstOrdinaryCallUpgradesTheTokenizerWithProgress() {
    let p = Lab::new();
    db::prepare_core(&p.core(), &p, &|_| {}).unwrap();
    p.core().execute_batch("INSERT INTO memories(layer,content,origin) VALUES ('project','the synthetic café serves a spicy jalapeño tasting','agent');
 INSERT INTO memories_fts(memories_fts) VALUES ('delete-all');
 DELETE FROM search_state WHERE key='lexical_index' OR key LIKE 'lexical_index:%';
 UPDATE search_state SET value='rebuilding-unicode61-remove-diacritics-2' WHERE key='lexical_tokenizer'").unwrap();
    let seen = std::cell::Cell::new(false);
    let v = ingest(&p, None, &|line| {
        if line.contains("rebuilding for accent-insensitive search") {
            seen.set(true);
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
    });
    assert!(seen.get());
    assert_eq!(v["index"]["lexical_built"], true);
    assert!(v["index"]["elapsed_ms"].as_u64().unwrap() >= 20);
    assert_eq!(
        p.num(
            "SELECT count(*) FROM memories_fts WHERE memories_fts MATCH '\"cafe\" AND \"jalapeno\"'"
        ),
        1
    );
}
#[test]
fn TestIngestNarratesEachSourceAndItsDelta() {
    let p = Lab::new();
    ingest(&p, None, &|_| {});
    transcript::seed(&p.home);
    let lines = std::cell::RefCell::new(Vec::new());
    ingest(&p, None, &|line| lines.borrow_mut().push(line.to_owned()));
    let lines = lines.into_inner();
    let start = lines
        .iter()
        .position(|s| s == "ingest: reading claude")
        .unwrap();
    let end = lines
        .iter()
        .position(|s| s == "ingest: claude complete · sessions=1 · exchanges=1 memories=1")
        .unwrap_or_else(|| panic!("{lines:?}"));
    assert!(start < end);
}
