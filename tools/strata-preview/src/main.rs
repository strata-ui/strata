//! `strata-preview` (spec 27.4): shows all templates of a file with sample values in all
//! modes of a style.
//!
//! ```text
//! strata-preview widgets.kdl [--style style.kdl] [--headless --out DIR]
//! ```
//!
//! One window per mode of the style (Strata Standard without `--style`) lists the templates,
//! each labelled with its name; string parameters show their own name. With `--headless`
//! each window is written to `DIR/<mode>.png` instead (the whole list, however long), and
//! errors the core reports make the run fail.

mod plan;

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use strata::context::{Config, Context, init_flags};
use strata::schema::enums::severity;
use strata::schema::event_type;

/// Frames a headless preview runs for templates and styles to load.
const SETTLE_FRAMES: usize = 50;

struct Options {
    file: PathBuf,
    style: Option<PathBuf>,
    headless: bool,
    out: Option<PathBuf>,
}

fn options(args: &[String]) -> Result<Options, String> {
    let usage = "usage: strata-preview <widgets.kdl | template.kdl> [--style style.kdl] \
                 [--headless --out DIR]";
    let mut file = None;
    let (mut style, mut headless, mut out) = (None, false, None);
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--style" => style = Some(PathBuf::from(it.next().ok_or(usage)?)),
            "--out" => out = Some(PathBuf::from(it.next().ok_or(usage)?)),
            "--headless" => headless = true,
            other if file.is_none() && !other.starts_with("--") => {
                file = Some(PathBuf::from(other));
            }
            _ => return Err(usage.to_owned()),
        }
    }
    let file = file.ok_or(usage)?;
    if headless != out.is_some() {
        return Err(format!("--headless and --out go together\n{usage}"));
    }
    Ok(Options {
        file,
        style,
        headless,
        out,
    })
}

/// The modes of the style at `path` (or of Strata Standard) with their window colors.
fn modes(style: Option<&Path>) -> Result<Vec<(String, plan::Colors)>, String> {
    let parsed = match style {
        Some(p) => {
            let bytes = std::fs::read(p).map_err(|e| format!("{}: {e}", p.display()))?;
            strata::resource::style::load(&bytes, strata::resource::style::SYSTEM_ACCENT)
                .map_err(|e| format!("{}: {e}", p.display()))?
        }
        None => strata::resource::style::standard(),
    };
    Ok(parsed
        .modes
        .iter()
        .map(|m| {
            let background = parsed.color("bg/canvas", m).unwrap_or([1.0; 4]);
            let ink = parsed
                .color("text/primary", m)
                .unwrap_or([0.0, 0.0, 0.0, 1.0]);
            (m.clone(), (background, ink))
        })
        .collect())
}

