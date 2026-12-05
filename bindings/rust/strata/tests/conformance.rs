//! Conformance runner of the Rust binding (spec 27.1): `writer/` and `reader/` through the
//! generated layer 1.
#![expect(
    clippy::unwrap_used,
    clippy::panic,
    clippy::cast_possible_truncation,
    reason = "a test runner fails loudly on malformed test data"
)]

use std::path::PathBuf;

use serde_json::Value as Json;
use strata_binding::{Batch, BulkError, Value, events, ids, read_events};

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../../conformance")
}

fn cases(part: &str) -> Vec<Json> {
    let mut paths: Vec<PathBuf> = std::fs::read_dir(root().join(part))
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|e| e == "json"))
        .collect();
    paths.sort();
    paths
        .iter()
        .map(|p| serde_json::from_str(&std::fs::read_to_string(p).unwrap()).unwrap())
        .collect()
}

fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    bytes.iter().fold(String::new(), |mut out, b| {
        let _ = write!(out, "{b:02x}");
        out
    })
}

fn u(j: &Json, key: &str) -> u32 {
    j.get(key).map_or(0, |v| v.as_u64().unwrap() as u32)
}

/// Value of an enum given by name, through the generated enum modules.
fn enum_by_name(enum_name: &str, value: &str) -> u32 {
    match (enum_name, value) {
        ("NodeType", "window") => ids::node_type::WINDOW,
        ("NodeType", "box") => ids::node_type::BOX,
        ("NodeType", "text") => ids::node_type::TEXT,
        ("NodeType", "image") => ids::node_type::IMAGE,
        ("WindowAction", "show") => ids::window_action::SHOW,
        ("WindowAction", "hide") => ids::window_action::HIDE,
        ("State", "hover") => ids::state::HOVER,
        ("Unit", "px") => ids::unit::PX,
        ("Unit", "percent") => ids::unit::PERCENT,
        ("FlexDirection", "column") => ids::flex_direction::COLUMN,
        _ => panic!("runner: add {enum_name}.{value}"),
    }
}

fn f(v: &Json) -> f32 {
    v.as_f64().unwrap() as f32
}

fn value<'a>(ty: &str, v: &'a Json, list: &'a mut Vec<u8>) -> Value<'a> {
    let arr = |n: usize| -> Vec<f32> { v.as_array().unwrap().iter().take(n).map(f).collect() };
    match ty.split(':').next().unwrap() {
        "f32" => Value::F32(f(v)),
        "i32" => Value::I32(v.as_i64().unwrap() as i32),
        "bool" => Value::Bool(v.as_bool().unwrap()),
        "u32" | "node" | "resource" => Value::U32(v.as_u64().unwrap() as u32),
        "color" | "vec4" | "rect" => {
            let a = arr(4);
            Value::F32x4([a[0], a[1], a[2], a[3]])
        }
        "vec2" => {
            let a = arr(2);
            Value::F32x2([a[0], a[1]])
        }
        // a number in px, or {"value": number, "unit": name}
        "length" => match v.get("unit") {
            Some(unit) => {
                Value::Length(f(&v["value"]), enum_by_name("Unit", unit.as_str().unwrap()))
            }
            None => Value::Length(f(v), ids::unit::PX),
        },
        "gridline" => {
            let g: Vec<i64> = v
                .as_array()
                .unwrap()
                .iter()
                .map(|x| x.as_i64().unwrap())
                .collect();
            Value::Grid(g[0] as i32, g[1] as i32, u32::try_from(g[2]).unwrap())
        }
        "enum" => Value::U32(enum_by_name(
            ty.trim_start_matches("enum:"),
            v.as_str().unwrap(),
        )),
        "string" => Value::Text(v.as_str().unwrap()),
        "data" if ty == "data:StringList" => {
            *list = strata_binding::string_list(
                v.as_array().unwrap().iter().map(|x| x.as_str().unwrap()),
            );
            Value::Bytes(list)
        }
        other => panic!("runner: add property type {other}"),
    }
}

fn prop(name: &str) -> (u16, &'static str) {
    ids::PROPERTIES
        .iter()
        .find(|(_, n, _)| *n == name)
        .map_or_else(
            || panic!("unknown property {name}"),
            |(id, _, ty)| (*id, *ty),
        )
}

fn state(op: &Json) -> u32 {
    op.get("state")
        .and_then(Json::as_str)
        .map_or(0, |name| enum_by_name("State", name))
}

