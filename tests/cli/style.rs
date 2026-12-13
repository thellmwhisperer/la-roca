#![allow(non_snake_case)]
use super::*;
#[test]
fn TestTermAwareIsFalseForABuffer() {
    assert!(!terminal(&Vec::<u8>::new()));
}
#[test]
fn TestPaintEmitsNoCodesWithoutATerminal() {
    let buf = Vec::<u8>::new();
    for s in ["[ok]", "query planner", "1908"] {
        assert_eq!(paint(&buf, "\x1b[32m", s), s);
    }
}
#[test]
fn TestStyleWrapsOnlyWhenOn() {
    assert_eq!(style("memory", "\x1b[36m", false), "memory");
    assert_eq!(style("memory", "\x1b[36m", true), "\x1b[36mmemory\x1b[0m");
}
#[test]
fn TestColorAllowedHonoursNoColor() {
    assert!(allowed(None));
    assert!(allowed(Some(OsStr::new(""))));
    assert!(!allowed(Some(OsStr::new("1"))));
}
#[test]
fn TestMarkIsLiteralOffATerminal() {
    let out = Vec::<u8>::new();
    assert_eq!(mark(&out, true), "[ok]");
    assert_eq!(mark(&out, false), "[no]");
    assert_eq!(
        diagnosis(&out, "[ok] local\n[no] external"),
        "[ok] local\n[no] external"
    );
}
