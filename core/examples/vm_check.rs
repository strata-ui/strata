//! A check app for a Windows test VM (evidence for the spec 27.3 items, never a replacement for
//! the check on real hardware): a draggable box and a drop target (spec 13.5), a tray icon with
//! a menu, the badge and notifications (spec 17.5), and window geometry (spec 09.3
//! `window_geometry`).
//!
//! Every event goes to stdout and to `vm_check.log` in the working directory.
//! `vm_check` runs until the tray menu's "Quit" is chosen, the window is closed or 300 s pass.
//! `vm_check --geometry` maximizes, asks for the geometry, restores, asks again and closes.
//! `vm_check --notify` shows notification 1, replaces it with 2, withdraws 2 and shows 3,
//! which stays for a click; the tray menu's "Notify" shows one more.
#![expect(clippy::print_stdout, reason = "an example reports what it sees")]

use std::fmt::Write as _;
use std::io::Write as _;
use std::time::{Duration, Instant};

use strata::schema::enums::{
    clipboard_format, drop_effect, flex_direction, node_type, query_kind, unit, window_action,
};
use strata::schema::{APP_NODE_ID, COMMAND_MAGIC, FORMAT_VERSION, event_type, opcode, prop};
use strata::{Config, Context};

/// The smallest possible command buffer writer; real apps use a generated binding (spec 23).
#[derive(Default)]
struct Writer {
    records: Vec<u8>,
    data: Vec<u8>,
    count: u32,
}

impl Writer {
    fn rec(&mut self, op: u16, prop: u16, node: u32, a: u32, b: u32, v: [u32; 4]) -> &mut Self {
        self.records.extend(op.to_le_bytes());
        self.records.extend(prop.to_le_bytes());
        for w in [node, a, b, v[0], v[1], v[2], v[3]] {
            self.records.extend(w.to_le_bytes());
        }
        self.count += 1;
        self
    }

    fn set(&mut self, node: u32, prop: u16, v: [u32; 4]) -> &mut Self {
        self.rec(opcode::SET, prop, node, 0, 0, v)
    }

    fn px(&mut self, node: u32, prop: u16, value: f32) -> &mut Self {
        self.set(node, prop, [value.to_bits(), unit::PX, 0, 0])
    }

    fn color(&mut self, node: u32, prop: u16, rgba: [f32; 4]) -> &mut Self {
        self.set(node, prop, rgba.map(f32::to_bits))
    }

    fn create(&mut self, node: u32, ty: u32) -> &mut Self {
        self.rec(opcode::CREATE, 0, node, ty, 0, [0; 4])
    }

    fn append(&mut self, parent: u32, child: u32) -> &mut Self {
        self.rec(opcode::APPEND, 0, parent, child, 0, [0; 4])
    }

    /// Bytes in the data area; returns offset and length.
    fn bytes(&mut self, bytes: &[u8]) -> [u32; 2] {
        let offset = u32::try_from(self.data.len()).unwrap_or(0);
        self.data.extend(bytes);
        self.data.resize(self.data.len().next_multiple_of(4), 0);
        [offset, u32::try_from(bytes.len()).unwrap_or(0)]
    }

    fn data(&mut self, node: u32, prop: u16, bytes: &[u8]) -> &mut Self {
        let [o, l] = self.bytes(bytes);
        self.rec(opcode::SET_DATA, prop, node, 0, 0, [o, l, 0, 0])
    }

    fn text(&mut self, node: u32, prop: u16, text: &str) -> &mut Self {
        self.data(node, prop, text.as_bytes())
    }

    /// `NOTIFY` (spec 04.4 `NotificationSpec`) with a title, a body and two actions.
    fn notify(&mut self, id: u32, title: &str) -> &mut Self {
        let head = self.bytes(title.as_bytes());
        let body = self.bytes(b"Sent by the Strata VM check.");
        let mut list = Vec::new();
        for label in ["Open", "Later"] {
            list.extend(u32::try_from(label.len()).unwrap_or(0).to_le_bytes());
            list.extend(label.as_bytes());
            list.resize(list.len().next_multiple_of(4), 0);
        }
        let mut actions = 2u32.to_le_bytes().to_vec();
        actions.extend(list);
        let acts = self.bytes(&actions);
        let spec = words(&[
            head[0], head[1], body[0], body[1], 0, 0, acts[0], acts[1], 0, 0,
        ]);
        let [offset, len] = self.bytes(&spec);
        self.rec(opcode::NOTIFY, 0, id, 0, 0, [offset, len, 0, 0])
    }