/// The absolute path the core loads: UTF-8, without the `\\?\` prefix the core would
/// take for a network path (rule N7).
fn absolute(p: &Path) -> Result<PathBuf, String> {
    let full = std::path::absolute(p).unwrap_or_else(|_| p.to_path_buf());
    let text = full
        .to_str()
        .ok_or_else(|| format!("{}: the core takes UTF-8 paths only", full.display()))?;
    let plain = text.strip_prefix(r"\\?\").unwrap_or(text);
    if plain.starts_with(r"\\") || plain.starts_with("//") {
        return Err(format!("{plain}: network paths are not loaded (rule N7)"));
    }
    Ok(PathBuf::from(plain))
}

/// A mode name as a file name: letters, digits, `-` and `_`; others become `_`.
fn file_name(mode: &str, taken: &mut Vec<String>) -> String {
    let mut name: String = mode
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    if name.is_empty() {
        "preview".clone_into(&mut name);
    }
    // modes that only differ in case or in replaced characters stay apart
    let base = name.clone();
    let mut n = 2;
    while taken.iter().any(|t| t.eq_ignore_ascii_case(&name)) {
        name = format!("{base}-{n}");
        n += 1;
    }
    taken.push(name.clone());
    name
}

/// Diagnostics and failed resources of an event buffer: whether each is an error, and its
/// message.
fn problems(buffer: &[u8]) -> Vec<(bool, String)> {
    let word = |at: usize| {
        buffer
            .get(at..at + 4)
            .map_or(0, |b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    };
    let data = word(12) as usize;
    let mut out = Vec::new();
    for i in 0..word(8) as usize {
        let at = 32 + 32 * i;
        let (ty, sub) = (word(at) & 0xFFFF, word(at) >> 16);
        let text = || {
            let start = data + word(at + 24) as usize;
            let len = word(at + 28) as usize;
            buffer
                .get(start..start + len)
                .map(|b| String::from_utf8_lossy(b).into_owned())
                .unwrap_or_default()
        };
        if ty == u32::from(event_type::DIAGNOSTIC) && sub >= severity::WARNING {
            out.push((sub == severity::ERROR, text()));
        } else if ty == u32::from(event_type::RESOURCE_FAILED) {
            out.push((true, format!("resource {}: {}", word(at + 4), text())));
        }
    }
    out
}

fn run(o: &Options) -> Result<(), String> {
    let mut notes = Vec::new();
    let mut entries = plan::entries(&o.file, &mut notes)?;
    for n in notes {
        log(&format!("note: {n}"));
    }
    for e in &mut entries {
        e.file = absolute(&e.file)?;
    }
    if entries.is_empty() {
        return Err(format!("{}: no templates", o.file.display()));
    }
    let style = o.style.as_deref().map(absolute).transpose()?;
    let modes = modes(style.as_deref())?;
    let context = Context::new(&Config {
        flags: if o.headless { init_flags::HEADLESS } else { 0 },
        app_id: "dev.strata.preview".to_owned(),
        app_name: "strata-preview".to_owned(),
        ..Config::default()
    })
    .map_err(|e| format!("the core refused the configuration: {e:?}"))?;
    context
        .submit(&plan::batch(&entries, style.as_deref(), &modes, o.headless).finish())
        .map_err(|e| format!("the preview batch was refused: {e:?}"))?;
    let mut events = vec![0u8; 1 << 20];
    let windows = modes.len().max(1);
    let mut errors = 0;
    let mut report = |buffer: &[u8]| {
        for (error, message) in problems(buffer) {
            errors += usize::from(error);
            log(&message);
        }
    };
    if o.headless {
        for _ in 0..SETTLE_FRAMES {
            let out = context
                .frame(0, &mut events)
                .map_err(|e| format!("frame failed: {e:?}"))?;
            report(events.get(..out.written).unwrap_or(&[]));
        }
        let dir = o.out.as_deref().unwrap_or_else(|| Path::new("."));
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        let mut taken = Vec::new();
        for w in 0..windows {
            let mode = modes.get(w).map_or("", |(m, _)| m.as_str());
            let frame = context
                .window_frame(plan::window_of(w))
                .ok_or_else(|| format!("no frame for mode {mode}"))?;
            let name = file_name(mode, &mut taken);
            write_png(&dir.join(format!("{name}.png")), &frame)?;
        }
        let _ = context.shutdown();
        if errors > 0 {
            return Err(format!("{errors} errors while building the preview"));
        }
        return Ok(());
    }
    // a window open per mode; the preview ends when the last one closes
    let ours: Vec<u32> = (0..windows).map(plan::window_of).collect();
    let mut open = windows;
    while open > 0 {
        let out = context
            .frame(-1, &mut events)
            .map_err(|e| format!("frame failed: {e:?}"))?;
        let buffer = events.get(..out.written).unwrap_or(&[]);
        report(buffer);
        open = open.saturating_sub(closed(buffer, &ours));
    }
    let _ = context.shutdown();
    Ok(())
}

/// How many of `windows` an event buffer reports closed.
fn closed(buffer: &[u8], windows: &[u32]) -> usize {
    let word = |at: usize| {
        buffer
            .get(at..at + 4)
            .map_or(0, |b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    };
    let count = word(8) as usize;
    (0..count)
        .filter(|i| {
            word(32 + 32 * i) & 0xFFFF == u32::from(event_type::WINDOW_CLOSED)
                && windows.contains(&word(36 + 32 * i))
        })
        .count()
}

fn write_png(path: &Path, frame: &strata::render::Frame) -> Result<(), String> {
    let fail = |e: &dyn std::fmt::Display| format!("{}: {e}", path.display());
    let file = std::fs::File::create(path).map_err(|e| fail(&e))?;
    let mut encoder = png::Encoder::new(
        std::io::BufWriter::new(file),
        u32::from(frame.width),
        u32::from(frame.height),
    );
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    encoder
        .write_header()
        .and_then(|mut w| w.write_image_data(&frame.rgba()))
        .map_err(|e| fail(&e))
}

#[expect(
    clippy::print_stderr,
    reason = "errors for the person running the tool"
)]
fn log(message: &str) {
    eprintln!("strata-preview: {message}");
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match options(&args).and_then(|o| run(&o)) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            log(&e);
            ExitCode::FAILURE
        }
    }
}
