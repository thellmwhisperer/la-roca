//! Decoration is opt-in by the destination. Unknown writers are plain.
use std::{
    any::Any,
    ffi::OsStr,
    fs::File,
    io::{IsTerminal, Stderr, Stdout},
};
pub(crate) fn terminal(writer: &dyn Any) -> bool {
    writer
        .downcast_ref::<Stdout>()
        .is_some_and(IsTerminal::is_terminal)
        || writer
            .downcast_ref::<Stderr>()
            .is_some_and(IsTerminal::is_terminal)
        || writer
            .downcast_ref::<File>()
            .is_some_and(IsTerminal::is_terminal)
}
fn allowed(no_color: Option<&OsStr>) -> bool {
    no_color.is_none_or(OsStr::is_empty)
}
fn style(text: &str, code: &str, on: bool) -> String {
    if on {
        format!("{code}{text}\x1b[0m")
    } else {
        text.into()
    }
}
pub(crate) fn paint(out: &dyn Any, code: &str, text: &str) -> String {
    style(
        text,
        code,
        terminal(out) && allowed(std::env::var_os("NO_COLOR").as_deref()),
    )
}
fn mark(out: &dyn Any, ready: bool) -> String {
    if ready {
        paint(out, "\x1b[32m", "[ok]")
    } else {
        paint(out, "\x1b[31m", "[no]")
    }
}
pub(crate) fn diagnosis(out: &dyn Any, text: &str) -> String {
    if !terminal(out) {
        return text.to_owned();
    }
    text.replace("[ok]", &mark(out, true))
        .replace("[no]", &mark(out, false))
}

#[cfg(test)]
#[path = "../tests/cli/style.rs"]
mod tests;
