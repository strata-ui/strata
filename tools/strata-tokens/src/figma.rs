//! Figma variables (the JSON of the REST endpoint `GET /v1/files/:key/variables/local`):
//! `meta.variables` by ID with `name`, `resolvedType`, `variableCollectionId` and
//! `valuesByMode`, `meta.variableCollections` by ID with `name`, `modes` and `defaultModeId`.
//! Colors are `{r, g, b, a}` in 0..1; a value may be an alias `{type: "VARIABLE_ALIAS", id}`.

use std::collections::BTreeMap;

use serde_json::{Map, Value, json};

/// How deep aliases may chain before the value counts as missing.
const MAX_ALIAS: usize = 16;

/// A token value read from Figma, in one mode.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Plain {
    /// sRGB, straight alpha, 0..1.
    Color([f32; 4]),
    /// A number (lengths in px, durations in ms).
    Number(f32),
    /// A string (easing names).
    Text(String),
}

/// One variable with its value per mode name.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Variable {
    /// Its name with `/` between groups (`bg/surface`).
    pub(crate) name: String,
    /// Mode name to value.
    pub(crate) values: BTreeMap<String, Plain>,
}

/// One variable to export: token name, Figma `resolvedType`, value per mode name.
pub(crate) type Exported = (String, String, BTreeMap<String, Plain>);

/// What an import found: the modes in order and the variables.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Variables {
    /// Mode names of the collection with the most colors, in its order.
    pub(crate) modes: Vec<String>,
    /// The variables by name.
    pub(crate) list: Vec<Variable>,
    /// Variables that could not be used, with the reason.
    pub(crate) skipped: Vec<String>,
}

/// A Figma mode name as a Strata mode name: lower case, spaces as `_`.
fn mode_name(name: &str) -> String {
    name.trim().to_lowercase().replace([' ', '-'], "_")
}

fn number(v: &Value) -> Option<f32> {
    #[expect(clippy::cast_possible_truncation, reason = "token values are f32")]
    v.as_f64().map(|n| n as f32).filter(|n| n.is_finite())
}

fn plain(v: &Value) -> Option<Plain> {
    if let Some(o) = v.as_object()
        && o.contains_key("r")
    {
        let c = |k: &str| o.get(k).and_then(number).map(|x| x.clamp(0.0, 1.0));
        return Some(Plain::Color([
            c("r")?,
            c("g")?,
            c("b")?,
            c("a").unwrap_or(1.0),
        ]));
    }
    if let Some(n) = number(v) {
        return Some(Plain::Number(n));
    }
    v.as_str().map(|s| Plain::Text(s.to_owned()))
}

/// Reads the variables of a Figma export.
///
/// # Errors
///
/// A message when the JSON has no `meta.variables` or `meta.variableCollections`.
pub(crate) fn read(json: &Value) -> Result<Variables, String> {
    let meta = json.get("meta").unwrap_or(json);
    let variables = meta
        .get("variables")
        .and_then(Value::as_object)
        .ok_or("no meta.variables in the JSON")?;
    let collections = meta
        .get("variableCollections")
        .and_then(Value::as_object)
        .ok_or("no meta.variableCollections in the JSON")?;
    // mode ID to name, and each collection's default mode
    let mut mode_names: BTreeMap<String, String> = BTreeMap::new();
    let mut defaults: BTreeMap<String, String> = BTreeMap::new();
    for (id, c) in collections {
        for m in c
            .get("modes")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            if let (Some(mid), Some(name)) = (
                m.get("modeId").and_then(Value::as_str),
                m.get("name").and_then(Value::as_str),
            ) {
                mode_names.insert(mid.to_owned(), mode_name(name));
            }
        }
        if let Some(d) = c.get("defaultModeId").and_then(Value::as_str) {
            defaults.insert(id.clone(), d.to_owned());
        }
    }
    let mut out = Variables::default();
    // the collection with the most colors gives the modes
    let mut colors: BTreeMap<&str, usize> = BTreeMap::new();
    for v in variables.values() {
        if v.get("resolvedType").and_then(Value::as_str) == Some("COLOR")
            && let Some(c) = v.get("variableCollectionId").and_then(Value::as_str)
        {
            *colors.entry(c).or_default() += 1;
        }
    }
    if let Some((main, _)) = colors
        .iter()
        .max_by_key(|(id, n)| (**n, std::cmp::Reverse(**id)))
    {
        out.modes = collections
            .get(*main)
            .and_then(|c| c.get("modes"))
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|m| m.get("name").and_then(Value::as_str).map(mode_name))
            .collect();
    }
    let mut sorted: Vec<(&String, &Value)> = variables.iter().collect();
    sorted.sort_by_key(|(_, v)| v.get("name").and_then(Value::as_str).unwrap_or_default());
    for (_, v) in sorted {
        let Some(name) = v.get("name").and_then(Value::as_str) else {
            continue;
        };
        let mut values = BTreeMap::new();
        for (mid, raw) in v
            .get("valuesByMode")
            .and_then(Value::as_object)
            .into_iter()
            .flatten()
        {
            let Some(mode) = mode_names.get(mid) else {
                continue;
            };
            match resolve(variables, &mode_names, &defaults, raw, mode, 0) {
                Some(p) => {
                    values.insert(mode.clone(), p);
                }
                None => out.skipped.push(format!("{name}: no value in mode {mode}")),
            }
        }
        if !values.is_empty() {
            out.list.push(Variable {
                name: name.to_owned(),
                values,
            });
        }
    }
    Ok(out)
}

