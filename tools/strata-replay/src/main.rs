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

/// Error diagnostics in an event buffer (spec 24).
fn errors_in(buffer: &[u8]) -> usize {
    let count = buffer
        .get(8..12)
        .map_or(0, |w| u32::from_le_bytes([w[0], w[1], w[2], w[3]]));
    (0..usize::try_from(count).unwrap_or(0))
        .filter(|i| {
            let at = 32 + 32 * i;
            let ty = buffer
                .get(at..at + 2)
                .map(|w| u16::from_le_bytes([w[0], w[1]]));
            let sub = buffer
                .get(at + 2..at + 4)
                .map(|w| u16::from_le_bytes([w[0], w[1]]));
            ty == Some(event_type::DIAGNOSTIC) && sub.map(u32::from) == Some(severity::ERROR)
        })
        .count()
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
    let mut resources: HashMap<u32, VecDeque<Vec<u8>>> = HashMap::new();
    for entry in &recording.entries {
        if let Entry::Resource { id, content, .. } = entry {
            resources.entry(*id).or_default().push_back(content.clone());
        }
    }
    let recorded_errors: usize = recording
        .entries
        .iter()
        .map(|e| match e {
            Entry::Events { buffer, .. } => errors_in(buffer),
            _ => 0,
        })
        .sum();
    let mut events = vec![0; EVENT_BUFFER];
    let (mut commands, mut errors, mut buffers) = (0usize, 0usize, 0usize);
    let mut frame = |context: &Context, errors: &mut usize, buffers: &mut usize| {
        if let Ok(out) = context.frame(0, &mut events)
            && out.events > 0
        {
            *buffers += 1;
            *errors += errors_in(events.get(..out.written).unwrap_or(&[]));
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
                frame(&context, &mut errors, &mut buffers);
                std::thread::sleep(Duration::from_millis(2).min(due - Instant::now()));
            }
        }
        let buffer = strec::inline_resources(buffer, &mut resources);
        context
            .submit(&buffer)
            .map_err(|e| format!("command buffer {commands} refused: {e:?}"))?;
        commands += 1;
        frame(&context, &mut errors, &mut buffers);
    }
    for _ in 0..SETTLE_FRAMES {
        frame(&context, &mut errors, &mut buffers);
    }
    let _ = context.shutdown();
    log(&format!(
        "replayed {commands} command buffers; {buffers} event buffers; {errors} error \
         diagnostics (the recording had {recorded_errors})"
    ));
    Ok(errors <= recorded_errors)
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
