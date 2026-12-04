//! `strata-preview` (spec 27.4): shows all templates of a file with sample values in all
//! modes of a style.
//!
//! ```text
//! strata-preview widgets.kdl [--style style.kdl] [--headless --out DIR]
//! ```
//!
//! One window per mode of the style (Strata Standard without `--style`) lists the templates,
//! each labelled with its name; string parameters show their own name. With `--headless`
//! each window is written to `DIR/<mode>.png` instead.

mod plan;

use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Duration;

use strata::context::{Config, Context, init_flags};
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
    if headless && out.is_none() {
        return Err(usage.to_owned());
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

fn absolute(p: &Path) -> PathBuf {
    std::path::absolute(p).unwrap_or_else(|_| p.to_path_buf())
}

fn run(o: &Options) -> Result<(), String> {
    let mut entries = plan::entries(&o.file)?;
    for e in &mut entries {
        e.file = absolute(&e.file);
    }
    if entries.is_empty() {
        return Err(format!("{}: no templates", o.file.display()));
    }
    let style = o.style.as_deref().map(absolute);
    let modes = modes(style.as_deref())?;
    let context = Context::new(&Config {
        flags: if o.headless { init_flags::HEADLESS } else { 0 },
        app_id: "dev.strata.preview".to_owned(),
        app_name: "strata-preview".to_owned(),
        ..Config::default()
    })
    .map_err(|e| format!("the core refused the configuration: {e:?}"))?;
    context
        .submit(&plan::batch(&entries, style.as_deref(), &modes).finish())
        .map_err(|e| format!("the preview batch was refused: {e:?}"))?;
    let mut events = vec![0u8; 1 << 20];
    let windows = modes.len().max(1);
    if o.headless {
        for _ in 0..SETTLE_FRAMES {
            context
                .frame(0, &mut events)
                .map_err(|e| format!("frame failed: {e:?}"))?;
        }
        let dir = o.out.as_deref().unwrap_or_else(|| Path::new("."));
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        for w in 0..windows {
            let name = modes.get(w).map_or("preview", |(m, _)| m.as_str());
            let frame = context
                .window_frame(plan::window_of(w))
                .ok_or_else(|| format!("no frame for mode {name}"))?;
            write_png(&dir.join(format!("{name}.png")), &frame)?;
        }
        let _ = context.shutdown();
        return Ok(());
    }
    // a window open per mode; the preview ends when the last one closes
    let mut open = windows;
    while open > 0 {
        let out = context
            .frame(16, &mut events)
            .map_err(|e| format!("frame failed: {e:?}"))?;
        open -= closed(events.get(..out.written).unwrap_or(&[]));
        std::thread::sleep(Duration::from_millis(1));
    }
    let _ = context.shutdown();
    Ok(())
}

/// How many `WINDOW_CLOSED` events an event buffer holds.
fn closed(buffer: &[u8]) -> usize {
    let word = |at: usize| {
        buffer
            .get(at..at + 4)
            .map_or(0, |b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    };
    let count = word(8) as usize;
    (0..count)
        .filter(|i| word(32 + 32 * i) & 0xFFFF == u32::from(event_type::WINDOW_CLOSED))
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
