//! Per-user configuration directory, resolved without any external crate.

use std::path::PathBuf;

const APP_DIR: &str = "rondone";

/// Directory where Rondone stores `settings.json` and `history.json`.
///
/// - macOS: `~/Library/Application Support/rondone`
/// - Windows: `%APPDATA%\rondone`
/// - Linux/BSD: `$XDG_CONFIG_HOME/rondone` or `~/.config/rondone`
pub fn config_dir() -> PathBuf {
    config_dir_from(|key| std::env::var(key).ok())
}

/// Pure implementation of [`config_dir`], parameterised over the environment
/// lookup so the platform rules can be tested.
pub fn config_dir_from(get: impl Fn(&str) -> Option<String>) -> PathBuf {
    if cfg!(target_os = "macos") {
        home(&get)
            .join("Library")
            .join("Application Support")
            .join(APP_DIR)
    } else if cfg!(windows) {
        non_empty(get("APPDATA"))
            .map(PathBuf::from)
            .unwrap_or_else(|| home(&get))
            .join(APP_DIR)
    } else {
        match non_empty(get("XDG_CONFIG_HOME")) {
            Some(xdg) => PathBuf::from(xdg).join(APP_DIR),
            None => home(&get).join(".config").join(APP_DIR),
        }
    }
}

/// Directory where Rondone saves downloaded files.
///
/// - macOS / Linux: `~/Downloads`
/// - Windows: `%USERPROFILE%\Downloads`
pub fn downloads_dir() -> PathBuf {
    downloads_dir_from(|key| std::env::var(key).ok())
}

/// Pure implementation of [`downloads_dir`].
pub fn downloads_dir_from(get: impl Fn(&str) -> Option<String>) -> PathBuf {
    if cfg!(windows) {
        non_empty(get("USERPROFILE"))
            .or_else(|| non_empty(get("HOME")))
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("."))
            .join("Downloads")
    } else {
        home(&get).join("Downloads")
    }
}

fn non_empty(value: Option<String>) -> Option<String> {
    value.filter(|v| !v.is_empty())
}

fn home(get: impl Fn(&str) -> Option<String>) -> PathBuf {
    non_empty(get("HOME"))
        .or_else(|| non_empty(get("USERPROFILE")))
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env<'a>(pairs: &'a [(&'a str, &'a str)]) -> impl Fn(&str) -> Option<String> + 'a {
        move |key| {
            pairs
                .iter()
                .find(|(k, _)| *k == key)
                .map(|(_, v)| (*v).to_string())
        }
    }

    #[test]
    fn macos_uses_application_support() {
        if !cfg!(target_os = "macos") {
            return;
        }
        let dir = config_dir_from(env(&[("HOME", "/Users/ada")]));
        assert_eq!(
            dir,
            PathBuf::from("/Users/ada/Library/Application Support/rondone")
        );
    }

    #[test]
    fn windows_uses_appdata() {
        if !cfg!(windows) {
            return;
        }
        let dir = config_dir_from(env(&[("APPDATA", "C:\\Users\\ada\\AppData\\Roaming")]));
        assert_eq!(
            dir,
            PathBuf::from("C:\\Users\\ada\\AppData\\Roaming").join("rondone")
        );
    }

    #[test]
    fn linux_prefers_xdg_then_falls_back_to_home() {
        if cfg!(any(target_os = "macos", windows)) {
            return;
        }
        let xdg = config_dir_from(env(&[
            ("HOME", "/home/ada"),
            ("XDG_CONFIG_HOME", "/tmp/cfg"),
        ]));
        assert_eq!(xdg, PathBuf::from("/tmp/cfg/rondone"));
        let fallback = config_dir_from(env(&[("HOME", "/home/ada")]));
        assert_eq!(fallback, PathBuf::from("/home/ada/.config/rondone"));
    }

    #[test]
    fn missing_environment_never_panics() {
        let dir = config_dir_from(env(&[]));
        assert!(dir.ends_with("rondone"));
    }

    #[test]
    fn downloads_dir_lives_in_the_home_directory() {
        if cfg!(windows) {
            let dir = downloads_dir_from(env(&[("USERPROFILE", "C:\\Users\\ada")]));
            assert_eq!(dir, PathBuf::from("C:\\Users\\ada").join("Downloads"));
        } else {
            let dir = downloads_dir_from(env(&[("HOME", "/home/ada")]));
            assert_eq!(dir, PathBuf::from("/home/ada/Downloads"));
        }
    }
}
