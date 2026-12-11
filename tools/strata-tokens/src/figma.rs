//! Figma variables (the JSON of the REST endpoint `GET /v1/files/:key/variables/local`):
//! `meta.variables` by ID with `name`, `resolvedType`, `variableCollectionId`, `scopes` and
//! `valuesByMode`, `meta.variableCollections` by ID with `name`, `modes` and `defaultModeId`.
//! Colors are `{r, g, b, a}` in 0..1; a value may be an alias `{type: "VARIABLE_ALIAS", id}`.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::{Map, Value, json};

/// How deep aliases may chain before the value counts as missing.
const MAX_ALIAS: usize = 16;
/// Most modes a style has (the core's limit, spec 22.1).
const MAX_MODES: usize = 16;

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
    /// Figma's `resolvedType`: `COLOR`, `FLOAT`, `STRING` or `BOOLEAN`.
    pub(crate) kind: String,
    /// Figma's `scopes` (`OPACITY`, `FONT_WEIGHT`, …).
    pub(crate) scopes: Vec<String>,
    /// Mode name to value, in the modes of its collection.
    pub(crate) values: BTreeMap<String, Plain>,
    /// The mode of its collection a single value comes from (the default mode).
    pub(crate) default_mode: Option<String>,
    /// Whether its collection is the one whose modes the style takes.
    pub(crate) in_main: bool,
}

/// One variable to export: token name, Figma `resolvedType`, value per mode name.
pub(crate) type Exported = (String, String, BTreeMap<String, Plain>);

/// What an import found: the modes in order and the variables.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Variables {
    /// Mode names of the chosen collection, in its order.
    pub(crate) modes: Vec<String>,
    /// The variables by name.
    pub(crate) list: Vec<Variable>,
    /// Variables that could not be used, with the reason.
    pub(crate) skipped: Vec<String>,
}

/// A Figma mode name as a Strata mode name: lower case, spaces and dashes as `_`.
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

/// A collection's mode names, by mode ID and in order; an error for empty or equal names
/// and for more modes than a style takes.
fn modes_of(c: &Value, name: &str) -> Result<Vec<(String, String)>, String> {
    let mut out: Vec<(String, String)> = Vec::new();
    for m in c
        .get("modes")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let (Some(id), Some(raw)) = (
            m.get("modeId").and_then(Value::as_str),
            m.get("name").and_then(Value::as_str),
        ) else {
            continue;
        };
        let mode = mode_name(raw);
        if mode.is_empty() {
            return Err(format!("collection {name}: a mode has no name"));
        }
        if out.iter().any(|(_, n)| *n == mode) {
            return Err(format!(
                "collection {name}: two modes are both `{mode}` in style.kdl; rename one in Figma"
            ));
        }
        out.push((id.to_owned(), mode));
    }
    if out.len() > MAX_MODES {
        return Err(format!(
            "collection {name}: {} modes, a style has at most {MAX_MODES}",
            out.len()
        ));
    }
    Ok(out)
}

