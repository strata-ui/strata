#![expect(
    clippy::unwrap_used,
    clippy::panic,
    clippy::cast_possible_truncation,
    reason = "test runner: malformed test data must fail loudly; JSON numbers are narrowed on purpose"
)]

//! Conformance runner of the Rust core (spec 27.1): `conformance/writer` checks the neutral
//! operation encoding used here against the expected bytes, `conformance/kernel` runs command
//! buffers through a headless context and compares the events, `conformance/record` checks the
//! recording that `STRATA_RECORD` writes of such a session (spec 27.4, 27.5) and
//! `conformance/trace` the timeline that `STRATA_TRACE` writes of one (spec 27.4) and
//! `conformance/agent` the agent endpoint's answers over its real transport (spec 18.7).

use std::path::{Path, PathBuf};

use serde_json::Value as Json;
use strata::context::init_flags;
use strata::schema::{
    COMMAND_MAGIC, DiagnosticCode, ENUMS, FORMAT_VERSION, NodeType, PropertyInfo, ValueType, enums,
    event_type, opcode, query_kind,
};
use strata::{Config, Context};

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../conformance")
}

fn cases(part: &str) -> Vec<(PathBuf, Json)> {
    let mut out: Vec<(PathBuf, Json)> = std::fs::read_dir(root().join(part))
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|x| x == "json"))
        .map(|p| {
            let json = serde_json::from_str(&std::fs::read_to_string(&p).unwrap()).unwrap();
            (p, json)
        })
        .collect();
    out.sort_by(|a, b| a.0.cmp(&b.0));
    out
}

// --- Neutral operations to bytes -------------------------------------------------------------

#[derive(Default)]
struct Writer {
    records: Vec<[u32; 8]>,
    data: Vec<u8>,
}

fn u(j: &Json, key: &str) -> u32 {
    j.get(key)
        .and_then(Json::as_u64)
        .map_or(0, |v| u32::try_from(v).unwrap())
}

/// A JSON number as a u32 word.
fn word_of(v: &Json) -> u32 {
    u32::try_from(v.as_u64().unwrap()).unwrap()
}

fn f(v: &Json) -> u32 {
    let x = match v {
        Json::String(s) if s == "NaN" => f32::NAN,
        Json::String(s) if s == "inf" => f32::INFINITY,
        Json::String(s) if s == "-inf" => f32::NEG_INFINITY,
        _ => v.as_f64().unwrap() as f32,
    };
    x.to_bits()
}

fn enum_value(enum_name: &str, value: &Json) -> u32 {
    if let Some(n) = value.as_u64() {
        return u32::try_from(n).unwrap();
    }
    let name = value.as_str().unwrap();
    let info = ENUMS.iter().find(|e| e.name == enum_name).unwrap();
    // flags as "a|b"
    name.split('|')
        .map(|part| {
            lookup_enum(info.name, part).unwrap_or_else(|| panic!("{enum_name} has no {part}"))
        })
        .fold(0, |acc, v| if info.flags { acc | v } else { v })
}

fn lookup_enum(enum_name: &str, value: &str) -> Option<u32> {
    match enum_name {
        "StateMask" => enums::state_mask::from_name(value),
        "WindowAction" => enums::window_action::from_name(value),
        "WindowState" => enums::window_state::from_name(value),
        "Display" => enums::display::from_name(value),
        "Overflow" => enums::overflow::from_name(value),
        "ResourceKind" => enums::resource_kind::from_name(value),
        "PixelFormat" => enums::pixel_format::from_name(value),
        "HostPointerKind" => enums::host_pointer_kind::from_name(value),
        "PointerType" => enums::pointer_type::from_name(value),
        "MouseButton" => enums::mouse_button::from_name(value),
        "Modifiers" => enums::modifiers::from_name(value),
        "ObjectFit" => enums::object_fit::from_name(value),
        "ImageRendering" => enums::image_rendering::from_name(value),
        "Position" => enums::position::from_name(value),
        "JustifyContent" => enums::justify_content::from_name(value),
        "AlignItems" => enums::align_items::from_name(value),
        "FlexDirection" => enums::flex_direction::from_name(value),
        "Unit" => enums::unit::from_name(value),
        "EventMask" => enums::event_mask::from_name(value),
        "PointerEvents" => enums::pointer_events::from_name(value),
        "Easing" => enums::easing::from_name(value),
        "AnimationFlags" => enums::animation_flags::from_name(value),
        "Focusable" => enums::focusable::from_name(value),
        "ScrollBehavior" => enums::scroll_behavior::from_name(value),
        "ScrollAlign" => enums::scroll_align::from_name(value),
        "Severity" => enums::severity::from_name(value),
        "FocusScope" => enums::focus_scope::from_name(value),
        "LayoutDirection" => enums::layout_direction::from_name(value),
        "InputKind" => enums::input_kind::from_name(value),
        "Titlebar" => enums::titlebar::from_name(value),
        "ScrollAxis" => enums::scroll_axis::from_name(value),
        "HostFocus" => enums::host_focus::from_name(value),
        "CompositionPhase" => enums::composition_phase::from_name(value),
        "ScrollSnap" => enums::scroll_snap::from_name(value),
        "Overscroll" => enums::overscroll::from_name(value),
        "WindowRole" => enums::window_role::from_name(value),
        "CaptionButtons" => enums::caption_buttons::from_name(value),
        // every other enum by its schema names (generated, spec 07.6)
        other => strata::schema::EnumInfo::by_name(other)
            .unwrap_or_else(|| panic!("runner: unknown enum {other}"))
            .value(value),
    }
}

/// A logical key (spec 04.5): one character, or the name of a named key.
fn logical_key(k: &Json) -> u32 {
    const NAMED: [&str; 16] = [
        "Enter",
        "Tab",
        "Backspace",
        "Escape",
        "Delete",
        "Insert",
        "Home",
        "End",
        "PageUp",
        "PageDown",
        "Space",
        "Clear",
        "ArrowLeft",
        "ArrowRight",
        "ArrowUp",
        "ArrowDown",
    ];
    if let Some(n) = k.as_u64() {
        return u32::try_from(n).unwrap();
    }
    let name = k.as_str().unwrap();
    if let Some(i) = NAMED.iter().position(|n| *n == name) {
        return 0x0011_0000 + u32::try_from(i).unwrap();
    }
    let mut chars = name.chars();
    let c = chars.next().unwrap();
    assert!(chars.next().is_none(), "runner: unknown key {name}");
    u32::from(c)
}

/// easing, flags and params of a `TransitionSpec` or `AnimationSpec` (spec 04.4).
fn curve_words(op: &Json) -> Vec<u8> {
    let easing = op.get("easing").map_or(0, |e| enum_value("Easing", e));
    let flags = op
        .get("flags")
        .map_or(0, |e| enum_value("AnimationFlags", e));
    let mut b = Vec::new();
    b.extend(easing.to_le_bytes());
    b.extend(flags.to_le_bytes());
    let params = op.get("params").and_then(Json::as_array);
    for i in 0..4 {
        let w = params.and_then(|p| p.get(i)).map_or(0, f);
        b.extend(w.to_le_bytes());
    }
    b
}

fn state(op: &Json) -> u32 {
    op.get("state").map_or(0, |s| enum_value("StateMask", s))
}

fn prop(op: &Json) -> &'static PropertyInfo {
    let name = op["prop"].as_str().unwrap();
    PropertyInfo::by_name(name).unwrap_or_else(|| panic!("unknown property {name}"))
}

/// spec 04.1: encodes a JSON value for `SET` according to the property type.
fn fixed(info: &PropertyInfo, v: &Json) -> [u32; 4] {
    let arr = |n: usize| -> [u32; 4] {
        let mut w = [0; 4];
        for (i, x) in v.as_array().unwrap().iter().take(n).enumerate() {
            w[i] = f(x);
        }
        w
    };
    match info.ty {
        ValueType::F32 => [f(v), 0, 0, 0],
        ValueType::Bool => [u32::from(v.as_bool().unwrap()), 0, 0, 0],
        ValueType::I32 => [
            u32::from_ne_bytes(i32::try_from(v.as_i64().unwrap()).unwrap().to_ne_bytes()),
            0,
            0,
            0,
        ],
        ValueType::U32 | ValueType::Node | ValueType::Resource => {
            [u32::try_from(v.as_u64().unwrap()).unwrap(), 0, 0, 0]
        }
        ValueType::Enum(e) | ValueType::Flags(e) => {
            [enum_value(e.info().unwrap().name, v), 0, 0, 0]
        }
        ValueType::Color | ValueType::Vec4 | ValueType::Rect => arr(4),
        ValueType::Vec2 => arr(2),
        ValueType::Length => match v {
            Json::Object(o) => [
                o.get("value").map_or(0, f),
                enum_value("Unit", &o["unit"]),
                0,
                0,
            ],
            _ => [f(v), enums::unit::PX, 0, 0],
        },
        ValueType::Gridline => {
            let g = v.as_array().unwrap();
            let int = |x: &Json| {
                u32::from_ne_bytes(i32::try_from(x.as_i64().unwrap()).unwrap().to_ne_bytes())
            };
            [
                int(&g[0]),
                int(&g[1]),
                u32::try_from(g[2].as_u64().unwrap()).unwrap(),
                0,
            ]
        }
        ValueType::String | ValueType::Data(_) => panic!("{} needs SET_DATA", info.name),
    }
}

