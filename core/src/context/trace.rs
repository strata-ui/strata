//! `STRATA_TRACE=file.json` (spec 27.4): a timeline of the frame pipeline in Chrome's trace
//! event format, for `chrome://tracing` and Perfetto.
//!
//! The file uses the JSON array form, which may end without the closing bracket, so a trace
//! of an app that crashed still loads.

use std::fs::File;
use std::io::{BufWriter, Write};
use std::time::Instant;

/// Writes one trace.
#[derive(Debug)]
pub(super) struct Tracer {
    out: BufWriter<File>,
    start: Instant,
}

impl Tracer {
    /// Opens `path`; `None` if it cannot be created (the app runs on without a trace).
    pub(super) fn create(path: &str) -> Option<Self> {
        let mut out = BufWriter::new(File::create(path).ok()?);
        out.write_all(b"[\n").ok()?;
        Some(Self {
            out,
            start: Instant::now(),
        })
    }

    fn micros(&self, at: Instant) -> u128 {
        at.saturating_duration_since(self.start).as_micros()
    }

    /// A complete event (`ph: X`) from `begin` to now; `false` when writing failed.
    pub(super) fn span(&mut self, name: &str, begin: Instant) -> bool {
        let (ts, end) = (self.micros(begin), self.micros(Instant::now()));
        writeln!(
            self.out,
            "{{\"name\":\"{name}\",\"cat\":\"frame\",\"ph\":\"X\",\"ts\":{ts},\"dur\":{},\"pid\":1,\"tid\":1}},",
            end.saturating_sub(ts)
        )
        .is_ok()
    }

    /// A counter event (`ph: C`), e.g. the number of events a frame delivered.
    pub(super) fn counter(&mut self, name: &str, value: u64) -> bool {
        let ts = self.micros(Instant::now());
        writeln!(
            self.out,
            "{{\"name\":\"{name}\",\"ph\":\"C\",\"ts\":{ts},\"pid\":1,\"args\":{{\"value\":{value}}}}},"
        )
        .is_ok()
    }

    /// Flushes what was written, at the end of a frame.
    pub(super) fn flush(&mut self) -> bool {
        self.out.flush().is_ok()
    }
}

#[cfg(test)]
mod tests {
    use super::Tracer;
    use std::time::Instant;

    #[test]
    fn a_trace_is_a_json_array_of_complete_events() {
        let path = std::env::temp_dir().join(format!("strata-trace-{}.json", std::process::id()));
        let Some(mut trace) = Tracer::create(&path.to_string_lossy()) else {
            return;
        };
        assert!(trace.span("layout", Instant::now()));
        assert!(trace.counter("events", 3));
        assert!(trace.flush());
        drop(trace);
        let text = std::fs::read_to_string(&path).unwrap_or_default();
        let _ = std::fs::remove_file(&path);
        // the array form may stay open; closed, it is valid JSON
        let closed = format!("{}]", text.trim_end().trim_end_matches(','));
        let parsed: serde_json::Value = serde_json::from_str(&closed).unwrap_or_default();
        let events = parsed.as_array().map_or(0, Vec::len);
        assert_eq!(events, 2);
        assert_eq!(parsed[0]["ph"], "X");
        assert_eq!(parsed[1]["args"]["value"], 3);
    }
}
