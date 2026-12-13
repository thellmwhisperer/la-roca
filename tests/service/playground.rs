use super::*;

const PLUGIN: &str = ".roca/plugins/roca-playground/roca-playground";
#[test]
fn TestPlaygroundQuestionsRemainPositionalArguments() {
    let h = fixture();
    h.script(
        PLUGIN,
        r#"printf '%s\0' "$@" > "$HOME/argv"
echo '{}'
echo '{"stderr":"","query":{}}' >&2"#,
    );
    let s = server(&h);
    let mut c = s.session("claude-code", true);
    let file = h.db();
    for tool in ["roca_sql", "roca_explore"] {
        for q in [
            "--",
            "--read-only=false",
            "--db-path=other.db",
            "a normal question",
        ] {
            let explore = tool == "roca_explore";
            let verb = if explore { "explore" } else { "playground" };
            let mut args = json!({"query":q,"layer":"project","databases":"corpus"});
            let mut want = vec![
                "--transport",
                "--json",
                verb,
                "--db-path",
                file.to_str().unwrap(),
            ];
            if !explore {
                want.push("--sql-only")
            }
            want.extend(["--layer", "project", "--databases", "corpus"]);
            if explore {
                want.extend(["--max-chars", "900", "--deep"]);
                args["max_chars"] = json!(900);
                args["deep"] = json!(true)
            }
            want.extend(["--read-only", "--", q]);
            c.call(tool, args);
            let argv = fs::read_to_string(h.path("argv")).unwrap();
            assert_eq!(argv.split_terminator('\0').collect::<Vec<_>>(), want)
        }
    }
}
#[test]
fn TestPlaygroundExplorePreservesRequestedTextBudget() {
    let h = fixture();
    let wide = "x".repeat(800);
    let payload = json!({"question":"synthetic evidence","mode":"explore","path":"llm","columns":["text"],"rows":[{"text":wide}],"row_count":1,"degraded":"interpretation_error","model_sql":"SELECT original"});
    let audit = json!({"stderr":"","cleaned_sql":"SELECT repaired","query":{}});
    h.script(PLUGIN, &format!("echo '{payload}'\necho '{audit}' >&2"));
    let s = server(&h);
    let mut c = s.client();
    for n in [0, 900] {
        let r = c.call(
            "roca_explore",
            json!({"query":"synthetic evidence","max_chars":n}),
        );
        assert_eq!(r["_meta"]["sql"], "SELECT repaired");
        assert_eq!(r["_meta"]["raw_sql"], "SELECT original");
        assert!(render(&r).contains(&wide[..450]));
        assert_eq!(render(&r).contains(&wide), n == 900)
    }
}
#[test]
fn TestPlaygroundValidationErrorsPreserveDiagnosticsAndScrubDatabasePath() {
    let h = fixture();
    let diagnostic = format!("unknown database missing in {}\n", h.db().display());
    for d in [json!({"stderr":diagnostic}).to_string(), diagnostic] {
        h.script(PLUGIN, &format!("printf '%s\\n' '{d}' >&2\nexit 1"));
        let s = server(&h);
        let mut c = s.session("claude-code", true);
        for tool in ["roca_sql", "roca_explore"] {
            let msg = c.error(
                tool,
                json!({"query":"synthetic question","databases":"missing"}),
            );
            assert!(
                msg.contains("unknown database missing in the database"),
                "{msg}"
            );
            assert!(!msg.contains(h.db().to_str().unwrap()))
        }
    }
}
