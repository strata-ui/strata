//! Benchmarks of spec 27.2 that run in Rust: `submit_10k_set`, `bulk_10k`, `cold_start`,
//! `text_shaping` and `binding_write_rate` (layer 1 of the Rust binding).
//!
//!     cargo bench -p strata-ui --bench strata_bench [-- [--runs N] [name ...]]
//!
//! A small timing harness without dependencies (criterion is still a proposal,
//! docs/rules/performance.md): every benchmark runs `--runs` times (default 20) after one
//! warm-up run and prints the median and the fastest run next to its target from spec 10.7 or
//! 23.3, then the warm-up run itself. It reports only; the 5 % regression gate of spec 27.2
//! needs the reference machine and a stored baseline, both still open. Contexts are headless,
//! so the numbers include the bit-exact scalar CPU path (spec 14.8) where something is drawn.
//!
//! The target is in `strata-ui` only because that crate already depends on both the core and
//! layer 1 of the Rust binding; the benchmark itself belongs to `bench/` (architecture.md).
#![expect(
    clippy::print_stdout,
    reason = "a benchmark binary reports its results on standard output"
)]

use std::error::Error;
use std::hint::black_box;
use std::time::{Duration, Instant};

use strata::context::init_flags;
use strata::{Config, Context};
use strata_binding::ids::{event_type, node_type, prop, unit, window_action};
use strata_binding::{Batch, read_events, string_list};

type Result<T> = std::result::Result<T, Box<dyn Error>>;

/// Nodes of `submit_10k_set`, `bulk_10k` and `text_shaping`.
const NODES: u32 = 10_000;
/// First node ID of those nodes; 1 is the window.
const FIRST: u32 = 10;
const WINDOW: u32 = 1;
/// Calls per run of `binding_write_rate`.
const WRITES: u32 = 1_000_000;
/// Event buffer size recommended by spec 02.2.
const EVENT_BUFFER: usize = 256 << 10;

/// One benchmark: its spec 27.2 name and how one run is measured.
struct Bench {
    name: &'static str,
    target: &'static str,
    run: fn(u32) -> Result<Vec<Sample>>,
}

/// A measured quantity of one run: a label and its duration.
struct Sample {
    label: &'static str,
    time: Duration,
    /// Operations in `time`, for a per-operation figure; 0 for none.
    ops: u32,
}

const BENCHES: &[Bench] = &[
    Bench {
        name: "submit_10k_set",
        target: "submit + apply below 0.5 ms, below 20 ns per command (spec 10.7)",
        run: submit_10k_set,
    },
    Bench {
        name: "bulk_10k",
        target: "submit + apply below 0.2 ms (spec 10.7)",
        run: bulk_10k,
    },
    Bench {
        name: "cold_start",
        target: "below 150 ms to the first frame (spec 10.7)",
        run: cold_start,
    },
    Bench {
        name: "text_shaping",
        target: "no target in spec 10.7 yet; reported for regressions",
        run: text_shaping,
    },
    Bench {
        name: "binding_write_rate",
        target: "Rust layer 1: 2 million SET/s single, 20 million/s SET_BULK (spec 23.3)",
        run: binding_write_rate,
    },
];

fn main() -> Result<()> {
    let mut runs = 20_u32;
    let mut names = Vec::new();
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--runs" => runs = args.next().ok_or("--runs needs a number")?.parse()?,
            // cargo bench passes --bench to every bench binary
            "--bench" => {}
            name => names.push(name.to_owned()),
        }
    }
    if let Some(unknown) = names
        .iter()
        .find(|n| !BENCHES.iter().any(|b| b.name == n.as_str()))
    {
        return Err(format!("unknown benchmark `{unknown}`").into());
    }
    for bench in BENCHES {
        if !names.is_empty() && !names.iter().any(|n| n == bench.name) {
            continue;
        }
        report(bench, runs.max(1))?;
    }
    Ok(())
}

/// Runs `bench` once to warm up, then `runs` times, and prints median and minimum per label
/// and the warm-up run on its own (the only cold one for `cold_start`).
fn report(bench: &Bench, runs: u32) -> Result<()> {
    let warm_up = (bench.run)(0)?;
    let mut all: Vec<Vec<Sample>> = Vec::new();
    for run in 1..=runs {
        all.push((bench.run)(run)?);
    }
    println!("{} ({runs} runs; target: {})", bench.name, bench.target);
    let Some(first) = all.first() else {
        return Ok(());
    };
    for (i, sample) in first.iter().enumerate() {
        let mut times: Vec<Duration> = all
            .iter()
            .filter_map(|r| r.get(i).map(|s| s.time))
            .collect();
        times.sort_unstable();
        let median = times[times.len() / 2];
        let min = times[0];
        let per_op = if sample.ops > 0 {
            let ns = median.as_secs_f64() * 1e9 / f64::from(sample.ops);
            let rate = f64::from(sample.ops) / median.as_secs_f64() / 1e6;
            format!("   {ns:>8.2} ns/op   {rate:>8.2} M ops/s")
        } else {
            String::new()
        };
        println!(
            "  {:<28} median {:>10.3} ms   min {:>10.3} ms{per_op}",
            sample.label,
            ms(median),
            ms(min)
        );
    }
    for sample in warm_up {
        println!(
            "  {:<28} first run {:>7.3} ms",
            sample.label,
            ms(sample.time)
        );
    }
    Ok(())
}

