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
use strata_binding::{Batch, Value, ids, read_events};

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
        _ => panic!("runner: add {enum_name}.{value}"),
    }
}

fn f(v: &Json) -> f32 {
    v.as_f64().unwrap() as f32
}

fn value<'a>(ty: &str, v: &'a Json) -> Value<'a> {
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
        "length" => Value::Length(f(v), ids::unit::PX),
        "string" => Value::Text(v.as_str().unwrap()),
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
                    b.set_property(node, pid, value(ty, &op["value"]), u(op, "state"))
                        .unwrap();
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
    let all = cases("reader");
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
            for (key, value) in [
                ("sub", u32::from(got.sub)),
                ("node", got.node),
                ("a", got.a),
                ("b", got.b),
            ] {
                assert_eq!(value, u(w, key), "{id}: event {i} {key}");
            }
            let v: Vec<u32> = w["v"]
                .as_array()
                .unwrap()
                .iter()
                .map(|x| x.as_u64().unwrap() as u32)
                .collect();
            assert_eq!(got.v.to_vec(), v, "{id}: event {i} v");
            assert_eq!(
                got.data.as_deref().map(hex),
                w["data"].as_str().map(str::to_owned),
                "{id}: event {i} data"
            );
        }
    }
}

#[test]
fn malformed_buffers_are_errors() {
    assert!(read_events(b"STRE").is_err());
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