impl Writer {
    fn rec(&mut self, op: u16, prop: u16, node: u32, a: u32, b: u32, v: [u32; 4]) {
        self.records.push([
            u32::from(op) | (u32::from(prop) << 16),
            node,
            a,
            b,
            v[0],
            v[1],
            v[2],
            v[3],
        ]);
    }

    /// spec 04.4 `ClipboardData` from `[{"format", "mime" (custom), "text" or "list"}]`; the
    /// bytes it refers to go into the data area.
    fn clipboard_list(&mut self, items: &[Json]) -> Vec<u8> {
        let mut entries = Vec::new();
        for item in items {
            let format = lookup_enum("ClipboardFormat", item["format"].as_str().unwrap()).unwrap();
            let mime = item.get("mime").and_then(Json::as_str).unwrap_or("");
            let data = match item.get("list").and_then(Json::as_array) {
                Some(list) => {
                    let mut out = u32::try_from(list.len()).unwrap().to_le_bytes().to_vec();
                    for text in list {
                        let text = text.as_str().unwrap().as_bytes();
                        out.extend(u32::try_from(text.len()).unwrap().to_le_bytes());
                        out.extend(text);
                        out.resize(out.len().next_multiple_of(4), 0);
                    }
                    out
                }
                None => item["text"].as_str().unwrap().as_bytes().to_vec(),
            };
            let [mo, ml] = self.data(mime.as_bytes());
            let [o, l] = self.data(&data);
            entries.push([format, mo, ml, o, l]);
        }
        let mut list = u32::try_from(entries.len()).unwrap().to_le_bytes().to_vec();
        for entry in entries {
            for word in entry {
                list.extend(word.to_le_bytes());
            }
        }
        list
    }

    /// spec 04.4 `FormatList` from `[{"format", "mime" (custom)}]`.
    fn format_list(&mut self, items: &[Json]) -> Vec<u8> {
        let mut list = u32::try_from(items.len()).unwrap().to_le_bytes().to_vec();
        for item in items {
            let format = lookup_enum("ClipboardFormat", item["format"].as_str().unwrap()).unwrap();
            let mime = item.get("mime").and_then(Json::as_str).unwrap_or("");
            let [mo, ml] = self.data(mime.as_bytes());
            for word in [format, mo, ml] {
                list.extend(word.to_le_bytes());
            }
        }
        list
    }

    fn data(&mut self, bytes: &[u8]) -> [u32; 2] {
        let at = u32::try_from(self.data.len()).unwrap();
        self.data.extend_from_slice(bytes);
        self.data.resize(self.data.len().next_multiple_of(4), 0);
        [at, u32::try_from(bytes.len()).unwrap()]
    }