/// The core's errors as boxed errors, with their C return code (spec 24.1).
fn core(e: strata::Error) -> Box<dyn Error> {
    format!("{e:?} (code {})", e.code()).into()
}

fn ms(d: Duration) -> f64 {
    d.as_secs_f64() * 1e3
}

/// A headless context (spec 02.1 `STRATA_INIT_HEADLESS`).
fn headless(name: &str) -> Result<Context> {
    let config = Config {
        flags: init_flags::HEADLESS,
        app_id: format!("dev.strata.bench.{name}"),
        app_name: name.to_owned(),
        ..Config::default()
    };
    Context::new(&config).map_err(core)
}

/// Runs one frame and fails when a batch reported errors.
fn frame(ctx: &Context, events: &mut [u8]) -> Result<()> {
    let out = ctx.frame(0, events).map_err(core)?;
    let (_, list) = read_events(&events[..out.written]).map_err(|e| e.0)?;
    if let Some(bad) = list
        .iter()
        .find(|e| e.ty == event_type::BATCH_APPLIED && e.b != 0)
    {
        return Err(format!("batch {} applied with {} errors", bad.a, bad.b).into());
    }
    Ok(())
}

fn node_ids() -> Vec<u32> {
    (FIRST..FIRST + NODES).collect()
}

/// A context with 10,000 detached boxes: `SET` and `SET_BULK` on them only touch the
/// property store, so the frame measures applying the batch, not layout or rendering.
fn boxes(name: &str, events: &mut [u8]) -> Result<Context> {
    let ctx = headless(name)?;
    let mut batch = Batch::new(1, 0);
    for node in node_ids() {
        batch.create(node, node_type::BOX);
    }
    ctx.submit(&batch.finish()).map_err(core)?;
    frame(&ctx, events)?;
    Ok(ctx)
}

/// An opacity per node that differs from run to run, so every `SET` changes a value.
#[expect(
    clippy::cast_precision_loss,
    reason = "node and run numbers stay far below 2^24"
)]
fn opacity(node: u32, run: u32) -> f32 {
    ((node + run) % 100) as f32 / 100.0
}

/// Times `submit` and the frame that applies `bytes`, with `ops` commands in it, and then a
/// frame without changes as the baseline the batch adds to (spec 10.3: it does no work).
fn apply(ctx: &Context, bytes: &[u8], ops: u32, events: &mut [u8]) -> Result<Vec<Sample>> {
    let start = Instant::now();
    ctx.submit(bytes).map_err(core)?;
    let submitted = start.elapsed();
    frame(ctx, events)?;
    let total = start.elapsed();
    let start = Instant::now();
    frame(ctx, events)?;
    let idle = start.elapsed();
    Ok(vec![
        Sample {
            label: "frame without changes",
            time: idle,
            ops: 0,
        },
        Sample {
            label: "submit",
            time: submitted,
            ops: 0,
        },
        Sample {
            label: "submit + apply (frame)",
            time: total,
            ops,
        },
    ])
}

/// `submit_10k_set`: one batch with 10,000 `SET`.
fn submit_10k_set(run: u32) -> Result<Vec<Sample>> {
    let mut events = vec![0; EVENT_BUFFER];
    let ctx = boxes("submit_10k_set", &mut events)?;
    let mut batch = Batch::new(2, 0);
    for node in node_ids() {
        batch.set_opacity(node, opacity(node, run), 0);
    }
    let samples = apply(&ctx, &batch.finish(), NODES, &mut events);
    ctx.shutdown().map_err(core)?;
    samples
}

/// `bulk_10k`: one `SET_BULK` with 10,000 entries.
fn bulk_10k(run: u32) -> Result<Vec<Sample>> {
    let mut events = vec![0; EVENT_BUFFER];
    let ctx = boxes("bulk_10k", &mut events)?;
    let nodes = node_ids();
    let values: Vec<f32> = nodes.iter().map(|n| opacity(*n, run)).collect();
    let mut batch = Batch::new(2, 0);
    batch
        .set_bulk_f32(prop::OPACITY, &nodes, &values, 0)
        .map_err(|e| format!("{e:?}"))?;
    let samples = apply(&ctx, &batch.finish(), NODES, &mut events);
    ctx.shutdown().map_err(core)?;
    samples
}