/// A value, following aliases to the same mode name (else the target's default mode).
fn resolve(
    variables: &Map<String, Value>,
    mode_names: &BTreeMap<String, String>,
    defaults: &BTreeMap<String, String>,
    raw: &Value,
    mode: &str,
    depth: usize,
) -> Option<Plain> {
    if raw.get("type").and_then(Value::as_str) != Some("VARIABLE_ALIAS") {
        return plain(raw);
    }
    if depth >= MAX_ALIAS {
        return None;
    }
    let target = variables.get(raw.get("id")?.as_str()?)?;
    let by_mode = target.get("valuesByMode")?.as_object()?;
    let same = by_mode
        .iter()
        .find(|(mid, _)| mode_names.get(*mid).is_some_and(|n| n == mode));
    let next = if let Some((_, v)) = same {
        v
    } else {
        let collection = target.get("variableCollectionId")?.as_str()?;
        by_mode.get(defaults.get(collection)?)?
    };
    resolve(variables, mode_names, defaults, next, mode, depth + 1)
}

/// The Figma variables JSON for `modes` and the tokens, in one collection named `name`.
#[must_use]
pub(crate) fn write(name: &str, modes: &[String], variables: &[Exported]) -> Value {
    let mode_id = |i: usize| format!("strata:mode:{i}");
    let collection = "strata:collection";
    let mut vars = Map::new();
    for (i, (token, kind, values)) in variables.iter().enumerate() {
        let mut by_mode = Map::new();
        for (m, mode) in modes.iter().enumerate() {
            if let Some(v) = values.get(mode) {
                by_mode.insert(mode_id(m), to_json(v));
            }
        }
        vars.insert(
            format!("strata:var:{i}"),
            json!({
                "id": format!("strata:var:{i}"),
                "name": token,
                "resolvedType": kind,
                "variableCollectionId": collection,
                "valuesByMode": by_mode,
            }),
        );
    }
    let modes: Vec<Value> = modes
        .iter()
        .enumerate()
        .map(|(i, m)| json!({ "modeId": mode_id(i), "name": m }))
        .collect();
    json!({
        "status": 200,
        "error": false,
        "meta": {
            "variableCollections": {
                collection: {
                    "id": collection,
                    "name": name,
                    "modes": modes,
                    "defaultModeId": mode_id(0),
                }
            },
            "variables": vars,
        }
    })
}

fn to_json(value: &Plain) -> Value {
    match value {
        Plain::Color(c) => json!({ "r": c[0], "g": c[1], "b": c[2], "a": c[3] }),
        Plain::Number(n) => json!(n),
        Plain::Text(s) => json!(s),
    }
}