    fn action(&mut self, window: u32, action: u32) -> &mut Self {
        self.rec(opcode::WINDOW_ACTION, 0, window, action, 0, [0; 4])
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

fn words(list: &[u32]) -> Vec<u8> {
    list.iter().flat_map(|w| w.to_le_bytes()).collect()
}

/// The scene: a window with a draggable box and a drop target, a tray with a menu, a badge.
fn scene(w: &mut Writer) {
    w.create(1, node_type::WINDOW)
        .text(1, prop::TITLE, "Strata VM check")
        .set(
            1,
            prop::WINDOW_SIZE,
            [640.0f32.to_bits(), 420.0f32.to_bits(), 0, 0],
        )
        .set(1, prop::FLEX_DIRECTION, [flex_direction::COLUMN, 0, 0, 0])
        .color(1, prop::BACKGROUND_COLOR, [0.96, 0.96, 0.97, 1.0])
        .px(1, prop::PADDING_LEFT, 40.0)
        .px(1, prop::PADDING_TOP, 40.0)
        .px(1, prop::GAP_ROW, 40.0);
    // the draggable box: text "hello" (spec 04.4 ClipboardData)
    let [text_o, text_l] = w.bytes(b"hello");
    let list = words(&[1, clipboard_format::TEXT, 0, 0, text_o, text_l]);
    w.create(2, node_type::BOX)
        .px(2, prop::WIDTH, 160.0)
        .px(2, prop::HEIGHT, 70.0)
        .color(2, prop::BACKGROUND_COLOR, [0.85, 0.2, 0.2, 1.0])
        .set(2, prop::DRAGGABLE, [1, 0, 0, 0])
        .data(2, prop::DRAG_DATA, &list)
        .append(1, 2);
    // the drop target takes text and moves it
    let formats = words(&[1, clipboard_format::TEXT, 0, 0]);
    w.create(3, node_type::BOX)
        .px(3, prop::WIDTH, 300.0)
        .px(3, prop::HEIGHT, 140.0)
        .color(3, prop::BACKGROUND_COLOR, [0.25, 0.45, 0.95, 1.0])
        .data(3, prop::DROP_TARGET, &formats)
        .set(3, prop::DROP_EFFECT, [drop_effect::MOVE, 0, 0, 0])
        .append(1, 3);
    // a tray icon (the app's default icon) with a menu
    w.create(10, node_type::TRAY)
        .text(10, prop::TRAY_TOOLTIP, "Strata VM check")
        .create(11, node_type::MENU)
        .create(12, node_type::MENU_ITEM)
        .text(12, prop::ITEM_LABEL, "&Badge +1")
        .append(11, 12)
        .create(13, node_type::MENU_ITEM)
        .text(13, prop::ITEM_LABEL, "&Quit")
        .append(11, 13)
        .create(14, node_type::MENU_ITEM)
        .text(14, prop::ITEM_LABEL, "&Notify")
        .append(11, 14)
        .set(10, prop::TRAY_MENU, [11, 0, 0, 0]);
    // the badge on the taskbar button
    w.set(APP_NODE_ID, prop::APP_BADGE_COUNT, [5, 0, 0, 0]);
    w.action(1, window_action::SHOW)
        .action(1, window_action::CENTER);
}

struct Log {
    file: std::fs::File,
    start: Instant,
}

impl Log {
    fn line(&mut self, text: &str) {
        let line = format!("{:>7} ms  {text}", self.start.elapsed().as_millis());
        println!("{line}");
        let _ = writeln!(self.file, "{line}");
        let _ = self.file.flush();
    }
}

fn word(buf: &[u8], at: usize) -> u32 {
    buf.get(at..at + 4)
        .map_or(0, |b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
}

fn main() -> Result<(), String> {
    let geometry = std::env::args().any(|a| a == "--geometry");
    let notify = std::env::args().any(|a| a == "--notify");
    let mut log = Log {
        file: std::fs::File::create("vm_check.log").map_err(|e| e.to_string())?,
        start: Instant::now(),
    };
    let config = Config {
        app_id: "dev.strata.examples.vm-check".into(),
        app_name: "Strata VM check".into(),
        ..Config::default()
    };
    let ctx = Context::new(&config).map_err(|e| format!("strata_init failed: {e:?}"))?;
    let mut first = Writer::default();
    scene(&mut first);
    ctx.submit(&first.finish(1)).map_err(|e| format!("{e:?}"))?;
    log.line(if geometry {
        "mode: geometry"
    } else if notify {
        "mode: notify"
    } else {
        "mode: interactive"
    });
    // notify mode: (time, notification to show, or to withdraw)
    let notes: [(u64, u32, bool); 4] = [
        (1000, 1, true),
        (4000, 2, true),
        (8000, 2, false),
        (10000, 3, true),
    ];
    let mut next_note = 0;
    let mut extra = 10u32;

    // geometry mode: (time, action or query)
    let script: [(u64, Option<u32>); 5] = [
        (1000, Some(window_action::MAXIMIZE)),
        (2000, None),
        (2500, Some(window_action::RESTORE)),
        (3500, None),
        (4000, Some(window_action::CLOSE)),
    ];
    let mut next = 0;
    let mut batch = 2;
    let mut badge = 5u32;
    let mut buf = vec![0u8; 1024 * 1024];
    let mut done = false;
    while !done && log.start.elapsed() < Duration::from_mins(5) {
        ctx.frame(50, &mut buf)
            .map_err(|e| format!("frame failed: {e:?}"))?;
        let count = word(&buf, 8);
        let data_start = word(&buf, 12) as usize;
        for i in 0..count as usize {
            let at = 32 + 32 * i;
            let ty = u16::from_le_bytes([buf[at], buf[at + 1]]);
            let node = word(&buf, at + 4);
            let (ea, eb) = (word(&buf, at + 8), word(&buf, at + 12));
            let words4: Vec<u32> = (0..4).map(|k| word(&buf, at + 16 + 4 * k)).collect();
            let float = |k: usize| f32::from_bits(words4[k]);
            let name = event_type::name(ty).unwrap_or("unknown");
            let mut line = format!(
                "{name:<24} node={node} a={ea} b={eb} v=({}, {})",
                float(0),
                float(1)
            );
            if ty == event_type::QUERY_RESULT {
                let (offset, len) = (words4[2] as usize, words4[3] as usize);
                let data = buf
                    .get(data_start + offset..data_start + offset + len)
                    .unwrap_or(&[]);
                let hex = data.iter().fold(String::new(), |mut out, byte| {
                    let _ = write!(out, "{byte:02x}");
                    out
                });
                line = format!("{line} data={hex}");
            }
            log.line(&line);
            if ty == event_type::WINDOW_CLOSED {
                done = true;
            }
            if ty == event_type::MENU_ACTIVATED && node == 13 {
                done = true;
            }
            if ty == event_type::MENU_ACTIVATED && node == 14 {
                extra += 1;
                let mut next_batch = Writer::default();
                next_batch.notify(extra, &format!("Notification {extra}"));
                ctx.submit(&next_batch.finish(batch))
                    .map_err(|e| format!("{e:?}"))?;
                batch += 1;
            }
            if ty == event_type::MENU_ACTIVATED && node == 12 {
                badge += 1;
                let mut next_batch = Writer::default();
                next_batch.set(APP_NODE_ID, prop::APP_BADGE_COUNT, [badge, 0, 0, 0]);
                ctx.submit(&next_batch.finish(batch))
                    .map_err(|e| format!("{e:?}"))?;
                batch += 1;
            }
        }
        if notify
            && next_note < notes.len()
            && log.start.elapsed().as_millis() >= u128::from(notes[next_note].0)
        {
            let (_, id, show) = notes[next_note];
            let mut next_batch = Writer::default();
            if show {
                next_batch.notify(id, &format!("Notification {id}"));
            } else {
                next_batch.rec(opcode::NOTIFY_WITHDRAW, 0, id, 0, 0, [0; 4]);
            }
            ctx.submit(&next_batch.finish(batch))
                .map_err(|e| format!("{e:?}"))?;
            log.line(&format!(
                "{} notification {id}",
                if show { "show" } else { "withdraw" }
            ));
            batch += 1;
            next_note += 1;
        }
        if geometry
            && next < script.len()
            && log.start.elapsed().as_millis() >= u128::from(script[next].0)
        {
            let mut next_batch = Writer::default();
            match script[next].1 {
                Some(action) => {
                    next_batch.action(1, action);
                }
                None => {
                    next_batch.rec(
                        opcode::QUERY,
                        0,
                        1,
                        query_kind::WINDOW_GEOMETRY,
                        batch,
                        [0; 4],
                    );
                }
            }
            ctx.submit(&next_batch.finish(batch))
                .map_err(|e| format!("{e:?}"))?;
            batch += 1;
            next += 1;
        }
    }
    log.line("end");
    ctx.shutdown().map_err(|e| format!("{e:?}"))?;
    Ok(())
}