    fn op(&mut self, op: &Json) {
        let name = op["op"].as_str().unwrap();
        let node = u(op, "node");
        match name {
            "CREATE" => {
                let ty = NodeType::from_name(op["type"].as_str().unwrap()).unwrap() as u32;
                self.rec(opcode::CREATE, 0, node, ty, 0, [0; 4]);
            }
            "APPEND" => self.rec(
                opcode::APPEND,
                0,
                node,
                u(op, "child"),
                u(op, "slot"),
                [0; 4],
            ),
            "INSERT_BEFORE" => self.rec(
                opcode::INSERT_BEFORE,
                0,
                node,
                u(op, "child"),
                u(op, "before"),
                [0; 4],
            ),
            "DESTROY" | "DETACH" => {
                self.rec(opcode::from_name(name).unwrap(), 0, node, 0, 0, [0; 4]);
            }
            "DESTROY_CHILDREN" => {
                self.rec(opcode::DESTROY_CHILDREN, 0, node, 0, u(op, "slot"), [0; 4]);
            }
            "SET" => {
                let info = prop(op);
                self.rec(
                    opcode::SET,
                    info.id,
                    node,
                    0,
                    state(op),
                    fixed(info, &op["value"]),
                );
            }
            "SET_DATA" => {
                let info = prop(op);
                let bytes = match &op["value"] {
                    // spec 04.4 ClipboardData and FormatList, as for CLIPBOARD_WRITE
                    Json::Array(items)
                        if info.ty
                            == ValueType::Data(strata::schema::DataFormat::ClipboardData) =>
                    {
                        self.clipboard_list(items)
                    }
                    Json::Array(items)
                        if info.ty == ValueType::Data(strata::schema::DataFormat::FormatList) =>
                    {
                        self.format_list(items)
                    }
                    // spec 04.4 FontFeatures: [["tnum", value], ...]
                    Json::Array(items)
                        if info.ty == ValueType::Data(strata::schema::DataFormat::FontFeatures) =>
                    {
                        let mut out = u32::try_from(items.len()).unwrap().to_le_bytes().to_vec();
                        for feature in items {
                            let tag: [u8; 4] =
                                feature[0].as_str().unwrap().as_bytes().try_into().unwrap();
                            out.extend(tag);
                            let value = u32::try_from(feature[1].as_u64().unwrap()).unwrap();
                            out.extend(value.to_le_bytes());
                        }
                        out
                    }
                    // spec 04.4 KeyChordList: [[key, modifiers], ...]
                    Json::Array(items)
                        if info.ty == ValueType::Data(strata::schema::DataFormat::KeyChordList) =>
                    {
                        let mut out = u32::try_from(items.len()).unwrap().to_le_bytes().to_vec();
                        for chord in items {
                            out.extend(logical_key(&chord[0]).to_le_bytes());
                            let mods = chord.get(1).map_or(0, |m| enum_value("Modifiers", m));
                            out.extend(mods.to_le_bytes());
                        }
                        out
                    }
                    // spec 04.4 TrackList: [[kind, value1, unit1, value2, unit2], ...] with the
                    // kinds single, minmax, fit_content, auto_fill, auto_fit; missing values
                    // are 0 and missing units px
                    Json::Array(items)
                        if info.ty == ValueType::Data(strata::schema::DataFormat::TrackList) =>
                    {
                        let mut out = u32::try_from(items.len()).unwrap().to_le_bytes().to_vec();
                        for track in items {
                            let t = track.as_array().unwrap();
                            let kind = ["single", "minmax", "fit_content", "auto_fill", "auto_fit"]
                                .iter()
                                .position(|k| Some(*k) == t[0].as_str())
                                .unwrap();
                            out.extend(u32::try_from(kind).unwrap().to_le_bytes());
                            for i in [1, 3] {
                                let value = t.get(i).map_or(0, f);
                                let unit = t
                                    .get(i + 1)
                                    .map_or(enums::unit::PX, |u| enum_value("Unit", u));
                                out.extend(value.to_le_bytes());
                                out.extend(unit.to_le_bytes());
                            }
                        }
                        out
                    }
                    // spec 04.4 SurfaceHandle: {"kind": n, "input_mode": m, "handles": [h0, h1]}
                    Json::Object(o) => {
                        let mut out = Vec::new();
                        for key in ["kind", "input_mode"] {
                            let v = o.get(key).and_then(Json::as_u64).unwrap_or(0);
                            out.extend(u32::try_from(v).unwrap().to_le_bytes());
                        }
                        let handles = o.get("handles").and_then(Json::as_array);
                        for i in 0..2 {
                            let h = handles.and_then(|h| h.get(i)).and_then(Json::as_u64);
                            out.extend(h.unwrap_or(0).to_le_bytes());
                        }
                        out
                    }
                    // spec 04.4 StringList
                    Json::Array(items) => {
                        let mut out = u32::try_from(items.len()).unwrap().to_le_bytes().to_vec();
                        for text in items {
                            let text = text.as_str().unwrap().as_bytes();
                            out.extend(u32::try_from(text.len()).unwrap().to_le_bytes());
                            out.extend(text);
                            out.resize(out.len().next_multiple_of(4), 0);
                        }
                        out
                    }
                    other => other.as_str().unwrap().as_bytes().to_vec(),
                };
                let [o, l] = self.data(&bytes);
                self.rec(opcode::SET_DATA, info.id, node, 0, state(op), [o, l, 0, 0]);
            }
            "RESET" => {
                let id = op.get("prop").map_or(0, |_| prop(op).id);
                let b = if op.get("all_states").is_some() {
                    u32::MAX
                } else {
                    state(op)
                };
                self.rec(opcode::RESET, id, node, 0, b, [0; 4]);
            }
            "SET_BULK" => {
                let info = prop(op);
                let entries = op["entries"].as_array().unwrap();
                let mut bytes = Vec::new();
                for e in entries {
                    bytes.extend(u32::try_from(e[0].as_u64().unwrap()).unwrap().to_le_bytes());
                    for w in fixed(info, &e[1]) {
                        bytes.extend(w.to_le_bytes());
                    }
                }
                let [o, l] = self.data(&bytes);
                let count = op
                    .get("count")
                    .map_or(u32::try_from(entries.len()).unwrap(), |c| {
                        u32::try_from(c.as_u64().unwrap()).unwrap()
                    });
                self.rec(opcode::SET_BULK, info.id, 0, count, state(op), [o, l, 0, 0]);
            }
            // spec 04.4 TransitionSpec; "remove": true sends empty data
            "SET_TRANSITION" => {
                let info = prop(op);
                let bytes = if op.get("remove").is_some() {
                    Vec::new()
                } else {
                    let mut b = Vec::new();
                    for w in [f(&op["duration"]), op.get("delay").map_or(0, f)] {
                        b.extend(w.to_le_bytes());
                    }
                    b.extend(curve_words(op));
                    b
                };
                let [o, l] = self.data(&bytes);
                self.rec(opcode::SET_TRANSITION, info.id, node, 0, 0, [o, l, 0, 0]);
            }
            // spec 04.4 AnimationSpec
            "ANIMATE" => {
                let info = prop(op);
                let mut b = Vec::new();
                for w in fixed(info, &op["value"]) {
                    b.extend(w.to_le_bytes());
                }
                for w in [f(&op["duration"]), op.get("delay").map_or(0, f)] {
                    b.extend(w.to_le_bytes());
                }
                b.extend(curve_words(op));
                let iterations = match op.get("iterations") {
                    Some(Json::String(t)) if t == "inf" => f32::INFINITY.to_bits(),
                    Some(n) => f(n),
                    None => 1.0f32.to_bits(),
                };
                b.extend(iterations.to_le_bytes());
                b.extend(0u32.to_le_bytes());
                let [o, l] = self.data(&b);
                self.rec(opcode::ANIMATE, info.id, node, 0, 0, [o, l, 0, 0]);
            }
            "ANIMATE_KEYFRAMES" => {
                let info = prop(op);
                let iterations = match op.get("iterations") {
                    Some(Json::String(t)) if t == "inf" => f32::INFINITY.to_bits(),
                    Some(n) => f(n),
                    None => 1.0f32.to_bits(),
                };
                let flags = op
                    .get("flags")
                    .map_or(0, |e| enum_value("AnimationFlags", e));
                let v = [
                    iterations,
                    f(&op["duration"]),
                    op.get("delay").map_or(0, f),
                    0,
                ];
                let res = u(op, "resource");
                self.rec(opcode::ANIMATE_KEYFRAMES, info.id, node, res, flags, v);
            }
            // spec 04.5: "key" is one character or a named key; bit 31 of b = pressed
            "HOST_KEY" => {
                let pressed = op.get("pressed").and_then(Json::as_bool).unwrap_or(true);
                let mods = op
                    .get("modifiers")
                    .map_or(0, |m| enum_value("Modifiers", m));
                let b = mods | if pressed { 1 << 31 } else { 0 };
                let v = [u(op, "code"), u(op, "location"), 0, 0];
                self.rec(opcode::HOST_KEY, 0, node, logical_key(&op["key"]), b, v);
            }
            // spec 06.11: committed text for the focused node of a window
            "HOST_TEXT" => {
                let [o, l] = self.data(op["text"].as_str().unwrap().as_bytes());
                self.rec(opcode::HOST_TEXT, 0, node, 0, 0, [o, l, 0, 0]);
            }
            // spec 19: what a host reports about its surface
            "HOST_RESIZE" => {
                let v = [f(&op["width"]), f(&op["height"]), f(&op["scale"]), 0];
                self.rec(opcode::HOST_RESIZE, 0, node, 0, 0, v);
            }
            "HOST_VISIBILITY" => {
                let a = u32::from(op["visible"].as_bool().unwrap());
                self.rec(opcode::HOST_VISIBILITY, 0, node, a, 0, [0; 4]);
            }
            "HOST_FOCUS" => {
                let a = enum_value("HostFocus", &op["focus"]);
                self.rec(opcode::HOST_FOCUS, 0, node, a, 0, [0; 4]);
            }
            // spec 04.4 ImeState: the preedit's DataRef, then the IME's caret in it
            "HOST_IME" => {
                let phase = enum_value("CompositionPhase", &op["phase"]);
                let [o, l] = self.data(op["text"].as_str().unwrap().as_bytes());
                let mut state = Vec::new();
                for w in [o, l, u(op, "start"), u(op, "end")] {
                    state.extend(w.to_le_bytes());
                }
                let [so, sl] = self.data(&state);
                self.rec(opcode::HOST_IME, 0, node, phase, 0, [so, sl, 0, 0]);
            }
            // spec 21.2: a template instance and its parameters (dynamic property IDs)
            "TEMPLATE_INSTANTIATE" => {
                self.rec(
                    opcode::TEMPLATE_INSTANTIATE,
                    0,
                    node,
                    u(op, "resource"),
                    0,
                    [0; 4],
                );
            }
            // a vec2 or vec4 parameter: a list of f32 values
            "SET_PARAM" if op["value"].is_array() => {
                let id = u16::try_from(u(op, "id")).unwrap();
                let mut v = [0u32; 4];
                for (i, x) in op["value"].as_array().unwrap().iter().enumerate() {
                    v[i] = f(x);
                }
                self.rec(opcode::SET, id, node, 0, 0, v);
            }
            "SET_PARAM" => {
                let id = u16::try_from(u(op, "id")).unwrap();
                let w = match &op["value"] {
                    Json::Bool(b) => u32::from(*b),
                    // {"f32": x} or a number with a fraction is an f32 parameter; "NaN" too
                    Json::Object(o) if o.contains_key("f32") => f(&o["f32"]),
                    Json::String(t) if t == "NaN" => f32::NAN.to_bits(),
                    v if v.is_f64() => f(v),
                    v => u32::try_from(v.as_u64().unwrap()).unwrap(),
                };
                self.rec(opcode::SET, id, node, 0, 0, [w, 0, 0, 0]);
            }
            "SET_PARAM_DATA" => {
                let id = u16::try_from(u(op, "id")).unwrap();
                let [o, l] = self.data(op["text"].as_str().unwrap().as_bytes());
                self.rec(opcode::SET_DATA, id, node, 0, 0, [o, l, 0, 0]);
            }
            // spec 21.5 data types: IndexRanges, U32Array and ColumnList (titles as
            // DataRefs into the data area)
            "SET_PARAM_RANGES" | "SET_PARAM_U32S" | "SET_PARAM_COLUMNS" => {
                let id = u16::try_from(u(op, "id")).unwrap();
                let mut b = Vec::new();
                let list = |k: &str| op[k].as_array().unwrap().clone();
                let count = |n: usize| u32::try_from(n).unwrap().to_le_bytes();
                match name {
                    "SET_PARAM_RANGES" => {
                        let ranges = list("ranges");
                        b.extend(count(ranges.len()));
                        for r in &ranges {
                            b.extend(word_of(&r[0]).to_le_bytes());
                            b.extend(word_of(&r[1]).to_le_bytes());
                        }
                    }
                    "SET_PARAM_U32S" => {
                        let values = list("values");
                        b.extend(count(values.len()));
                        for v in &values {
                            b.extend(word_of(v).to_le_bytes());
                        }
                    }
                    _ => {
                        let columns = list("columns");
                        b.extend(count(columns.len()));
                        for c in &columns {
                            let [to, tl] = self.data(c["title"].as_str().unwrap().as_bytes());
                            let flags = c.get("flags").map_or(0, |f| {
                                f.as_array().unwrap().iter().fold(0, |acc, n| {
                                    acc | match n.as_str().unwrap() {
                                        "sortable" => 1,
                                        "resizable" => 2,
                                        "reorderable" => 4,
                                        "hidden" => 8,
                                        other => panic!("unknown column flag {other}"),
                                    }
                                })
                            });
                            let num = |k: &str| c.get(k).map_or(0, f);
                            for w in [
                                to,
                                tl,
                                num("width"),
                                num("min_width"),
                                num("max_width"),
                                flags,
                                c.get("align").map_or(0, word_of),
                                c.get("id").map_or(0, word_of),
                                0,
                                0,
                            ] {
                                b.extend(w.to_le_bytes());
                            }
                        }
                    }
                }
                let [o, l] = self.data(&b);
                self.rec(opcode::SET_DATA, id, node, 0, 0, [o, l, 0, 0]);
            }
            "INPUT_SET_SELECTION" => {
                let (a, b) = (u(op, "start"), u(op, "end"));
                self.rec(opcode::INPUT_SET_SELECTION, 0, node, a, b, [0; 4]);
            }
            "INPUT_REPLACE" => {
                let [o, l] = self.data(op["text"].as_str().unwrap().as_bytes());
                let (a, b) = (u(op, "start"), u(op, "end"));
                self.rec(opcode::INPUT_REPLACE, 0, node, a, b, [o, l, 0, 0]);
            }
            "SCROLL_TO" => {
                let behavior = enum_value("ScrollBehavior", &op["behavior"]);
                let v = [f(&op["x"]), f(&op["y"]), 0, 0];
                self.rec(opcode::SCROLL_TO, 0, node, behavior, 0, v);
            }
            "SCROLL_INTO_VIEW" => {
                let behavior = enum_value("ScrollBehavior", &op["behavior"]);
                let align = enum_value("ScrollAlign", &op["align"]);
                self.rec(opcode::SCROLL_INTO_VIEW, 0, node, behavior, align, [0; 4]);
            }
            "FOCUS" => {
                let ring = u32::from(op.get("ring").and_then(Json::as_bool).unwrap_or(false));
                self.rec(opcode::FOCUS, 0, node, 0, ring, [0; 4]);
            }
            "STOP_ANIMATION" => {
                let id = op.get("prop").map_or(0, |_| prop(op).id);
                let keep = u32::from(op.get("keep").and_then(Json::as_bool).unwrap_or(false));
                self.rec(opcode::STOP_ANIMATION, id, node, keep, 0, [0; 4]);
            }
            "WINDOW_ACTION" => self.rec(
                opcode::WINDOW_ACTION,
                0,
                node,
                enum_value("WindowAction", &op["action"]),
                0,
                [0; 4],
            ),
            "MARK" => self.rec(opcode::MARK, 0, 0, u(op, "marker"), 0, [0; 4]),
            // spec 04.4 ClipboardData: [{"format", "mime" (custom), "text" or "list"}]
            "CLIPBOARD_WRITE" => {
                let list = self.clipboard_list(op["items"].as_array().unwrap());
                let [o, l] = self.data(&list);
                self.rec(opcode::CLIPBOARD_WRITE, 0, node, 0, 0, [o, l, 0, 0]);
            }
            "QUERY" => {
                let kind = query_kind::from_name(op["kind"].as_str().unwrap()).unwrap();
                // text_measure: f32[0] maximum width, u32[2..3] DataRef to the text
                let mut v = [0; 4];
                if let Some(w) = op.get("width") {
                    v[0] = f(w);
                }
                // hit_test: f32[0..1] window position
                if let (Some(x), Some(y)) = (op.get("x"), op.get("y")) {
                    v[0] = f(x);
                    v[1] = f(y);
                }
                if let Some(text) = op.get("text").and_then(Json::as_str) {
                    let [offset, len] = self.data(text.as_bytes());
                    v[2] = offset;
                    v[3] = len;
                }
                // clipboard_read: u32[0] ClipboardFormat, u32[2..3] MIME type for custom
                if let Some(format) = op.get("format").and_then(Json::as_str) {
                    v[0] = lookup_enum("ClipboardFormat", format).unwrap();
                }
                if let Some(mime) = op.get("mime").and_then(Json::as_str) {
                    let [offset, len] = self.data(mime.as_bytes());
                    v[2] = offset;
                    v[3] = len;
                }
                // text_caret_rect: u32[0] code point index
                if let Some(index) = op.get("index") {
                    v[0] = u32::try_from(index.as_u64().unwrap()).unwrap();
                }
                // property_value: u32[0] property ID
                if op.get("prop").is_some() {
                    v[0] = u32::from(prop(op).id);
                }
                self.rec(opcode::QUERY, 0, node, kind, u(op, "request"), v);
            }
            // spec 06.4: data as hex bytes ("data_hex") or as a path ("path", data_is_path)
            "RESOURCE_CREATE" => {
                let kind = lookup_enum("ResourceKind", op["kind"].as_str().unwrap()).unwrap();
                let (bytes, flags) = match (op.get("data_hex"), op.get("path")) {
                    // spec 04.4 Keyframes: {"type": n, "frames": [[offset, value], ...]}
                    (None, None) if op.get("keyframes").is_some() => {
                        let k = &op["keyframes"];
                        let frames = k["frames"].as_array().unwrap();
                        let mut b = Vec::new();
                        b.extend(u(k, "type").to_le_bytes());
                        b.extend(u32::try_from(frames.len()).unwrap().to_le_bytes());
                        for frame in frames {
                            b.extend(f(&frame[0]).to_le_bytes());
                            // optional easing and params, else linear
                            let easing = frame.get(2).map_or(0, |e| enum_value("Easing", e));
                            b.extend(easing.to_le_bytes());
                            for i in 0..4 {
                                let p = frame.get(3).and_then(|p| p.get(i)).map_or(0, f);
                                b.extend(p.to_le_bytes());
                            }
                            let mut value = [0u32; 4];
                            for (i, x) in frame[1].as_array().unwrap().iter().enumerate() {
                                value[i] = f(x);
                            }
                            for w in value {
                                b.extend(w.to_le_bytes());
                            }
                            b.extend([0u8; 8]); // reserved
                        }
                        (b, 0)
                    }
                    // the bytes of a file of the repository (the standard style's templates)
                    (None, None) if op.get("file").is_some() => {
                        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
                            .join("..")
                            .join(op["file"].as_str().unwrap());
                        (std::fs::read(path).unwrap(), 0)
                    }
                    (Some(h), _) => (hex(h.as_str().unwrap()), 0),
                    (None, Some(p)) => (
                        p.as_str().unwrap().as_bytes().to_vec(),
                        enums::resource_flags::DATA_IS_PATH,
                    ),
                    (None, None) => (Vec::new(), 0),
                };
                let [offset, len] = self.data(&bytes);
                self.rec(
                    opcode::RESOURCE_CREATE,
                    0,
                    node,
                    kind,
                    flags,
                    [offset, len, 0, 0],
                );
            }
            "RESOURCE_DESTROY" => self.rec(opcode::RESOURCE_DESTROY, 0, node, 0, 0, [0; 4]),
            // spec 04.4 PixelWrite as hex bytes
            "RESOURCE_WRITE" => {
                let format = lookup_enum("PixelFormat", op["format"].as_str().unwrap()).unwrap();
                let [offset, len] = self.data(&hex(op["data_hex"].as_str().unwrap()));
                self.rec(
                    opcode::RESOURCE_WRITE,
                    0,
                    node,
                    format,
                    0,
                    [offset, len, 0, 0],
                );
            }
            // spec 27.1: headless windows take input through HOST_POINTER
            "HOST_POINTER" => {
                let kind = lookup_enum("HostPointerKind", op["kind"].as_str().unwrap()).unwrap();
                let name = |key: &str, e: &str, default: &str| {
                    let v = op.get(key).and_then(Json::as_str).unwrap_or(default);
                    lookup_enum(e, v).unwrap()
                };
                let b = (name("pointer", "PointerType", "mouse") << 8)
                    | name("button", "MouseButton", "none")
                    | (op
                        .get("modifiers")
                        .map_or(0, |m| enum_value("Modifiers", m))
                        << 16);
                let v = [
                    f(&op["x"]),
                    f(&op["y"]),
                    op.get("dx").map_or(0, f),
                    op.get("dy").map_or(0, f),
                ];
                self.rec(opcode::HOST_POINTER, 0, node, kind, b, v);
            }
            "POINTER_CAPTURE" => {
                self.rec(
                    opcode::POINTER_CAPTURE,
                    0,
                    node,
                    u(op, "pointer"),
                    0,
                    [0; 4],
                );
            }
            "POINTER_RELEASE" => {
                self.rec(
                    opcode::POINTER_RELEASE,
                    0,
                    node,
                    u(op, "pointer"),
                    0,
                    [0; 4],
                );
            }
            "DEBUG_SET" => self.rec(opcode::DEBUG_SET, 0, 0, u(op, "flags"), 0, [0; 4]),
            "DEBUG_ADVANCE_TIME" => {
                self.rec(
                    opcode::DEBUG_ADVANCE_TIME,
                    0,
                    0,
                    0,
                    0,
                    [f(&op["ms"]), 0, 0, 0],
                );
            }
            "RAW" => {
                let v: Vec<u32> = op.get("v").map_or(vec![0; 4], |v| {
                    v.as_array()
                        .unwrap()
                        .iter()
                        .map(|x| u32::try_from(x.as_u64().unwrap()).unwrap())
                        .collect()
                });
                let mut v = v;
                // data for the record: its DataRef goes to v[0..1]
                if let Some(h) = op.get("data_hex") {
                    let [o, l] = self.data(&hex(h.as_str().unwrap()));
                    v[0] = o;
                    v[1] = l;
                }
                let p = u16::try_from(u(op, "prop")).unwrap();
                self.rec(
                    u16::try_from(u(op, "opcode")).unwrap(),
                    p,
                    node,
                    u(op, "a"),
                    u(op, "b"),
                    [v[0], v[1], v[2], v[3]],
                );
            }
            other => panic!("runner: unknown neutral op {other}"),
        }
    }

