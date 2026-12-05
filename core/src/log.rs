//! The logging facade (spec 24.4): `STRATA_LOG` decides what goes to standard error.
//!
//! Standard error is the only sink: nothing leaves the process (N7, no telemetry). The
//! variable is read once; a message below the configured level is never formatted.
//!
//! `STRATA_LOG` is a comma-separated list of directives: a level (`error`, `warn`, `info`,
//! `debug`, `trace`, `off`) for every module, or `module=level` for one module and the
//! modules below it, like `strata::layout=debug`. The longest matching module wins. Unknown
//! levels and empty directives are ignored. Without the variable nothing is logged except the
//! crash summary of spec 24.5.

use std::any::Any;
use std::fmt::Arguments;
use std::io::Write as _;
use std::sync::OnceLock;

/// Severity of a log message (spec 24.4, codestyle-general.md "Levels").
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Level {
    /// An operation failed.
    Error = 1,
    /// Degraded but continuing.
    Warn = 2,
    /// Lifecycle events, never per frame.
    Info = 3,
    /// Details.
    Debug = 4,
    /// More details.
    Trace = 5,
}

impl Level {
    fn name(self) -> &'static str {
        match self {
            Self::Error => "ERROR",
            Self::Warn => "WARN",
            Self::Info => "INFO",
            Self::Debug => "DEBUG",
            Self::Trace => "TRACE",
        }
    }
}

/// Directives beyond this count are ignored: the filter stays small whatever the variable holds.
const MAX_DIRECTIVES: usize = 64;

/// A parsed `STRATA_LOG`: the highest level per module prefix (0 = off).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Filter {
    /// Level for modules no directive names; `None` when no directive sets one.
    default: Option<u8>,
    /// `(module, level)`, longest module first.
    modules: Vec<(String, u8)>,
}

fn level_value(text: &str) -> Option<u8> {
    Some(match text.trim().to_ascii_lowercase().as_str() {
        "off" => 0,
        "error" => Level::Error as u8,
        "warn" => Level::Warn as u8,
        "info" => Level::Info as u8,
        "debug" => Level::Debug as u8,
        "trace" => Level::Trace as u8,
        _ => return None,
    })
}

impl Filter {
    /// Parses the value of `STRATA_LOG`; total on any input (N6).
    pub(crate) fn parse(spec: &str) -> Self {
        let mut filter = Self::default();
        for directive in spec.split(',').take(MAX_DIRECTIVES) {
            match directive.split_once('=') {
                Some((module, level)) => {
                    let module = module.trim();
                    if let (false, Some(level)) = (module.is_empty(), level_value(level)) {
                        filter.modules.retain(|(m, _)| m != module);
                        filter.modules.push((module.to_owned(), level));
                    }
                }
                None => {
                    if let Some(level) = level_value(directive) {
                        filter.default = Some(level);
                    }
                }
            }
        }
        filter
            .modules
            .sort_by(|a, b| b.0.len().cmp(&a.0.len()).then_with(|| a.0.cmp(&b.0)));
        filter
    }

    /// Whether a message of `level` from `module` is written.
    pub(crate) fn enabled(&self, level: Level, module: &str) -> bool {
        let max = self.rule(module).or(self.default).unwrap_or(0);
        level as u8 <= max
    }

    /// The crash summary is written unless `STRATA_LOG` explicitly turns `module` off.
    fn crash_enabled(&self, module: &str) -> bool {
        self.rule(module)
            .or(self.default)
            .is_none_or(|level| level > 0)
    }

    /// The level of the longest directive naming `module` or a module above it.
    fn rule(&self, module: &str) -> Option<u8> {
        self.modules
            .iter()
            .find(|(prefix, _)| {
                module
                    .strip_prefix(prefix.as_str())
                    .is_some_and(|rest| rest.is_empty() || rest.starts_with("::"))
            })
            .map(|(_, level)| *level)
    }
}

fn filter() -> &'static Filter {
    static FILTER: OnceLock<Filter> = OnceLock::new();
    FILTER.get_or_init(|| {
        std::env::var("STRATA_LOG")
            .map(|spec| Filter::parse(&spec))
            .unwrap_or_default()
    })
}

/// Whether a message of `level` from `module` would be written; check it before formatting.
pub(crate) fn enabled(level: Level, module: &str) -> bool {
    filter().enabled(level, module)
}

/// One log line: `[strata LEVEL module] message`.
fn line(level: Level, module: &str, args: Arguments<'_>) -> String {
    format!("[strata {} {module}] {args}\n", level.name())
}

