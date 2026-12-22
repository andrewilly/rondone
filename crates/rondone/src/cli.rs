//! Command line parsing for the `rondone` binary.

use std::time::Duration;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
pub const DEFAULT_SMOKE_TIMEOUT_SECS: u64 = 20;

/// Parsed command line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cli {
    /// Optional URL to open on startup (raw: it goes through address resolution).
    pub url: Option<String>,
    /// Headless-friendly verification mode used by CI: load the URL, report
    /// whether the page load finished, then exit.
    pub smoke: bool,
    /// Maximum time to wait for the page load in smoke mode.
    pub smoke_timeout: Duration,
    pub help: bool,
    pub version: bool,
}

impl Default for Cli {
    fn default() -> Self {
        Self {
            url: None,
            smoke: false,
            smoke_timeout: Duration::from_secs(DEFAULT_SMOKE_TIMEOUT_SECS),
            help: false,
            version: false,
        }
    }
}

/// Parse arguments without the program name.
pub fn parse<I>(args: I) -> Result<Cli, String>
where
    I: IntoIterator<Item = String>,
{
    let mut cli = Cli::default();
    let mut args = args.into_iter();
    let mut positional_only = false;

    while let Some(arg) = args.next() {
        if positional_only || !arg.starts_with('-') || arg == "-" {
            if cli.url.is_some() {
                return Err(format!("unexpected argument: {arg}"));
            }
            cli.url = Some(arg);
            continue;
        }
        match arg.as_str() {
            "--" => positional_only = true,
            "-h" | "--help" => cli.help = true,
            "-V" | "--version" => cli.version = true,
            "--smoke" => cli.smoke = true,
            "--smoke-timeout" => {
                let value = args
                    .next()
                    .ok_or_else(|| "--smoke-timeout requires a value in seconds".to_string())?;
                let secs: u64 = value
                    .parse()
                    .map_err(|_| format!("invalid --smoke-timeout value: {value}"))?;
                if secs == 0 {
                    return Err("--smoke-timeout must be greater than zero".to_string());
                }
                cli.smoke_timeout = Duration::from_secs(secs);
            }
            other => return Err(format!("unknown option: {other}")),
        }
    }

    Ok(cli)
}

pub fn usage() -> String {
    format!(
        "rondone {VERSION}\n\
         The smallest, fastest cross-platform web browser shell.\n\
         \n\
         USAGE:\n\
         \x20   rondone [OPTIONS] [URL]\n\
         \n\
         ARGUMENTS:\n\
         \x20   URL                          Address to open on startup (URL or search query)\n\
         \n\
         OPTIONS:\n\
         \x20   --smoke                      Load the URL, verify chrome and tabs, then exit (for CI)\n\
         \x20   --smoke-timeout <SECONDS>    Timeout for --smoke (default: {DEFAULT_SMOKE_TIMEOUT_SECS})\n\
         \x20   -h, --help                   Print this help\n\
         \x20   -V, --version                Print the version\n"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse_str(args: &[&str]) -> Result<Cli, String> {
        parse(args.iter().map(|s| s.to_string()))
    }

    #[test]
    fn defaults() {
        let cli = parse_str(&[]).unwrap();
        assert_eq!(cli, Cli::default());
        assert!(!cli.smoke);
        assert_eq!(cli.smoke_timeout, Duration::from_secs(20));
    }

    #[test]
    fn positional_url() {
        let cli = parse_str(&["example.com"]).unwrap();
        assert_eq!(cli.url.as_deref(), Some("example.com"));
    }

    #[test]
    fn flags_and_url() {
        let cli = parse_str(&["--smoke", "--smoke-timeout", "5", "https://example.com"]).unwrap();
        assert!(cli.smoke);
        assert_eq!(cli.smoke_timeout, Duration::from_secs(5));
        assert_eq!(cli.url.as_deref(), Some("https://example.com"));
    }

    #[test]
    fn double_dash_stops_option_parsing() {
        let cli = parse_str(&["--", "--weird-url"]).unwrap();
        assert_eq!(cli.url.as_deref(), Some("--weird-url"));
    }

    #[test]
    fn errors() {
        assert!(parse_str(&["--nope"]).is_err());
        assert!(parse_str(&["--smoke-timeout"]).is_err());
        assert!(parse_str(&["--smoke-timeout", "abc"]).is_err());
        assert!(parse_str(&["--smoke-timeout", "0"]).is_err());
        assert!(parse_str(&["a", "b"]).is_err());
    }

    #[test]
    fn help_and_version() {
        let cli = parse_str(&["--help"]).unwrap();
        assert!(cli.help);
        let cli = parse_str(&["-V"]).unwrap();
        assert!(cli.version);
        assert!(usage().contains("rondone"));
    }
}