    fn finish(&self, batch_id: u32, flags: u16) -> Vec<u8> {
        let n = u32::try_from(self.records.len()).unwrap();
        let mut out = Vec::new();
        out.extend_from_slice(&COMMAND_MAGIC);
        out.extend_from_slice(&FORMAT_VERSION.to_le_bytes());
        out.extend_from_slice(&flags.to_le_bytes());
        for w in [
            n,
            32 + 32 * n,
            u32::try_from(self.data.len()).unwrap(),
            batch_id,
            0,
            0,
        ] {
            out.extend_from_slice(&w.to_le_bytes());
        }
        for r in &self.records {
            let head = r[0];
            out.extend_from_slice(&u16::try_from(head & 0xFFFF).unwrap().to_le_bytes());
            out.extend_from_slice(&u16::try_from(head >> 16).unwrap().to_le_bytes());
            for w in &r[1..] {
                out.extend_from_slice(&w.to_le_bytes());
            }
        }
        out.extend_from_slice(&self.data);
        out
    }
}

fn buffer_flags(j: &Json) -> u16 {
    let names = j
        .get("flags")
        .and_then(Json::as_array)
        .cloned()
        .unwrap_or_default();
    names.iter().fold(0, |acc, n| {
        acc | match n.as_str().unwrap() {
            "STRICT" => 1,
            "QUIET" => 2,
            "VALIDATE" => 4,
            other => panic!("unknown flag {other}"),
        }
    }) | j
        .get("flags")
        .and_then(Json::as_u64)
        .map_or(0, |v| u16::try_from(v).unwrap())
}

