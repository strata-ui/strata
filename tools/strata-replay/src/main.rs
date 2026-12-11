//! `strata-replay` (spec 27.4): plays back a `.strec` recording (spec 27.5), with a window or
//! headless, for bug reports and regression tests.
//!
//! ```text
//! strata-replay session.strec               # windows as recorded, in recorded time
//! strata-replay session.strec --headless    # no display, as fast as possible
//! ```
//!
//! Command buffers go to a new context in recorded order; path resources come from the
//! recording, so the files of the original app are not needed. The replay reports how many
//! buffers it played and the diagnostics the core reported, and fails when the core reported
//! errors the recording did not have.

mod strec;

use std::collections::{HashMap, VecDeque};
use std::process::ExitCode;
use std::time::{Duration, Instant};

use strata::context::init_flags;
use strata::schema::enums::severity;
use strata::schema::event_type;
use strata::{Config, Context};

use strec::{Entry, Recording};

const EVENT_BUFFER: usize = 4 << 20;
/// Frames after the last command, so late events (resources, layout queries) arrive.
const SETTLE_FRAMES: usize = 20;

#[derive(Debug, Default)]
struct Options {
    file: Option<String>,
    headless: bool,
}

fn parse(args: impl Iterator<Item = String>) -> Result<Options, String> {
    let mut out = Options::default();
    for arg in args {
        match arg.as_str() {
            "--headless" => out.headless = true,
            other if other.starts_with("--") => return Err(format!("unknown option {other}")),
            other => out.file = Some(other.to_owned()),
        }
    }
    Ok(out)
}

/// Error diagnostics (spec 24) by node and code, counted.
type Errors = HashMap<(u32, u32), usize>;

/// Adds the error diagnostics of an event buffer to `errors`.
fn count_errors(buffer: &[u8], errors: &mut Errors) {
    let word = |at: usize| {
        buffer
            .get(at..at + 4)
            .map_or(0, |w| u32::from_le_bytes([w[0], w[1], w[2], w[3]]))
    };
    for i in 0..usize::try_from(word(8)).unwrap_or(0) {
        let at = 32 + 32 * i;
        let head = word(at);
        let (ty, sub) = (head & 0xFFFF, head >> 16);
        if ty == u32::from(event_type::DIAGNOSTIC) && sub == severity::ERROR {
            *errors.entry((word(at + 4), word(at + 8))).or_default() += 1;
        }
    }
}

/// Errors of the replay the recording did not have (by node and code).
fn new_errors(replayed: &Errors, recorded: &Errors) -> usize {
    replayed
        .iter()
        .map(|(key, n)| n.saturating_sub(recorded.get(key).copied().unwrap_or(0)))
        .sum()
}

fn config(recording: &Recording, headless: bool) -> Result<Config, String> {
    let json = recording.config()?;
    let text = |name: &str| json.get(name).and_then(|v| v.as_str()).map(str::to_owned);
    let flags = json
        .get("flags")
        .and_then(serde_json::Value::as_u64)
        .and_then(|f| u32::try_from(f).ok())
        .unwrap_or(0);
    // a replay is no embedded session: its windows are its own
    let mut flags = flags & !init_flags::EMBEDDED;
    if headless {
        flags |= init_flags::HEADLESS;
    }
    Ok(Config {
        flags,
        app_id: text("app_id").unwrap_or_else(|| "dev.strata.replay".to_owned()),
        app_name: text("app_name").unwrap_or_else(|| "Replay".to_owned()),
        app_version: text("app_version"),
        resource_root: text("resource_root"),
        renderer: json
            .get("renderer")
            .and_then(serde_json::Value::as_u64)
            .and_then(|r| u32::try_from(r).ok())
            .unwrap_or(0),
        ..Config::default()
    })
}

fn replay(options: &Options) -> Result<bool, String> {
    let file = options
        .file
        .as_deref()
        .ok_or("usage: strata-replay FILE.strec [--headless]")?;
    let bytes = std::fs::read(file).map_err(|e| format!("cannot read {file}: {e}"))?;
    let recording = Recording::parse(&bytes)?;
    let context = Context::new(&config(&recording, options.headless)?)
        .map_err(|e| format!("the core refused the configuration: {e:?}"))?;
    let mut resources: HashMap<u32, VecDeque<Option<Vec<u8>>>> = HashMap::new();
    for entry in &recording.entries {
        if let Entry::Resource { id, content, .. } = entry {
            resources.entry(*id).or_default().push_back(content.clone());
        }
    }
    let mut recorded_errors = Errors::new();
    for entry in &recording.entries {
        if let Entry::Events { buffer } = entry {
            count_errors(buffer, &mut recorded_errors);
        }
    }
    let mut events = vec![0; EVENT_BUFFER];
    let (mut commands, mut buffers) = (0usize, 0usize);
    let mut errors = Errors::new();
    let mut frame = |context: &Context, errors: &mut Errors, buffers: &mut usize| {
        loop {
            match context.frame(0, &mut events) {
                Ok(out) => {
                    if out.events > 0 {
                        *buffers += 1;
                        count_errors(events.get(..out.written).unwrap_or(&[]), errors);
                    }
                    return Ok(());
                }
                // an event larger than the buffer: a larger one takes it (spec 02.2)
                Err(strata::Error::InvalidArgument) if events.len() < (256 << 20) => {
                    events.resize(events.len() * 2, 0);
                }
                Err(e) => return Err(format!("frame failed: {e:?}")),
            }
        }
    };
    let start = Instant::now();
    for entry in &recording.entries {
        let Entry::Commands { time_us, buffer } = entry else {
            continue;
        };
        if !options.headless {
            // windows replay in recorded time, so a person can watch
            let due = start + Duration::from_micros(*time_us);
            while Instant::now() < due {
                frame(&context, &mut errors, &mut buffers)?;
                std::thread::sleep(Duration::from_millis(2).min(due - Instant::now()));
            }
        }
        let buffer = strec::inline_resources(buffer, &mut resources);
        context
            .submit(&buffer)
            .map_err(|e| format!("command buffer {commands} refused: {e:?}"))?;
        commands += 1;
        frame(&context, &mut errors, &mut buffers)?;
    }
    for _ in 0..SETTLE_FRAMES {
        frame(&context, &mut errors, &mut buffers)?;
    }
    let _ = context.shutdown();
    let new = new_errors(&errors, &recorded_errors);
    log(&format!(
        "replayed {commands} command buffers; {buffers} event buffers; {} error \
         diagnostics, {new} of them not in the recording",
        errors.values().sum::<usize>()
    ));
    Ok(new == 0)
}

#[expect(
    clippy::print_stderr,
    reason = "the replay's report for the person running it"
)]
fn log(message: &str) {
    eprintln!("strata-replay: {message}");
}

fn main() -> ExitCode {
    match parse(std::env::args().skip(1)).and_then(|o| replay(&o)) {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => {
            log("the replay reported more errors than the recording");
            ExitCode::FAILURE
        }
        Err(message) => {
            log(&message);
            ExitCode::from(2)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Errors, new_errors};

    #[test]
    fn only_errors_the_recording_did_not_have_count() {
        let recorded = Errors::from([((5, 3), 1)]);
        assert_eq!(new_errors(&Errors::from([((5, 3), 1)]), &recorded), 0);
        // the same number of errors, but another one
        assert_eq!(new_errors(&Errors::from([((6, 3), 1)]), &recorded), 1);
        assert_eq!(new_errors(&Errors::from([((5, 3), 3)]), &recorded), 2);
    }
}