#[test]
fn writer() {
    for case in cases("writer") {
        let id = case["id"].as_str().unwrap();
        let mut b = Batch::new(u(&case, "batch_id"), u(&case, "flags") as u16);
        for op in case["ops"].as_array().unwrap() {
            let node = u(op, "node");
            match op["op"].as_str().unwrap() {
                "CREATE" => {
                    b.create(node, enum_by_name("NodeType", op["type"].as_str().unwrap()));
                }
                "APPEND" => {
                    b.append(node, u(op, "child"), u(op, "slot"));
                }
                "SET" | "SET_DATA" => {
                    let (pid, ty) = prop(op["prop"].as_str().unwrap());
                    let mut list = Vec::new();
                    let v = value(ty, &op["value"], &mut list);
                    b.set_property(node, pid, v, state(op)).unwrap();
                }
                "SET_BULK" => {
                    let (pid, ty) = prop(op["prop"].as_str().unwrap());
                    let entries = op["entries"].as_array().unwrap();
                    let nodes: Vec<u32> = entries
                        .iter()
                        .map(|e| e[0].as_u64().unwrap() as u32)
                        .collect();
                    if ty == "f32" {
                        let values: Vec<f32> = entries.iter().map(|e| f(&e[1])).collect();
                        b.set_bulk_f32(pid, &nodes, &values, state(op)).unwrap();
                    } else {
                        let values: Vec<[f32; 4]> = entries
                            .iter()
                            .map(|e| {
                                let c: Vec<f32> = e[1].as_array().unwrap().iter().map(f).collect();
                                [c[0], c[1], c[2], c[3]]
                            })
                            .collect();
                        b.set_bulk_f32x4(pid, &nodes, &values, state(op)).unwrap();
                    }
                }
                "WINDOW_ACTION" => {
                    let action = enum_by_name("WindowAction", op["action"].as_str().unwrap());
                    b.window_action(node, action);
                }
                other => panic!("{id}: runner does not know {other}"),
            }
        }
        let want = std::fs::read(
            root()
                .join("writer")
                .join(format!("{}.bin", id.trim_start_matches("writer/"))),
        )
        .unwrap();
        assert_eq!(hex(&b.finish()), hex(&want), "{id}: bytes");
    }
}

#[test]
fn reader() {
    let all: Vec<Json> = cases("reader")
        .into_iter()
        .filter(|c| c.get("buffer").is_some())
        .collect();
    assert!(!all.is_empty());
    for case in all {
        let id = case["id"].as_str().unwrap();
        let buf =
            std::fs::read(root().join("reader").join(case["buffer"].as_str().unwrap())).unwrap();
        let (flags, events) = read_events(&buf).unwrap();
        assert_eq!(u32::from(flags), u(&case, "flags"), "{id}: flags");
        let want = case["events"].as_array().unwrap();
        assert_eq!(events.len(), want.len(), "{id}: number of events");
        for (i, (got, w)) in events.iter().zip(want).enumerate() {
            assert_eq!(got.name(), w["type"].as_str(), "{id}: event {i} type");
            // spec 23.5: the typed event names the same type and carries the same fields
            let typed = events::Event::from_raw(got);
            assert_eq!(typed.name(), w["type"].as_str(), "{id}: event {i} typed");
            let back = typed.to_raw();
            for (form, event) in [("raw", got), ("typed", &back)] {
                for (key, value) in [
                    ("sub", u32::from(event.sub)),
                    ("node", event.node),
                    ("a", event.a),
                    ("b", event.b),
                ] {
                    assert_eq!(value, u(w, key), "{id}: event {i} {form} {key}");
                }
                let v: Vec<u32> = w["v"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|x| x.as_u64().unwrap() as u32)
                    .collect();
                assert_eq!(event.v.to_vec(), v, "{id}: event {i} {form} v");
                assert_eq!(
                    event.data.as_deref().map(hex),
                    w["data"].as_str().map(str::to_owned),
                    "{id}: event {i} {form} data"
                );
            }
        }
    }
}

#[test]
fn malformed_buffers_are_errors() {
    assert!(read_events(b"STRE").is_err());
    for case in cases("reader") {
        for name in case
            .get("rejected")
            .and_then(Json::as_array)
            .into_iter()
            .flatten()
        {
            let name = name.as_str().unwrap();
            let buf = std::fs::read(root().join("reader").join(name)).unwrap();
            assert!(read_events(&buf).is_err(), "{name} must be rejected");
        }
    }
    let mut buf = std::fs::read(root().join("reader/basic.bin")).unwrap();
    // a record count that does not match the data offset
    buf[8] = 200;
    assert!(read_events(&buf).is_err());
    let mut buf = std::fs::read(root().join("reader/basic.bin")).unwrap();
    // a DataRef past the end of the data area
    let at = 32 + 32 + 24;
    buf[at] = 0xff;
    assert!(read_events(&buf).is_err());
}

#[test]
fn bulk_helpers_check_type_and_lengths() {
    let mut b = Batch::new(0, 0);
    let (opacity, _) = prop("opacity");
    let (color, _) = prop("background_color");
    let (width, _) = prop("width");
    assert_eq!(
        b.set_bulk_f32(opacity, &[1, 2], &[0.5], 0).err(),
        Some(BulkError::Lengths)
    );
    assert_eq!(
        b.set_bulk_f32(color, &[1], &[0.5], 0).err(),
        Some(BulkError::WrongType(color))
    );
    assert_eq!(
        b.set_bulk_f32x4(opacity, &[1], &[[0.0; 4]], 0).err(),
        Some(BulkError::WrongType(opacity))
    );
    assert!(
        b.set_bulk_length(width, &[1], &[3.0], ids::unit::PX, 0)
            .is_ok()
    );
}
