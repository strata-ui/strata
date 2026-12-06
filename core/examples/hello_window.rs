//! Opens a native window through command buffers, the acceptance check of spec 29.5 step 7.
//!
//! `cargo run -p strata-core --example hello_window` keeps the window open until you close it.
//! `cargo run -p strata-core --example hello_window -- --auto` maximizes, restores and closes
//! it by itself and exits with status 1 if an expected event is missing.
#![expect(clippy::print_stdout, reason = "an example reports what it sees")]

use std::time::{Duration, Instant};

use strata::schema::enums::{align_items, justify_content, node_type, unit, window_action};
use strata::schema::{COMMAND_MAGIC, FORMAT_VERSION, event_type, opcode, prop};
use strata::{Config, Context};

/// The smallest possible command buffer writer; real apps use a generated binding (spec 23).
#[derive(Default)]
struct Writer {
    records: Vec<u8>,
    data: Vec<u8>,
    count: u32,
}

impl Writer {
    fn rec(&mut self, op: u16, prop: u16, node: u32, a: u32, v: [u32; 4]) -> &mut Self {
        self.records.extend(op.to_le_bytes());
        self.records.extend(prop.to_le_bytes());
        for w in [node, a, 0, v[0], v[1], v[2], v[3]] {
            self.records.extend(w.to_le_bytes());
        }
        self.count += 1;
        self
    }

    fn text(&mut self, node: u32, prop: u16, text: &str) -> &mut Self {
        let offset = u32::try_from(self.data.len()).unwrap_or(0);
        self.data.extend(text.as_bytes());
        self.data.resize(self.data.len().next_multiple_of(4), 0);
        let len = u32::try_from(text.len()).unwrap_or(0);
        self.rec(opcode::SET_DATA, prop, node, 0, [offset, len, 0, 0])
    }

    fn action(&mut self, window: u32, action: u32) -> &mut Self {
        self.rec(opcode::WINDOW_ACTION, 0, window, action, [0; 4])
    }

    fn finish(&self, batch_id: u32) -> Vec<u8> {
        let mut out = Vec::from(COMMAND_MAGIC);
        out.extend(FORMAT_VERSION.to_le_bytes());
        out.extend(0u16.to_le_bytes());
        let data_len = u32::try_from(self.data.len()).unwrap_or(0);
        for w in [self.count, 32 + 32 * self.count, data_len, batch_id, 0, 0] {
            out.extend(w.to_le_bytes());
        }
        out.extend(&self.records);
        out.extend(&self.data);
        out
    }
}

fn name(ty: u16) -> &'static str {
    event_type::name(ty).unwrap_or("unknown")
}