/// `cold_start`: from creating the context to the first frame drawn for a window with a
/// text (spec 10.7). The warm-up run is the only one that starts really cold within the
/// process; the others still create the context, the window and the renderer anew.
fn cold_start(_run: u32) -> Result<Vec<Sample>> {
    let start = Instant::now();
    let ctx = headless("cold_start")?;
    let mut events = vec![0; EVENT_BUFFER];
    let mut batch = Batch::new(1, 0);
    batch
        .create(WINDOW, node_type::WINDOW)
        .set_window_size(WINDOW, [800.0, 600.0], 0)
        .create(2, node_type::TEXT)
        .set_text(2, "Hello, Strata", 0)
        .append(WINDOW, 2, 0)
        .window_action(WINDOW, window_action::SHOW);
    ctx.submit(&batch.finish()).map_err(core)?;
    let mut frames = 0;
    while ctx.window_frame(WINDOW).is_none() {
        if frames == 10 {
            return Err("no frame drawn after 10 frames".into());
        }
        frame(&ctx, &mut events)?;
        frames += 1;
    }
    let time = start.elapsed();
    ctx.shutdown().map_err(core)?;
    Ok(vec![Sample {
        label: "start to first frame",
        time,
        ops: 0,
    }])
}

/// Paragraph texts in several scripts (Latin, Cyrillic, Greek).
const TEXTS: [&str; 4] = [
    "The quick brown fox jumps over the lazy dog,",
    "Съешь же ещё этих мягких французских булок,",
    "Ξεσκεπάζω την ψυχοφθόρα βδελυγμία,",
    "Zwölf Boxkämpfer jagen Viktor quer über den großen Sylter Deich,",
];
/// Font families in turn (spec 12: generic names map to what the platform has). Headless, all
/// of them resolve to the bundled emergency font, so for now this measures single-font shaping.
const FAMILIES: [&str; 4] = ["sans-serif", "serif", "monospace", "system-ui"];

/// `text_shaping`: 10,000 paragraphs get new text, then one frame shapes, lays out and draws
/// them (the window shows only a part, so shaping dominates). Spec 27.2 asks for mixed fonts;
/// the headless context has only the bundled font, so this is single-font shaping until a
/// second bundled font can be loaded as a font resource.
fn text_shaping(run: u32) -> Result<Vec<Sample>> {
    let mut events = vec![0; EVENT_BUFFER];
    let ctx = headless("text_shaping")?;
    let mut batch = Batch::new(1, 0);
    batch
        .create(WINDOW, node_type::WINDOW)
        .set_window_size(WINDOW, [400.0, 300.0], 0);
    for (i, node) in node_ids().into_iter().enumerate() {
        batch
            .create(node, node_type::TEXT)
            .set_font_family(node, &string_list([FAMILIES[i % FAMILIES.len()]]), 0)
            .set_width(node, (380.0, unit::PX), 0)
            .append(WINDOW, node, 0);
    }
    batch.window_action(WINDOW, window_action::SHOW);
    ctx.submit(&batch.finish()).map_err(core)?;
    frame(&ctx, &mut events)?;
    let mut batch = Batch::new(2, 0);
    for (i, node) in node_ids().into_iter().enumerate() {
        let text = format!("{} {} {}", TEXTS[i % TEXTS.len()], run, node);
        batch.set_text(node, &text, 0);
    }
    let samples = apply(&ctx, &batch.finish(), NODES, &mut events);
    ctx.shutdown().map_err(core)?;
    samples
}

/// `binding_write_rate` for Rust: layer 1 writes `SET` as single calls and through
/// `SET_BULK` into a reused batch (spec 23.3); the core is not involved.
fn binding_write_rate(run: u32) -> Result<Vec<Sample>> {
    let nodes: Vec<u32> = (FIRST..FIRST + WRITES).collect();
    let values: Vec<f32> = nodes.iter().map(|n| opacity(*n, run)).collect();
    let mut batch = Batch::new(1, 0);
    // grow the record and data buffers once, as a reused batch would have
    for (node, value) in nodes.iter().zip(&values) {
        batch.set_opacity(*node, *value, 0);
    }
    batch
        .set_bulk_f32(prop::OPACITY, &nodes, &values, 0)
        .map_err(|e| format!("{e:?}"))?;
    batch.clear();
    let start = Instant::now();
    for (node, value) in nodes.iter().zip(&values) {
        batch.set_opacity(*node, *value, 0);
    }
    let single = start.elapsed();
    black_box(&batch);
    batch.clear();
    let start = Instant::now();
    batch
        .set_bulk_f32(prop::OPACITY, &nodes, &values, 0)
        .map_err(|e| format!("{e:?}"))?;
    let bulk = start.elapsed();
    black_box(&batch);
    Ok(vec![
        Sample {
            label: "single SET calls",
            time: single,
            ops: WRITES,
        },
        Sample {
            label: "SET_BULK entries",
            time: bulk,
            ops: WRITES,
        },
    ])
}
