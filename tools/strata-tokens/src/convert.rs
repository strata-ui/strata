//! Between Figma variables and the tokens of `style.kdl` (spec 22.4): colors per mode,
//! lengths in px, durations in ms and easing names. Typography and shadows have no Figma
//! variable type; they are left out with a note.

use std::collections::BTreeMap;
use std::fmt::Write as _;

use strata::resource::style::{Style, Token};

use crate::figma::{Exported, Plain, Variable, Variables};

/// `#RRGGBB`, or `#RRGGBBAA` when not opaque.
fn hex(c: [f32; 4]) -> String {
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "clamped to 0..255 first"
    )]
    let b = c.map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u8);
    if b[3] == 255 {
        format!("#{:02X}{:02X}{:02X}", b[0], b[1], b[2])
    } else {
        format!("#{:02X}{:02X}{:02X}{:02X}", b[0], b[1], b[2], b[3])
    }
}

/// A KDL string literal; every line break the KDL parser knows is escaped.
fn quote(s: &str) -> String {
    let mut out = String::from("\"");
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            c if c.is_control() || matches!(c, '\u{2028}' | '\u{2029}') => {
                let _ = write!(out, "\\u{{{:x}}}", u32::from(c));
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// A number as KDL writes it (no trailing `.0` noise).
fn num(n: f32) -> String {
    let s = format!("{n}");
    s.strip_suffix(".0").map_or(s.clone(), str::to_owned)
}

/// The longest duration a token keeps: one hour.
const MAX_DURATION_MS: f32 = 3_600_000.0;

/// What an import was told about the style it writes.
pub(crate) struct Header<'a> {
    /// `style "<id>"`.
    pub(crate) id: &'a str,
    /// `name`.
    pub(crate) name: &'a str,
    /// `extends`, empty for none.
    pub(crate) extends: &'a str,
}

/// A variable's single value: its default mode's, else the first of the style's modes.
fn single<'v>(var: &'v Variable, modes: &[String]) -> Option<&'v Plain> {
    var.default_mode
        .as_ref()
        .and_then(|m| var.values.get(m))
        .or_else(|| modes.iter().find_map(|m| var.values.get(m)))
        .or_else(|| var.values.values().next())
}

/// The token line of one variable, or `None` with a note.
fn token_line(var: &Variable, modes: &[String], notes: &mut Vec<String>) -> Option<String> {
    let name = quote(&var.name);
    if var.kind == "COLOR" {
        let per_mode: Vec<(&String, [f32; 4])> = modes
            .iter()
            .filter_map(|m| match var.values.get(m) {
                Some(Plain::Color(c)) => Some((m, *c)),
                _ => None,
            })
            .collect();
        if var.in_main && !per_mode.is_empty() {
            let mut line = format!("    color {name}");
            for (mode, c) in per_mode {
                let _ = write!(line, " {}={}", quote(mode), quote(&hex(c)));
            }
            return Some(line);
        }
        let Some(Plain::Color(c)) = single(var, modes) else {
            notes.push(format!("{}: no color value", var.name));
            return None;
        };
        if var.values.len() > 1 {
            notes.push(format!(
                "{}: its collection has other modes than the style; its default mode's value \
                 counts for every mode",
                var.name
            ));
        }
        return Some(format!("    color {name} {}", quote(&hex(*c))));
    }
    let distinct = var
        .values
        .values()
        .collect::<Vec<_>>()
        .windows(2)
        .any(|w| w[0] != w[1]);
    if distinct {
        notes.push(format!(
            "{}: differs per mode; style.kdl has one value for non-colors, the default mode's is kept",
            var.name
        ));
    }
    let unfitting = ["OPACITY", "FONT_WEIGHT", "LINE_HEIGHT"];
    match (var.kind.as_str(), single(var, modes)) {
        ("FLOAT", _) if var.scopes.iter().any(|s| unfitting.contains(&s.as_str())) => {
            notes.push(format!(
                "{}: a number for {} has no token kind in style.kdl",
                var.name,
                var.scopes.join(", ")
            ));
            None
        }
        ("FLOAT", Some(Plain::Number(n))) if var.name.starts_with("duration/") => {
            if (0.0..=MAX_DURATION_MS).contains(n) {
                Some(format!("    duration {name} {}", num(*n)))
            } else {
                notes.push(format!(
                    "{}: a duration of {n} ms is out of range",
                    var.name
                ));
                None
            }
        }
        ("FLOAT", Some(Plain::Number(n))) => Some(format!(
            "    length {name} {}",
            quote(&format!("{}px", num(*n)))
        )),
        ("STRING", Some(Plain::Text(t))) if var.name.starts_with("easing/") => {
            Some(format!("    easing {name} {}", quote(t)))
        }
        (kind, _) => {
            notes.push(format!(
                "{}: no token kind fits a {kind} variable here",
                var.name
            ));
            None
        }
    }
}

