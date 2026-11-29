use std::io::{self, IsTerminal};
use std::sync::atomic::{AtomicBool, Ordering};

static ENABLED: AtomicBool = AtomicBool::new(false);

pub(crate) fn enable_if_supported() {
    let supported = io::stdout().is_terminal()
        && std::env::var_os("NO_COLOR").is_none_or(|v| v.is_empty())
        && !matches!(std::env::var("TERM"), Ok(t) if t == "dumb");
    ENABLED.store(supported, Ordering::Relaxed);
}

fn wrap(text: &str, code: &str) -> String {
    if !ENABLED.load(Ordering::Relaxed) {
        return text.to_string();
    }
    format!("{code}{text}\x1b[0m")
}

pub(crate) fn bold(text: &str) -> String {
    wrap(text, "\x1b[1m")
}

pub(crate) fn red(text: &str) -> String {
    wrap(text, "\x1b[31m")
}

pub(crate) fn green(text: &str) -> String {
    wrap(text, "\x1b[32m")
}

pub(crate) fn dim(text: &str) -> String {
    wrap(text, "\x1b[90m")
}

#[cfg(test)]
pub(crate) fn set_for_test(enabled: bool) {
    ENABLED.store(enabled, Ordering::Relaxed);
}

#[cfg(test)]
pub(crate) fn lock_style() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: std::sync::OnceLock<std::sync::Mutex<()>> = std::sync::OnceLock::new();
    LOCK.get_or_init(|| std::sync::Mutex::new(())).lock().unwrap()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_wrap_respects_enabled_flag() {
        let _guard = lock_style();
        assert_eq!(bold("Commands:"), "Commands:");
        assert_eq!(red("Error:"), "Error:");
        assert_eq!(green("100.00"), "100.00");

        ENABLED.store(true, Ordering::Relaxed);
        assert_eq!(bold("x"), "\x1b[1mx\x1b[0m");
        assert_eq!(red("x"), "\x1b[31mx\x1b[0m");
        assert_eq!(green("x"), "\x1b[32mx\x1b[0m");

        ENABLED.store(false, Ordering::Relaxed);
        assert_eq!(bold("x"), "x");
    }
}