fn encode(batch: &Json) -> Vec<u8> {
    let mut w = Writer::default();
    for op in batch["ops"].as_array().unwrap() {
        w.op(op);
    }
    w.finish(u(batch, "batch_id"), buffer_flags(batch))
}

#[test]
fn writer() {
    for (path, case) in cases("writer") {
        let expected = std::fs::read(path.with_extension("bin")).unwrap();
        assert_eq!(encode(&case), expected, "{}", case["id"]);
    }
}

// --- Kernel ----------------------------------------------------------------------------------

#[derive(Debug, PartialEq)]
struct Event {
    ty: u16,
    sub: u16,
    node: u32,
    a: u32,
    b: u32,
    v: [u32; 4],
    /// The bytes `v[2..3]` point to as a `DataRef` (spec 03.4), when they fit the buffer;
    /// meaningful only for events with data.
    data: Vec<u8>,
}

fn word(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(b[at..at + 4].try_into().unwrap())
}

fn decode(buf: &[u8]) -> Vec<Event> {
    (0..word(buf, 8) as usize)
        .map(|i| {
            let at = 32 + 32 * i;
            Event {
                ty: u16::from_le_bytes([buf[at], buf[at + 1]]),
                sub: u16::from_le_bytes([buf[at + 2], buf[at + 3]]),
                node: word(buf, at + 4),
                a: word(buf, at + 8),
                b: word(buf, at + 12),
                v: [16, 20, 24, 28].map(|k| word(buf, at + k)),
                data: {
                    let start = word(buf, 12) as usize + word(buf, at + 24) as usize;
                    let len = word(buf, at + 28) as usize;
                    buf.get(start..start.saturating_add(len))
                        .unwrap_or_default()
                        .to_vec()
                },
            }
        })
        .collect()
}

fn check_event(id: &str, i: usize, got: &Event, want: &Json) {
    let ty = event_type::from_name(want["type"].as_str().unwrap()).unwrap();
    assert_eq!(got.ty, ty, "{id}: event {i} type");
    // a diagnostic code in b of a non-diagnostic event (RESOURCE_FAILED)
    if let Some(code) = want.get("code_b") {
        let code = DiagnosticCode::from_name(code.as_str().unwrap()).unwrap();
        assert_eq!(got.b, code as u32, "{id}: event {i} code in b");
    }
    if let Some(code) = want.get("code") {
        let code = DiagnosticCode::from_name(code.as_str().unwrap()).unwrap();
        assert_eq!(got.b, code as u32, "{id}: event {i} diagnostic code");
        // the code's severity unless the case names another (FOCUS warns, spec 06.7)
        let severity = want.get("severity").map_or(code.severity(), |s| {
            lookup_enum("Severity", s.as_str().unwrap()).unwrap()
        });
        assert_eq!(u32::from(got.sub), severity, "{id}: event {i} severity");
    }
    for (key, value) in [
        ("node", got.node),
        ("a", got.a),
        ("b", got.b),
        ("sub", u32::from(got.sub)),
    ] {
        if let Some(w) = want.get(key).and_then(Json::as_u64) {
            assert_eq!(u64::from(value), w, "{id}: event {i} field {key}");
        }
    }
    // v word by word: a number is an f32, {"u32": n} an integer
    if let Some(words) = want.get("v").and_then(Json::as_array) {
        for (k, w) in words.iter().enumerate() {
            if let Some(n) = w.get("u32").and_then(Json::as_u64) {
                assert_eq!(u64::from(got.v[k]), n, "{id}: event {i} v[{k}]");
            } else {
                let got_f = f64::from(f32::from_bits(got.v[k]));
                let want_f = w.as_f64().unwrap();
                assert!(
                    (got_f - want_f).abs() < 1e-3,
                    "{id}: event {i} v[{k}] is {got_f}, expected {want_f}"
                );
            }
        }
    }
    // UTF-8 text in the data area (TEXT_CHANGED, TEXT_INPUT)
    if let Some(text) = want.get("text").and_then(Json::as_str) {
        assert_eq!(
            String::from_utf8_lossy(&got.data),
            text,
            "{id}: event {i} text"
        );
    }
    // u32 words at the start of the data area (TEMPLATE_REGISTERED: a ParamList)
    if let Some(values) = want.get("data_u32").and_then(Json::as_array) {
        for (k, w) in values.iter().enumerate() {
            // null: a word that is not pinned (a DataRef offset)
            if w.is_null() {
                continue;
            }
            let got_w = got.data.get(k * 4..k * 4 + 4).map(|c| word(c, 0));
            assert_eq!(
                got_w.map(u64::from),
                w.as_u64(),
                "{id}: event {i} data word {k}"
            );
        }
    }
    // f32 values in the data area (WINDOW_INSETS_CHANGED)
    if let Some(values) = want.get("data_f32").and_then(Json::as_array) {
        let got_f: Vec<f32> = got
            .data
            .chunks_exact(4)
            .map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]]))
            .collect();
        assert_eq!(got_f.len(), values.len(), "{id}: event {i} data {got_f:?}");
        for (k, w) in values.iter().enumerate() {
            assert!(
                (f64::from(got_f[k]) - w.as_f64().unwrap()).abs() < 1e-4,
                "{id}: event {i} data {got_f:?}, expected {values:?}"
            );
        }
    }
    // a rect in v (spec 04.1): x, y, width, height
    if let Some(rect) = want.get("rect").and_then(Json::as_array) {
        assert_eq!(rect.len(), 4, "{id}: event {i}: a rect has four values");
        let got_rect = got.v.map(f32::from_bits);
        for (k, w) in rect.iter().enumerate() {
            let w = w.as_f64().unwrap();
            assert!(
                (f64::from(got_rect[k]) - w).abs() < 1e-4,
                "{id}: event {i} rect {got_rect:?}, expected {rect:?}"
            );
        }
    }
}

#[test]
fn kernel() {
    run("kernel");
}

#[test]
fn layout() {
    run("layout");
}

#[test]
fn render() {
    run("render");
}

#[test]
fn interaction() {
    run("interaction");
}

/// The configuration of every conformance context: headless, paths relative to the
/// conformance directory.
fn config() -> Config {
    Config {
        flags: init_flags::HEADLESS,
        app_id: "dev.strata.conformance".into(),
        app_name: "Conformance".into(),
        // paths in cases are relative to the conformance directory
        resource_root: Some(root().to_string_lossy().into_owned()),
        ..Config::default()
    }
}

/// A headless context past its startup frame.
fn start(id: &str) -> Context {
    start_with(id, &config())
}

/// A headless context with `config` past its startup frame.
fn start_with(id: &str, config: &Config) -> Context {
    let ctx = Context::new(config).unwrap();
    let mut out = vec![0u8; 1 << 20];
    let startup = ctx.frame(0, &mut out).unwrap();
    assert_eq!(startup.events, 2, "{id}: CAPABILITIES and SYSTEM_SETTINGS");
    ctx
}

/// Submits one buffer and runs frames until one delivers no events; the return code of
/// `strata_submit`.
fn step(ctx: &Context, bytes: &[u8], events: &mut Vec<Event>) -> i64 {
    let mut out = vec![0u8; 1 << 20];
    let result = ctx.submit(bytes).map_err(strata::Error::code);
    loop {
        let r = ctx.frame(0, &mut out).unwrap();
        if r.events == 0 {
            break;
        }
        events.extend(decode(&out[..r.written]));
    }
    result.err().map_or(0, i64::from)
}

/// Applies the batches of a case, each in its own frame so platform reports follow their
/// batch, and checks their return codes.
fn play(ctx: &Context, id: &str, case: &Json) -> Vec<Event> {
    let mut events = Vec::new();
    for batch in case["batches"].as_array().unwrap() {
        let bytes = match batch.get("hex") {
            Some(h) => hex(h.as_str().unwrap()),
            None => encode(batch),
        };
        let want = batch.get("submit").and_then(Json::as_i64).unwrap_or(0);
        let code = step(ctx, &bytes, &mut events);
        assert_eq!(code, want, "{id}: return code of strata_submit");
    }
    events
}

fn check_events(id: &str, events: &[Event], case: &Json) {
    if let Some(want) = case.get("expect").and_then(Json::as_array) {
        assert_eq!(events.len(), want.len(), "{id}: number of events");
        for (i, (got, w)) in events.iter().zip(want).enumerate() {
            check_event(id, i, got, w);
        }
    }
}