/// Writes one line to standard error in one call, so lines of threads do not interleave.
fn emit(text: &str) {
    // a log that cannot be written is dropped: logging never fails the caller
    let _ = std::io::stderr().lock().write_all(text.as_bytes());
}

/// Writes a message if `STRATA_LOG` allows it. Use the `log!` macro instead.
pub(crate) fn write(level: Level, module: &str, args: Arguments<'_>) {
    if enabled(level, module) {
        emit(&line(level, module, args));
    }
}

/// Logs a message: `log!(Level::Info, "context created")`. Formats only when enabled.
macro_rules! log {
    ($level:expr, $($arg:tt)+) => {
        if $crate::log::enabled($level, module_path!()) {
            $crate::log::write($level, module_path!(), format_args!($($arg)+));
        }
    };
}

/// The message of a caught panic, or a placeholder for payloads that are not text.
pub(crate) fn panic_message(payload: &(dyn Any + Send)) -> &str {
    payload
        .downcast_ref::<&str>()
        .copied()
        .or_else(|| payload.downcast_ref::<String>().map(String::as_str))
        .unwrap_or("(no message)")
}

/// The crash summary of spec 24.5: version, platform, last batch and the panic message.
pub(crate) fn crash_summary(last_batch: Option<u32>, payload: &(dyn Any + Send)) -> String {
    let batch = last_batch.map_or_else(|| "none".to_owned(), |id| id.to_string());
    format!(
        "core panicked, the context answers STRATA_E_INTERNAL from now on: strata {} on {}-{}, \
         last batch {batch}: {}",
        env!("CARGO_PKG_VERSION"),
        std::env::consts::OS,
        std::env::consts::ARCH,
        panic_message(payload),
    )
}

/// Writes the crash summary (spec 24.5), also without `STRATA_LOG`.
pub(crate) fn crash(last_batch: Option<u32>, payload: &(dyn Any + Send)) {
    let module = module_path!();
    if filter().crash_enabled(module) {
        let summary = crash_summary(last_batch, payload);
        emit(&line(Level::Error, module, format_args!("{summary}")));
    }
}

#[cfg(test)]
mod tests {
    use super::{Filter, Level, crash_summary, line, panic_message};

    #[test]
    fn levels_and_modules() {
        let f = Filter::parse("warn, strata::layout=debug,strata::layout::flex=off");
        assert!(f.enabled(Level::Warn, "strata::context"));
        assert!(!f.enabled(Level::Info, "strata::context"));
        assert!(f.enabled(Level::Debug, "strata::layout"));
        assert!(f.enabled(Level::Debug, "strata::layout::grid"));
        assert!(!f.enabled(Level::Trace, "strata::layout"));
        assert!(!f.enabled(Level::Error, "strata::layout::flex"));
        // a prefix matches whole module names only
        assert!(!f.enabled(Level::Debug, "strata::layouter"));
        assert!(Filter::parse("TRACE").enabled(Level::Trace, "strata"));
    }

    #[test]
    fn unset_and_garbage_log_nothing_but_crashes() {
        for spec in ["", ",,,", "loud", "=debug", "strata=", "\u{0}=\u{ffff}"] {
            let f = Filter::parse(spec);
            assert!(!f.enabled(Level::Error, "strata::context"), "{spec:?}");
            assert!(f.crash_enabled("strata::log"), "{spec:?}");
        }
        // only an explicit `off` silences the crash summary
        assert!(!Filter::parse("off").crash_enabled("strata::log"));
        assert!(!Filter::parse("info,strata::log=off").crash_enabled("strata::log"));
        assert!(Filter::parse("strata::layout=off").crash_enabled("strata::log"));
        // bounded: a huge variable keeps at most MAX_DIRECTIVES rules
        let long = "strata::a=debug,".repeat(10_000);
        assert_eq!(Filter::parse(&long).modules.len(), 1);
    }

    #[test]
    fn crash_summary_names_version_platform_batch_and_message() {
        let text = crash_summary(Some(42), &"boom");
        assert!(text.contains(env!("CARGO_PKG_VERSION")), "{text}");
        assert!(text.contains(std::env::consts::OS), "{text}");
        assert!(text.contains("last batch 42"), "{text}");
        assert!(text.ends_with(": boom"), "{text}");
        assert!(crash_summary(None, &String::from("x")).contains("last batch none"));
        assert_eq!(panic_message(&7_u32), "(no message)");
        assert_eq!(
            line(Level::Warn, "strata::a", format_args!("b {}", 1)),
            "[strata WARN strata::a] b 1\n"
        );
    }
}