fn main() -> Result<(), String> {
    let auto = std::env::args().any(|a| a == "--auto");
    let config = Config {
        app_id: "dev.strata.examples.hello-window".into(),
        app_name: "Hello Window".into(),
        ..Config::default()
    };
    let ctx = Context::new(&config).map_err(|e| format!("strata_init failed: {e:?}"))?;
    let mut w = Writer::default();
    w.rec(opcode::CREATE, 0, 1, node_type::WINDOW, [0; 4]);
    w.text(1, prop::TITLE, "Hello, Strata");
    w.rec(
        opcode::SET,
        prop::WINDOW_SIZE,
        1,
        0,
        [480.0f32.to_bits(), 320.0f32.to_bits(), 0, 0],
    );
    // a rounded card in the middle, drawn by the CPU renderer (spec 29.5 step 9)
    let words = |v: [f32; 4]| v.map(f32::to_bits);
    w.rec(
        opcode::SET,
        prop::BACKGROUND_COLOR,
        1,
        0,
        words([0.95, 0.95, 0.97, 1.0]),
    )
    .rec(
        opcode::SET,
        prop::JUSTIFY_CONTENT,
        1,
        0,
        [justify_content::CENTER, 0, 0, 0],
    )
    .rec(
        opcode::SET,
        prop::ALIGN_ITEMS,
        1,
        0,
        [align_items::CENTER, 0, 0, 0],
    )
    .rec(opcode::CREATE, 0, 2, node_type::BOX, [0; 4])
    .rec(opcode::APPEND, 0, 1, 2, [0; 4])
    .rec(
        opcode::SET,
        prop::WIDTH,
        2,
        0,
        [200.0f32.to_bits(), unit::PX, 0, 0],
    )
    .rec(
        opcode::SET,
        prop::HEIGHT,
        2,
        0,
        [120.0f32.to_bits(), unit::PX, 0, 0],
    )
    .rec(opcode::SET, prop::CORNER_RADIUS, 2, 0, words([16.0; 4]))
    .rec(
        opcode::SET,
        prop::BACKGROUND_COLOR,
        2,
        0,
        words([0.25, 0.45, 0.95, 1.0]),
    )
    .rec(opcode::SET, prop::BORDER_WIDTH, 2, 0, words([3.0; 4]))
    .rec(
        opcode::SET,
        prop::BORDER_COLOR,
        2,
        0,
        words([0.1, 0.2, 0.6, 1.0]),
    );
    // a label in the card, in the bundled emergency font or a system font (spec 12.1)
    w.rec(
        opcode::SET,
        prop::JUSTIFY_CONTENT,
        2,
        0,
        [justify_content::CENTER, 0, 0, 0],
    )
    .rec(
        opcode::SET,
        prop::ALIGN_ITEMS,
        2,
        0,
        [align_items::CENTER, 0, 0, 0],
    )
    .rec(opcode::CREATE, 0, 3, node_type::TEXT, [0; 4])
    .rec(opcode::APPEND, 0, 2, 3, [0; 4])
    .rec(
        opcode::SET,
        prop::FONT_SIZE,
        3,
        0,
        [22.0f32.to_bits(), 0, 0, 0],
    )
    .rec(opcode::SET, prop::COLOR, 3, 0, words([1.0; 4]))
    .text(3, prop::TEXT, "Hello, Strata");
    w.action(1, window_action::SHOW)
        .action(1, window_action::CENTER);
    ctx.submit(&w.finish(1))
        .map_err(|e| format!("submit failed: {e:?}"))?;

    let script = [
        (Duration::from_millis(700), window_action::MAXIMIZE),
        (Duration::from_millis(1400), window_action::RESTORE),
        (Duration::from_millis(2100), window_action::CLOSE),
    ];
    let start = Instant::now();
    let mut next = 0;
    let mut seen = Vec::new();
    let mut buf = vec![0u8; 256 * 1024];
    loop {
        let out = ctx
            .frame(50, &mut buf)
            .map_err(|e| format!("frame failed: {e:?}"))?;
        let count = u32::from_le_bytes([buf[8], buf[9], buf[10], buf[11]]);
        for i in 0..usize::try_from(count).unwrap_or(0) {
            let at = 32 + 32 * i;
            let ty = u16::from_le_bytes([buf[at], buf[at + 1]]);
            let a = u32::from_le_bytes([buf[at + 8], buf[at + 9], buf[at + 10], buf[at + 11]]);
            let v = |k: usize| {
                f32::from_le_bytes([
                    buf[at + 16 + 4 * k],
                    buf[at + 17 + 4 * k],
                    buf[at + 18 + 4 * k],
                    buf[at + 19 + 4 * k],
                ])
            };
            println!(
                "{:>6} ms  {:<26} a={a} v=({}, {}, {})",
                start.elapsed().as_millis(),
                name(ty),
                v(0),
                v(1),
                v(2)
            );
            seen.push(ty);
        }
        let _ = out;
        if seen.contains(&event_type::WINDOW_CLOSED) {
            break;
        }
        if auto && next < script.len() && start.elapsed() >= script[next].0 {
            let mut w = Writer::default();
            w.action(1, script[next].1);
            ctx.submit(&w.finish(2 + u32::try_from(next).unwrap_or(0)))
                .map_err(|e| format!("{e:?}"))?;
            next += 1;
        }
    }
    ctx.shutdown().map_err(|e| format!("{e:?}"))?;
    let needed = [event_type::WINDOW_RESIZED, event_type::WINDOW_CLOSED];
    if auto && !needed.iter().all(|t| seen.contains(t)) {
        return Err("expected WINDOW_RESIZED and WINDOW_CLOSED".into());
    }
    Ok(())
}
