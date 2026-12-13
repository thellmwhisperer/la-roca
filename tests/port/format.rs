#![allow(non_snake_case)]
use crate::toon::*;
#[test]
fn TestQuoteEscapesControlCharacters() {
    for (input, expected) in [
        ("a\x1bb", r#""a\u001bb""#),
        ("a\x07b", r#""a\u0007b""#),
        ("a\x08b", r#""a\u0008b""#),
        ("a\rb", r#""a\rb""#),
        ("a\tb", r#""a\tb""#),
        ("a\nb", r#""a\nb""#),
        (r"a\b", r#""a\\b""#),
        ("a\"b", r#""a\"b""#),
    ] {
        assert_eq!(quote(input), expected)
    }
    for plain in ["hello", "123", "null", "-x", "#x", "a,b", ""] {
        assert_eq!(quote(plain), format!("\"{plain}\""))
    }
}

#[test]
fn TestStringQuotesControlCharacters() {
    assert_eq!(string("a\x1bb"), r#""a\u001bb""#);
    assert_eq!(string("plain"), "plain");
}

#[test]
fn TestNeedsQuotesControlCharacter() {
    assert!(full("a\x1bb").starts_with('"'));
    assert_eq!(full("hello"), "hello");
}

#[test]
fn TestRenderHelp() {
    assert_eq!(help(&[]).trim_end(), "help[0]:");
    assert_eq!(
        help(&["line one", "line two"]).trim_end(),
        "help[2]:\n  - line one\n  - line two"
    );
}

#[test]
fn TestKey() {
    for k in ["hello", "_private", "a.b"] {
        assert_eq!(key(k), k)
    }
    assert_eq!(key("hello world"), "\"hello world\"");
}