/// Runs every case of `conformance/<part>` headless, one frame per batch.
fn run(part: &str) {
    let cases = cases(part);
    assert!(!cases.is_empty());
    for (_, case) in cases {
        let id = case["id"].as_str().unwrap();
        assert!(
            case["spec"].is_string(),
            "{id}: every test names its spec section (spec 27.1)"
        );
        // spec 02.1 `StrataConfig` fields a case sets: {"config": {"max_event_coalesce_ms": 1}}
        let mut config = config();
        if let Some(ms) = case.pointer("/config/max_event_coalesce_ms") {
            config.max_event_coalesce_ms = word_of(ms);
        }
        let ctx = start_with(id, &config);
        let events = play(&ctx, id, &case);
        check_events(id, &events, &case);
        if let Some(image) = case.get("image") {
            check_image(&ctx, id, image);
        }
    }
}

/// spec 27.1 render part: the headless frame of a window matches a reference PNG bit for bit.
/// `STRATA_BLESS=1` writes the references instead; the `pixels` list (x, y, RGBA) pins the
/// values that are known by hand, so a blessed image cannot silently be wrong there.
fn check_image(ctx: &Context, id: &str, image: &Json) {
    let window = u(image, "window");
    let frame = ctx
        .window_frame(window)
        .unwrap_or_else(|| panic!("{id}: window {window} has no frame"));
    let (width, height) = (usize::from(frame.width), usize::from(frame.height));
    let rgba = frame.rgba();
    for pixel in image["pixels"].as_array().map_or(&[][..], Vec::as_slice) {
        let pixel = pixel.as_array().unwrap();
        let (x, y) = (
            pixel[0].as_u64().unwrap() as usize,
            pixel[1].as_u64().unwrap() as usize,
        );
        let want: Vec<u8> = pixel[2]
            .as_array()
            .unwrap()
            .iter()
            .map(|c| u8::try_from(c.as_u64().unwrap()).unwrap())
            .collect();
        let at = (y * width + x) * 4;
        assert_eq!(&rgba[at..at + 4], &want[..], "{id}: pixel {x},{y}");
    }
    let path = root().join("render").join(image["png"].as_str().unwrap());
    if std::env::var_os("STRATA_BLESS").is_some() {
        let file = std::fs::File::create(&path).unwrap();
        let mut enc = png::Encoder::new(
            std::io::BufWriter::new(file),
            u32::from(frame.width),
            u32::from(frame.height),
        );
        enc.set_color(png::ColorType::Rgba);
        enc.set_depth(png::BitDepth::Eight);
        let mut writer = enc.write_header().unwrap();
        writer.write_image_data(&rgba).unwrap();
        return;
    }
    let decoder = png::Decoder::new(std::io::BufReader::new(
        std::fs::File::open(&path).unwrap_or_else(|e| panic!("{id}: {}: {e}", path.display())),
    ));
    let mut reader = decoder.read_info().unwrap();
    let mut buf = vec![0; reader.output_buffer_size().unwrap()];
    let info = reader.next_frame(&mut buf).unwrap();
    assert_eq!(
        (info.width as usize, info.height as usize),
        (width, height),
        "{id}: image size"
    );
    assert_eq!(
        info.color_type,
        png::ColorType::Rgba,
        "{id}: reference is RGBA"
    );
    let differing = buf[..info.buffer_size()]
        .chunks_exact(4)
        .zip(rgba.chunks_exact(4))
        .filter(|(a, b)| a != b)
        .count();
    assert_eq!(
        differing,
        0,
        "{id}: {differing} pixels differ from {}",
        path.display()
    );
}

fn hex(text: &str) -> Vec<u8> {
    let digits: Vec<u8> = text.bytes().filter(u8::is_ascii_hexdigit).collect();
    digits
        .chunks(2)
        .map(|p| u8::from_str_radix(std::str::from_utf8(p).unwrap(), 16).unwrap())
        .collect()
}

// --- Recording -------------------------------------------------------------------------------

/// Names the case `record_session` plays; set only for the child process of `record`.
const RECORD_CASE: &str = "STRATA_CONFORMANCE_RECORD_CASE";

/// spec 27.4, 27.5: each case of `conformance/record` is played in a child process of this
/// test binary with `STRATA_RECORD` set (the core reads it at `Context::new`, and changing the
/// environment of this process would race the other tests), then the file is checked: the
/// format, one command entry per batch, the events, the resources, what must not appear in
/// it, and that the recorded commands replay to the recorded events.
#[test]
fn record() {
    let cases = cases("record");
    assert!(!cases.is_empty());
    let exe = std::env::current_exe().unwrap();
    for (path, case) in cases {
        let id = case["id"].as_str().unwrap();
        assert!(
            case["spec"].is_string(),
            "{id}: every test names its spec section (spec 27.1)"
        );
        let stem = path.file_stem().unwrap().to_string_lossy().into_owned();
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        let file = std::env::temp_dir().join(format!(
            "strata-conformance-{}-{nanos}-{stem}.strec",
            std::process::id()
        ));
        // a file left by an earlier run must not pass for this one's recording
        let _ = std::fs::remove_file(&file);
        let child = std::process::Command::new(&exe)
            .args(["record_session", "--exact", "--ignored", "--test-threads=1"])
            .env("STRATA_RECORD", &file)
            .env(RECORD_CASE, &path)
            .output()
            .unwrap();
        // read and remove before any assert, so no failure leaves the file behind
        let bytes = std::fs::read(&file);
        let _ = std::fs::remove_file(&file);
        assert!(
            child.status.success(),
            "{id}: the recorded session failed: {}{}",
            String::from_utf8_lossy(&child.stdout),
            String::from_utf8_lossy(&child.stderr)
        );
        let bytes = bytes.unwrap_or_else(|e| panic!("{id}: no recording at {file:?}: {e}"));
        check_recording(id, &case, &bytes);
    }
}

/// The session `record` records: the batches of the case named by [`RECORD_CASE`].
#[test]
#[ignore = "the child process of `record`, which sets STRATA_RECORD for it"]
fn record_session() {
    let Ok(path) = std::env::var(RECORD_CASE) else {
        return;
    };
    let case: Json = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    let id = case["id"].as_str().unwrap();
    let ctx = start(id);
    play(&ctx, id, &case);
    ctx.shutdown().unwrap();
}

/// One entry of a recording (spec 27.5).
struct Entry<'a> {
    kind: u8,
    data: &'a [u8],
}

/// Splits a recording into its entries, checking the header and the entry layout.
fn entries<'a>(id: &str, bytes: &'a [u8]) -> Vec<Entry<'a>> {
    assert!(bytes.len() >= 16, "{id}: a header of 16 bytes");
    assert_eq!(&bytes[..4], b"STRR", "{id}: magic");
    assert_eq!(u16::from_le_bytes([bytes[4], bytes[5]]), 1, "{id}: version");
    assert_eq!(&bytes[6..8], [0, 0], "{id}: reserved header bytes");
    let mut out = Vec::new();
    let (mut at, mut last_time) = (16, 0);
    while at < bytes.len() {
        assert!(at + 16 <= bytes.len(), "{id}: entry {} cut off", out.len());
        let time = u64::from_le_bytes(bytes[at..at + 8].try_into().unwrap());
        assert!(
            time >= last_time,
            "{id}: entry {} goes back in time",
            out.len()
        );
        last_time = time;
        let kind = bytes[at + 8];
        assert!(
            (1..=4).contains(&kind),
            "{id}: entry {} kind {kind}",
            out.len()
        );
        assert_eq!(
            &bytes[at + 9..at + 12],
            [0, 0, 0],
            "{id}: reserved entry bytes"
        );
        let length = word(bytes, at + 12) as usize;
        let data = bytes
            .get(at + 16..at + 16 + length)
            .unwrap_or_else(|| panic!("{id}: entry {} longer than the file", out.len()));
        out.push(Entry { kind, data });
        at += 16 + length;
    }
    out
}

fn contains(haystack: &[u8], needle: &[u8]) -> bool {
    haystack.windows(needle.len()).any(|w| w == needle)
}