/// A `style.kdl` with the variables as tokens; `notes` gets what could not be carried over.
#[must_use]
pub(crate) fn to_style(vars: &Variables, header: &Header<'_>, notes: &mut Vec<String>) -> String {
    notes.extend(vars.skipped.iter().cloned());
    let mut out = String::from("strata-style version=1\n\n");
    let _ = writeln!(out, "style {} {{", quote(header.id));
    let _ = writeln!(out, "    name {}", quote(header.name));
    let _ = writeln!(out, "    version \"1.0.0\"");
    let _ = writeln!(out, "    extends {}", quote(header.extends));
    if !vars.modes.is_empty() {
        let modes: Vec<String> = vars.modes.iter().map(|m| quote(m)).collect();
        let _ = writeln!(out, "    modes {}", modes.join(" "));
    }
    out.push_str("}\n\ntokens {\n");
    for var in &vars.list {
        if let Some(line) = token_line(var, &vars.modes, notes) {
            out.push_str(&line);
            out.push('\n');
        }
    }
    out.push_str("}\n");
    out
}

/// The tokens of a style as Figma variables: name, resolved type and value per mode.
#[must_use]
pub(crate) fn from_style(style: &Style, notes: &mut Vec<String>) -> (Vec<String>, Vec<Exported>) {
    // a style without `modes` (a variant over its base) names its modes in its colors
    let mut modes: Vec<String> = style.modes.clone();
    if modes.is_empty() {
        for token in style.tokens.values() {
            if let Token::Color {
                modes: per_mode, ..
            } = token
            {
                for (m, _) in per_mode {
                    if !modes.contains(m) {
                        modes.push(m.clone());
                    }
                }
            }
        }
    }
    if modes.is_empty() {
        modes.push("default".to_owned());
    }
    let mut out = Vec::new();
    let every = |v: Plain| -> BTreeMap<String, Plain> {
        modes.iter().map(|m| (m.clone(), v.clone())).collect()
    };
    for (name, token) in &style.tokens {
        match token {
            Token::Color { .. } => {
                let values = modes
                    .iter()
                    .filter_map(|m| {
                        let mode = if m == "default" { "" } else { m.as_str() };
                        Some((m.clone(), Plain::Color(style.color(name, mode)?)))
                    })
                    .collect();
                out.push((name.clone(), "COLOR".to_owned(), values));
            }
            // px only: other units have no Figma counterpart
            Token::Length(w) if w[1] == 0 => {
                let px = f32::from_bits(w[0]);
                out.push((name.clone(), "FLOAT".to_owned(), every(Plain::Number(px))));
            }
            Token::Duration(ms) => {
                out.push((name.clone(), "FLOAT".to_owned(), every(Plain::Number(*ms))));
            }
            Token::Easing(e) => {
                out.push((
                    name.clone(),
                    "STRING".to_owned(),
                    every(Plain::Text(e.clone())),
                ));
            }
            Token::Length(_) => notes.push(format!("{name}: only px lengths become variables")),
            Token::Typography(_) | Token::Shadow(_) => {
                notes.push(format!(
                    "{name}: Figma variables have no type for this token"
                ));
            }
        }
    }
    (modes, out)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A two-collection export with the given Theme mode names.
    fn themed(light: &str, dark: &str) -> serde_json::Value {
        serde_json::json!({"meta": {
            "variableCollections": {
                "p": {"name": "Primitives", "modes": [{"modeId": "v", "name": "Value"}], "defaultModeId": "v"},
                "t": {"name": "Theme", "modes": [{"modeId": "l", "name": light}, {"modeId": "d", "name": dark}], "defaultModeId": "l"}
            },
            "variables": {
                "a": {"name": "white", "resolvedType": "COLOR", "variableCollectionId": "p", "valuesByMode": {"v": {"r": 1, "g": 1, "b": 1, "a": 1}}},
                "b": {"name": "black", "resolvedType": "COLOR", "variableCollectionId": "p", "valuesByMode": {"v": {"r": 0, "g": 0, "b": 0, "a": 1}}},
                "c": {"name": "gray", "resolvedType": "COLOR", "variableCollectionId": "p", "valuesByMode": {"v": {"r": 0.5, "g": 0.5, "b": 0.5, "a": 1}}},
                "d": {"name": "bg/canvas", "resolvedType": "COLOR", "variableCollectionId": "t", "valuesByMode": {
                    "l": {"type": "VARIABLE_ALIAS", "id": "a"}, "d": {"type": "VARIABLE_ALIAS", "id": "b"}}},
                "e": {"name": "old", "resolvedType": "COLOR", "variableCollectionId": "t", "deletedButReferenced": true,
                    "valuesByMode": {"l": {"r": 1, "g": 0, "b": 0, "a": 1}}},
                "f": {"name": "opacity/disabled", "resolvedType": "FLOAT", "variableCollectionId": "t", "scopes": ["OPACITY"],
                    "valuesByMode": {"l": 0.4, "d": 0.4}},
                "g": {"name": "duration/slow", "resolvedType": "FLOAT", "variableCollectionId": "t", "valuesByMode": {"l": -5, "d": -5}}
            }
        }})
    }

    #[test]
    fn variants_export_their_modes_and_names_stay_on_one_line() {
        let variant = br##"strata-style version=1
style "v" {
    extends "strata-standard"
}
tokens {
    color "accent/default" light="#112233" dark="#AABBCC"
}
"##;
        let style = strata::resource::style::parse(variant).unwrap_or_default();
        let mut notes = Vec::new();
        let (modes, vars) = from_style(&style, &mut notes);
        assert_eq!(modes, ["light", "dark"]);
        let dark = vars.first().and_then(|v| v.2.get("dark")).map(|p| match p {
            Plain::Color(c) => hex(*c),
            _ => String::new(),
        });
        assert_eq!(dark.as_deref(), Some("#AABBCC"));
        assert_eq!(quote("a\u{2028}b"), "\"a\\u{2028}b\"");
    }

    #[test]
    fn the_theme_collection_gives_the_modes_and_odd_names_stay_valid() {
        let mut notes = Vec::new();
        let header = Header {
            id: "t",
            name: "T",
            extends: "",
        };
        // the multi-mode collection wins over the one with more colors; odd names are quoted
        let vars = crate::figma::read(&themed("Dark (v2)", "2024"), None).unwrap_or_default();
        assert_eq!(vars.modes, ["dark_(v2)", "2024"]);
        let text = to_style(&vars, &header, &mut notes);
        let parsed = strata::resource::style::parse(text.as_bytes());
        let Ok(parsed) = parsed else {
            panic!(
                "{parsed:?}
{text}"
            )
        };
        assert_eq!(
            parsed.color("bg/canvas", "2024"),
            Some([0.0, 0.0, 0.0, 1.0])
        );
        // deleted variables, opacities and negative durations are left out, with notes
        assert!(
            !text.contains("old") && !text.contains("opacity") && !text.contains("duration"),
            "{text}"
        );
        for name in ["old", "opacity/disabled", "duration/slow"] {
            assert!(
                notes.iter().any(|n| n.starts_with(name)),
                "{name}: {notes:?}"
            );
        }
        // two modes with one name in style.kdl, or an unknown collection, are errors
        assert!(crate::figma::read(&themed("High Contrast", "high-contrast"), None).is_err());
        assert!(crate::figma::read(&themed("Light", "Dark"), Some("Nope")).is_err());
        // naming the collection picks it
        let primitives =
            crate::figma::read(&themed("Light", "Dark"), Some("Primitives")).unwrap_or_default();
        assert_eq!(primitives.modes, ["value"]);
    }

    #[test]
    fn the_standard_style_goes_to_figma_and_back() {
        let bytes = include_bytes!("../../../styles/strata-standard/style.kdl");
        let style = strata::resource::style::parse(bytes).unwrap_or_default();
        let mut notes = Vec::new();
        let (modes, vars) = from_style(&style, &mut notes);
        let json = crate::figma::write("Strata Standard", &modes, &vars);
        let read = crate::figma::read(&json, None).unwrap_or_default();
        assert_eq!(read.modes, style.modes);
        let text = to_style(
            &read,
            &Header {
                id: "strata-standard",
                name: "Strata Standard",
                extends: "",
            },
            &mut notes,
        );
        let again = strata::resource::style::parse(text.as_bytes());
        let Ok(again) = again else {
            panic!("{again:?}\n{text}");
        };
        // every color, length, duration and easing comes back the same
        for (name, token) in &style.tokens {
            match token {
                Token::Color { .. } => {
                    for m in &style.modes {
                        let a = style.color(name, m).map(hex);
                        let b = again.color(name, m).map(hex);
                        assert_eq!(a, b, "{name} in {m}");
                    }
                }
                Token::Typography(_) | Token::Shadow(_) => {
                    assert!(!again.tokens.contains_key(name), "{name}");
                }
                other => assert_eq!(again.tokens.get(name), Some(other), "{name}"),
            }
        }
        // typography and shadows are named in the notes
        assert!(notes.iter().any(|n| n.starts_with("type/body")));
        assert!(notes.iter().any(|n| n.starts_with("shadow/md")));
    }

    #[test]
    fn aliases_and_figma_mode_names_resolve() {
        let json = serde_json::json!({
            "meta": {
                "variableCollections": {
                    "c1": {
                        "name": "Primitives",
                        "modes": [{"modeId": "m1", "name": "Value"}],
                        "defaultModeId": "m1"
                    },
                    "c2": {
                        "name": "Theme",
                        "modes": [
                            {"modeId": "l", "name": "Light"},
                            {"modeId": "d", "name": "Dark"}
                        ],
                        "defaultModeId": "l"
                    }
                },
                "variables": {
                    "v1": {"name": "indigo/500", "resolvedType": "COLOR",
                           "variableCollectionId": "c1",
                           "valuesByMode": {"m1": {"r": 0.3, "g": 0.3, "b": 0.9, "a": 1}}},
                    "v2": {"name": "accent/default", "resolvedType": "COLOR",
                           "variableCollectionId": "c2",
                           "valuesByMode": {
                               "l": {"type": "VARIABLE_ALIAS", "id": "v1"},
                               "d": {"r": 1, "g": 1, "b": 1, "a": 0.5}}},
                    "v3": {"name": "accent/hover", "resolvedType": "COLOR",
                           "variableCollectionId": "c2",
                           "valuesByMode": {"l": {"type": "VARIABLE_ALIAS", "id": "v3"},
                                            "d": {"r": 0, "g": 0, "b": 0, "a": 1}}},
                    "v4": {"name": "spacing/md", "resolvedType": "FLOAT",
                           "variableCollectionId": "c2",
                           "valuesByMode": {"l": 12, "d": 12}}
                }
            }
        });
        let vars = crate::figma::read(&json, None).unwrap_or_default();
        assert_eq!(vars.modes, ["light", "dark"]);
        let mut notes = Vec::new();
        let text = to_style(
            &vars,
            &Header {
                id: "mine",
                name: "Mine",
                extends: "",
            },
            &mut notes,
        );
        assert!(
            text.contains("color \"accent/default\" \"light\"=\"#4D4DE6\" \"dark\"=\"#FFFFFF80\""),
            "{text}"
        );
        assert!(text.contains("length \"spacing/md\" \"12px\""), "{text}");
        // a cycle of aliases is no value, and says so
        assert!(
            notes.iter().any(|n| n.starts_with("accent/hover")),
            "{notes:?}"
        );
        assert!(
            strata::resource::style::parse(text.as_bytes()).is_ok(),
            "{text}"
        );
    }
}