/// Reads the variables of a Figma export. The style takes the modes of `collection` (by
/// name), else of the collection with several modes and the most variables.
///
/// # Errors
///
/// A message when the JSON has no `meta.variables` or `meta.variableCollections`, the named
/// collection does not exist, or the chosen collection's modes do not fit a style.
pub(crate) fn read(json: &Value, collection: Option<&str>) -> Result<Variables, String> {
    let meta = json.get("meta").unwrap_or(json);
    let variables = meta
        .get("variables")
        .and_then(Value::as_object)
        .ok_or("no meta.variables in the JSON")?;
    let collections = meta
        .get("variableCollections")
        .and_then(Value::as_object)
        .ok_or("no meta.variableCollections in the JSON")?;
    let name_of = |c: &Value| {
        c.get("name")
            .and_then(Value::as_str)
            .unwrap_or("?")
            .to_owned()
    };
    // per collection: mode ID to name, and the default mode's name
    let mut mode_names: BTreeMap<String, String> = BTreeMap::new();
    let mut defaults: BTreeMap<String, String> = BTreeMap::new();
    let mut per_collection: BTreeMap<String, Vec<(String, String)>> = BTreeMap::new();
    for (id, c) in collections {
        let modes = modes_of(c, &name_of(c))?;
        for (mid, mode) in &modes {
            mode_names.insert(mid.clone(), mode.clone());
        }
        if let Some(d) = c.get("defaultModeId").and_then(Value::as_str)
            && let Some(mode) = mode_names.get(d)
        {
            defaults.insert(id.clone(), mode.clone());
        }
        per_collection.insert(id.clone(), modes);
    }
    let count = |id: &str| {
        variables
            .values()
            .filter(|v| v.get("variableCollectionId").and_then(Value::as_str) == Some(id))
            .count()
    };
    let main: Option<String> = match collection {
        Some(wanted) => Some(
            collections
                .iter()
                .find(|(_, c)| name_of(c) == wanted)
                .map(|(id, _)| id.clone())
                .ok_or_else(|| format!("no collection named {wanted}"))?,
        ),
        None => per_collection
            .iter()
            .filter(|(_, m)| m.len() > 1)
            .max_by_key(|(id, _)| (count(id), std::cmp::Reverse((*id).clone())))
            .or_else(|| per_collection.iter().max_by_key(|(id, _)| count(id)))
            .map(|(id, _)| id.clone()),
    };
    let mut out = Variables {
        modes: main
            .as_ref()
            .and_then(|m| per_collection.get(m))
            .map(|m| m.iter().map(|(_, n)| n.clone()).collect())
            .unwrap_or_default(),
        ..Variables::default()
    };
    let mut sorted: Vec<(&String, &Value)> = variables.iter().collect();
    // the main collection's variables first, so they win over a namesake elsewhere
    sorted.sort_by_key(|(id, v)| {
        let in_main = v.get("variableCollectionId").and_then(Value::as_str) == main.as_deref();
        (
            !in_main,
            v.get("name").and_then(Value::as_str).unwrap_or_default(),
            (*id).clone(),
        )
    });
    let mut seen: BTreeSet<String> = BTreeSet::new();
    for (_, v) in sorted {
        let Some(name) = v.get("name").and_then(Value::as_str) else {
            continue;
        };
        if v.get("deletedButReferenced").and_then(Value::as_bool) == Some(true) {
            out.skipped.push(format!("{name}: deleted in Figma"));
            continue;
        }
        let collection_id = v.get("variableCollectionId").and_then(Value::as_str);
        if !seen.insert(name.to_owned()) {
            out.skipped.push(format!(
                "{name}: another collection has a variable of the same name; the first is kept"
            ));
            continue;
        }
        let kind = v
            .get("resolvedType")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned();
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
                Ok(p) => {
                    values.insert(mode.clone(), p);
                }
                Err(why) => out.skipped.push(format!("{name}: in mode {mode}: {why}")),
            }
        }
        if !values.is_empty() {
            out.list.push(Variable {
                name: name.to_owned(),
                kind,
                scopes: v
                    .get("scopes")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                    .filter_map(|s| s.as_str().map(str::to_owned))
                    .collect(),
                values,
                default_mode: collection_id.and_then(|c| defaults.get(c).cloned()),
                in_main: collection_id == main.as_deref(),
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
) -> Result<Plain, String> {
    if raw.get("type").and_then(Value::as_str) != Some("VARIABLE_ALIAS") {
        return plain(raw).ok_or_else(|| "a value of a type style.kdl has no token for".into());
    }
    if depth >= MAX_ALIAS {
        return Err("aliases go in a circle or deeper than 16".into());
    }
    let target_id = raw.get("id").and_then(Value::as_str).unwrap_or_default();
    let target = variables
        .get(target_id)
        .ok_or_else(|| format!("alias to {target_id}, which the export does not contain"))?;
    let by_mode = target
        .get("valuesByMode")
        .and_then(Value::as_object)
        .ok_or("an alias target without values")?;
    let same = by_mode
        .iter()
        .find(|(mid, _)| mode_names.get(*mid).is_some_and(|n| n == mode));
    let next = if let Some((_, v)) = same {
        v
    } else {
        let default = target
            .get("variableCollectionId")
            .and_then(Value::as_str)
            .and_then(|c| defaults.get(c))
            .ok_or("an alias target without a default mode")?;
        by_mode
            .iter()
            .find(|(mid, _)| mode_names.get(*mid) == Some(default))
            .map(|(_, v)| v)
            .ok_or("an alias target without a value in its default mode")?
    };
    resolve(variables, mode_names, defaults, next, mode, depth + 1)
}

/// The Figma variables JSON for `modes` and the tokens, in one collection named `name`
/// (the shape of the GET response, which `import` reads).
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

/// An f32 as the shortest decimal that reads back the same (not its widened f64 digits).
fn short(x: f32) -> Value {
    format!("{x}")
        .parse::<f64>()
        .map_or(Value::Null, |n| json!(n))
}

fn to_json(value: &Plain) -> Value {
    match value {
        Plain::Color(c) => {
            json!({ "r": short(c[0]), "g": short(c[1]), "b": short(c[2]), "a": short(c[3]) })
        }
        Plain::Number(n) => short(*n),
        Plain::Text(s) => json!(s),
    }
}