fn check_recording(id: &str, case: &Json, bytes: &[u8]) {
    let entries = entries(id, bytes);
    let of = |kind: u8| -> Vec<&[u8]> {
        entries
            .iter()
            .filter(|e| e.kind == kind)
            .map(|e| e.data)
            .collect()
    };
    // kind 1 first: the configuration the context was created with
    assert_eq!(
        entries.first().map(|e| e.kind),
        Some(1),
        "{id}: configuration first"
    );
    let json: Json = serde_json::from_slice(entries[0].data).unwrap();
    assert_eq!(
        json["app_id"], "dev.strata.conformance",
        "{id}: configuration"
    );
    assert_eq!(
        json["flags"],
        u64::from(init_flags::HEADLESS),
        "{id}: configuration"
    );
    // what must never reach the file (password contents), but was submitted
    let secrets: Vec<&str> = case["record"]["absent"]
        .as_array()
        .map(|a| a.iter().map(|s| s.as_str().unwrap()).collect())
        .unwrap_or_default();
    for secret in &secrets {
        assert!(
            !contains(bytes, secret.as_bytes()),
            "{id}: {secret:?} is in the recording"
        );
    }
    // what must stay (visible contents next to a password)
    for kept in case["record"]["present"].as_array().into_iter().flatten() {
        let kept = kept.as_str().unwrap();
        assert!(
            contains(bytes, kept.as_bytes()),
            "{id}: {kept:?} is not in the recording"
        );
    }
    // kind 2: every batch as applied, byte for byte, with only the secrets masked
    let batches = case["batches"].as_array().unwrap();
    let commands = of(2);
    assert_eq!(commands.len(), batches.len(), "{id}: command entries");
    let mut redacted = false;
    for (i, (got, batch)) in commands.iter().zip(batches).enumerate() {
        let mut expected = encode(batch);
        for secret in &secrets {
            let secret = secret.as_bytes();
            let mut at = 0;
            while let Some(found) = expected[at..]
                .windows(secret.len())
                .position(|w| w == secret)
            {
                redacted = true;
                let start = at + found;
                expected[start..start + secret.len()].fill(b'*');
                at = start + secret.len();
            }
        }
        assert_eq!(*got, expected, "{id}: command entry {i}");
    }
    assert_eq!(
        redacted,
        !secrets.is_empty(),
        "{id}: the secrets are submitted"
    );
    // kind 3: the startup frame, then what the session delivered
    let buffers = of(3);
    let startup = buffers.first().map(|b| decode(b)).unwrap_or_default();
    assert_eq!(
        startup.len(),
        2,
        "{id}: CAPABILITIES and SYSTEM_SETTINGS recorded"
    );
    let events: Vec<Event> = buffers[1..].iter().flat_map(|b| decode(b)).collect();
    check_events(id, &events, case);
    // kind 4: the content of path resources, as read
    for want in case["record"]["resources"].as_array().into_iter().flatten() {
        let path = want["path"].as_str().unwrap();
        let content = std::fs::read(root().join(path)).unwrap();
        let mut entry = u(want, "node").to_le_bytes().to_vec();
        entry.extend(u32::try_from(path.len()).unwrap().to_le_bytes());
        entry.extend(path.as_bytes());
        entry.extend(content);
        assert!(
            of(4).contains(&entry.as_slice()),
            "{id}: resource {path} not recorded"
        );
    }
    // the recorded commands alone reproduce the recorded events (spec 27.4 replay)
    let ctx = start(id);
    let mut replayed = Vec::new();
    for (i, command) in commands.iter().enumerate() {
        let want = batches[i].get("submit").and_then(Json::as_i64).unwrap_or(0);
        let code = step(&ctx, command, &mut replayed);
        assert_eq!(code, want, "{id}: replayed return code of batch {i}");
    }
    assert_eq!(replayed, events, "{id}: replayed events");
}

// --- Trace -----------------------------------------------------------------------------------

/// Names the case `trace_session` plays; set only for the child process of `trace`.
const TRACE_CASE: &str = "STRATA_CONFORMANCE_TRACE_CASE";

/// spec 27.4 `STRATA_TRACE`: each case of `conformance/trace` is played in a child process of
/// this test binary with `STRATA_TRACE` set (read at `Context::new`, like `STRATA_RECORD`), then
/// the file is checked: Chrome's trace event format in the JSON array form, which may stay
/// open, a complete event (`ph: X`) for every stage the case names and the counters it names.
#[test]
fn trace() {
    let cases = cases("trace");
    assert!(!cases.is_empty());
    let exe = std::env::current_exe().unwrap();
    for (path, case) in cases {
        let id = case["id"].as_str().unwrap();
        assert!(
            case["spec"].is_string(),
            "{id}: every test names its spec section (spec 27.1)"
        );
        let stem = path.file_stem().unwrap().to_string_lossy().into_owned();
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        let file = std::env::temp_dir().join(format!(
            "strata-conformance-{}-{nanos}-{stem}.json",
            std::process::id()
        ));
        // a file left by an earlier run must not pass for this one's trace
        let _ = std::fs::remove_file(&file);
        let child = std::process::Command::new(&exe)
            .args(["trace_session", "--exact", "--ignored", "--test-threads=1"])
            .env("STRATA_TRACE", &file)
            .env(TRACE_CASE, &path)
            .output()
            .unwrap();
        // read and remove before any assert, so no failure leaves the file behind
        let text = std::fs::read_to_string(&file);
        let _ = std::fs::remove_file(&file);
        assert!(
            child.status.success(),
            "{id}: the traced session failed: {}{}",
            String::from_utf8_lossy(&child.stdout),
            String::from_utf8_lossy(&child.stderr)
        );
        let text = text.unwrap_or_else(|e| panic!("{id}: no trace at {file:?}: {e}"));
        check_trace(id, &case, &text);
    }
}

/// The session `trace` traces: the batches of the case named by [`TRACE_CASE`].
#[test]
#[ignore = "the child process of `trace`, which sets STRATA_TRACE for it"]
fn trace_session() {
    let Ok(path) = std::env::var(TRACE_CASE) else {
        return;
    };
    let case: Json = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    let id = case["id"].as_str().unwrap();
    let ctx = start(id);
    play(&ctx, id, &case);
    ctx.shutdown().unwrap();
}

fn check_trace(id: &str, case: &Json, text: &str) {
    let body = text.trim_end();
    assert!(body.starts_with('['), "{id}: the trace is a JSON array");
    // the array form may end without the closing bracket (Chrome's trace event format)
    let closed = if body.ends_with(']') {
        body.to_owned()
    } else {
        format!("{}]", body.trim_end_matches(','))
    };
    let events: Json = serde_json::from_str(&closed)
        .unwrap_or_else(|e| panic!("{id}: the trace is no JSON array: {e}"));
    let events = events.as_array().unwrap();
    for event in events {
        assert!(event["name"].is_string(), "{id}: every event has a name");
        assert!(event["ts"].is_u64(), "{id}: every event has a time stamp");
        assert!(event["pid"].is_u64(), "{id}: every event has a process");
        match event["ph"].as_str() {
            Some("X") => assert!(
                event["dur"].is_u64(),
                "{id}: a complete event has a duration"
            ),
            Some("C") => assert!(
                event["args"].as_object().is_some_and(|a| !a.is_empty()),
                "{id}: a counter has values"
            ),
            other => panic!("{id}: unexpected event phase {other:?}"),
        }
    }
    let has = |ph: &str, name: &str| events.iter().any(|e| e["ph"] == ph && e["name"] == name);
    for stage in case["trace"]["stages"].as_array().unwrap() {
        let stage = stage.as_str().unwrap();
        assert!(
            has("X", stage),
            "{id}: no complete event for stage {stage:?}"
        );
    }
    for counter in case["trace"]["counters"].as_array().unwrap() {
        let counter = counter.as_str().unwrap();
        assert!(has("C", counter), "{id}: no counter {counter:?}");
    }
}

// --- Fuzz seeds ------------------------------------------------------------------------------

/// Writes the seed corpus of the cargo-fuzz targets into `core/fuzz/seeds/<target>`: the
/// batches of every case as one input of `buffer`, the bytes of `reader` and `writer` cases, the
/// reference images for `resource` and the bundled font for `font`. CI runs it before fuzzing:
/// `cargo test --test conformance -- --ignored fuzz_seeds`.
#[test]
#[ignore = "writes files; run by the fuzz job"]
fn fuzz_seeds() {
    let seeds = Path::new(env!("CARGO_MANIFEST_DIR")).join("fuzz/seeds");
    let dir = |target: &str| {
        let d = seeds.join(target);
        std::fs::create_dir_all(&d).unwrap();
        d
    };
    let (buffer, resource, font) = (dir("buffer"), dir("resource"), dir("font"));
    for part in [
        "kernel",
        "layout",
        "render",
        "interaction",
        "record",
        "trace",
    ] {
        for (path, case) in cases(part) {
            let mut bytes = Vec::new();
            for batch in case["batches"].as_array().unwrap() {
                bytes.extend(match batch.get("hex") {
                    Some(h) => hex(h.as_str().unwrap()),
                    None => encode(batch),
                });
            }
            let name = path.file_stem().unwrap().to_string_lossy();
            std::fs::write(buffer.join(format!("{part}-{name}.bin")), bytes).unwrap();
        }
    }
    for part in ["reader", "writer", "render"] {
        for entry in std::fs::read_dir(root().join(part)).unwrap() {
            let path = entry.unwrap().path();
            let name = path.file_name().unwrap().to_string_lossy().into_owned();
            let bytes = std::fs::read(&path).unwrap();
            match path.extension().and_then(|x| x.to_str()) {
                Some("bin") => std::fs::write(buffer.join(format!("{part}-{name}")), bytes),
                // the first byte of a `resource` input picks the kind
                Some("png") => std::fs::write(
                    resource.join(format!("{part}-{name}")),
                    [
                        &[u8::try_from(enums::resource_kind::IMAGE).unwrap()],
                        &bytes[..],
                    ]
                    .concat(),
                ),
                _ => Ok(()),
            }
            .unwrap();
        }
    }
    let template = dir("template");
    for entry in std::fs::read_dir(root().join("templates")).unwrap() {
        let path = entry.unwrap().path();
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        std::fs::copy(&path, template.join(name)).unwrap();
    }
    // SVG path data (spec 05.1 `path_data`)
    let path = dir("path");
    for (i, d) in [
        "M2.5 6.2L5 8.5L9.5 3.5",
        "M0 0H10V10H0Z",
        "M1 1C2 0 4 0 5 1S8 2 9 1Q10 0 11 1T13 1",
        "M0 0A5 5 0 1 1 10 0a3 4 30 0 0 -2 2z",
    ]
    .iter()
    .enumerate()
    {
        std::fs::write(path.join(format!("path-{i}.txt")), d).unwrap();
    }
    // style files go through `resource` with the kind `style` in front (spec 22.1)
    let style_kind = [u8::try_from(enums::resource_kind::STYLE).unwrap()];
    let bundled = Path::new(env!("CARGO_MANIFEST_DIR")).join("../styles/strata-standard/style.kdl");
    let styles = std::fs::read_dir(root().join("styles"))
        .unwrap()
        .map(|e| e.unwrap().path())
        .chain([bundled]);
    for path in styles {
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        let bytes = std::fs::read(&path).unwrap();
        std::fs::write(
            resource.join(format!("style-{name}")),
            [&style_kind[..], &bytes[..]].concat(),
        )
        .unwrap();
    }
    let noto = Path::new(env!("CARGO_MANIFEST_DIR")).join("fonts/NotoSans-Regular.ttf");
    std::fs::copy(noto, font.join("noto-sans.ttf")).unwrap();
}

// --- Agent endpoint --------------------------------------------------------------------------

/// Names the case `agent_session` plays; set only for the child process of `agent`.
const AGENT_CASE: &str = "STRATA_CONFORMANCE_AGENT_CASE";

/// The app ID of the agent sessions; the endpoint's address is built from it (spec 18.7).
const AGENT_APP_ID: &str = "dev.strata.conformance.agent";

/// spec 18.7: each case of `conformance/agent` is played in a child process of this test
/// binary, so the endpoint's address (app ID and process ID) belongs to that session alone and
/// `XDG_RUNTIME_DIR` can point at a private directory on Linux. The child sets `agent_access`
/// through the case's batches, connects to the real socket or named pipe, sends the case's
/// JSON-RPC lines while it runs frames and checks the answers and the events.
#[test]
fn agent() {
    let cases = cases("agent");
    assert!(!cases.is_empty());
    let exe = std::env::current_exe().unwrap();
    for (path, case) in cases {
        let id = case["id"].as_str().unwrap();
        assert!(
            case["spec"].is_string(),
            "{id}: every test names its spec section (spec 27.1)"
        );
        let stem = path.file_stem().unwrap().to_string_lossy().into_owned();
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        // short: a Unix socket path has a length limit
        let runtime = std::env::temp_dir().join(format!("sca-{}-{nanos}", std::process::id()));
        std::fs::create_dir_all(&runtime).unwrap();
        let mut command = std::process::Command::new(&exe);
        command
            .args(["agent_session", "--exact", "--ignored", "--test-threads=1"])
            .env(AGENT_CASE, &path);
        if cfg!(all(unix, not(target_os = "macos"))) {
            command.env("XDG_RUNTIME_DIR", &runtime);
        }
        let child = command.output().unwrap();
        let _ = std::fs::remove_dir_all(&runtime);
        let stdout = String::from_utf8_lossy(&child.stdout);
        assert!(
            child.status.success(),
            "{id} ({stem}): the agent session failed: {stdout}{}",
            String::from_utf8_lossy(&child.stderr)
        );
        // the filtered run of an ignored test that found nothing would pass as well
        assert!(
            stdout.contains("1 passed"),
            "{id}: no agent session ran: {stdout}"
        );
    }
}

/// The address of this process's endpoint for [`AGENT_APP_ID`] (spec 18.7 transport).
fn agent_address() -> PathBuf {
    let name = format!("{AGENT_APP_ID}-{}", std::process::id());
    if cfg!(windows) {
        return PathBuf::from(format!(r"\\.\pipe\strata-{name}"));
    }
    let base = if cfg!(target_os = "macos") {
        PathBuf::from(std::env::var_os("HOME").unwrap()).join("Library/Caches")
    } else {
        PathBuf::from(std::env::var_os("XDG_RUNTIME_DIR").unwrap())
    };
    base.join("strata").join(format!("{name}.sock"))
}

#[cfg(windows)]
type AgentStream = std::fs::File;
#[cfg(unix)]
type AgentStream = std::os::unix::net::UnixStream;

#[cfg(windows)]
fn agent_connect(address: &Path) -> std::io::Result<AgentStream> {
    std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(address)
}

#[cfg(unix)]
fn agent_connect(address: &Path) -> std::io::Result<AgentStream> {
    std::os::unix::net::UnixStream::connect(address)
}

/// Runs one frame and keeps its events.
fn agent_frame(ctx: &Context, events: &mut Vec<Event>) {
    let mut out = vec![0u8; 1 << 20];
    let r = ctx.frame(0, &mut out).unwrap();
    events.extend(decode(&out[..r.written]));
}

/// The session `agent` runs: the case named by [`AGENT_CASE`] against the real endpoint.
#[test]
#[ignore = "the child process of `agent`, which gives it its own endpoint address"]
fn agent_session() {
    use std::io::{BufRead, Write};
    use std::sync::mpsc;
    use std::time::{Duration, Instant};

    let Ok(path) = std::env::var(AGENT_CASE) else {
        return;
    };
    let case: Json = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    let id = case["id"].as_str().unwrap();
    let ctx = Context::new(&Config {
        app_id: AGENT_APP_ID.into(),
        ..config()
    })
    .unwrap();
    let mut out = vec![0u8; 1 << 20];
    let startup = ctx.frame(0, &mut out).unwrap();
    assert_eq!(startup.events, 2, "{id}: CAPABILITIES and SYSTEM_SETTINGS");
    let mut events = play(&ctx, id, &case);

    // the endpoint opens in a frame that sees `agent_access true`
    let address = agent_address();
    let deadline = Instant::now() + Duration::from_secs(10);
    let stream = loop {
        agent_frame(&ctx, &mut events);
        match agent_connect(&address) {
            Ok(stream) => break stream,
            Err(e) if Instant::now() > deadline => panic!("{id}: no endpoint at {address:?}: {e}"),
            Err(_) => std::thread::sleep(Duration::from_millis(20)),
        }
    };
    // one request, then its answer if one is due: a pipe without overlapped I/O holds a write
    // behind a pending read, so the client never does both at once
    let (requests, todo) = mpsc::channel::<(String, bool)>();
    let (answered, answers) = mpsc::channel::<String>();
    let client = std::thread::spawn(move || {
        let mut stream = std::io::BufReader::new(stream);
        while let Ok((line, wait)) = todo.recv() {
            stream.get_mut().write_all(line.as_bytes()).unwrap();
            stream.get_mut().flush().unwrap();
            if wait {
                let mut answer = String::new();
                stream.read_line(&mut answer).unwrap();
                let _ = answered.send(answer);
            }
        }
    });

    for (i, call) in case["calls"].as_array().unwrap().iter().enumerate() {
        let request = &call["request"];
        let line = match request {
            Json::String(raw) => raw.clone(),
            other => serde_json::to_string(other).unwrap(),
        };
        let wait = !call["silent"].as_bool().unwrap_or(false);
        requests.send((format!("{line}\n"), wait)).unwrap();
        if !wait {
            // a notification: no answer; the next call's answer would show a stray one
            for _ in 0..5 {
                agent_frame(&ctx, &mut events);
            }
            continue;
        }
        let deadline = Instant::now() + Duration::from_secs(10);
        let answer = loop {
            // the app keeps running its frames, which answer the endpoint
            agent_frame(&ctx, &mut events);
            if let Ok(answer) = answers.recv_timeout(Duration::from_millis(10)) {
                break answer;
            }
            assert!(Instant::now() < deadline, "{id}: call {i}: no answer");
        };
        let answer: Json = serde_json::from_str(&answer)
            .unwrap_or_else(|e| panic!("{id}: call {i}: answer {answer:?} is no JSON: {e}"));
        assert_eq!(answer["jsonrpc"], "2.0", "{id}: call {i}: {answer}");
        assert_eq!(
            answer["id"],
            request.get("id").cloned().unwrap_or(Json::Null),
            "{id}: call {i}: {answer}"
        );
        if let Some(code) = call.get("error") {
            assert_eq!(&answer["error"]["code"], code, "{id}: call {i}: {answer}");
        }
        if let Some(result) = call.get("result") {
            assert_eq!(&answer["result"], result, "{id}: call {i}: {answer}");
        }
        // JSON pointers into the result and the values they must have
        for (pointer, want) in call["match"].as_object().into_iter().flatten() {
            assert_eq!(
                answer["result"].pointer(pointer),
                Some(want),
                "{id}: call {i}: {pointer} in {answer}"
            );
        }
        for absent in call["absent"].as_array().into_iter().flatten() {
            let text = absent.as_str().unwrap();
            assert!(
                !answer.to_string().contains(text),
                "{id}: call {i}: {text:?} is in {answer}"
            );
        }
    }
    drop(requests);
    // the events the actions caused arrive in the next frames
    for _ in 0..5 {
        agent_frame(&ctx, &mut events);
    }
    check_events(id, &events, &case);
    client.join().unwrap();
    ctx.shutdown().unwrap();
}
