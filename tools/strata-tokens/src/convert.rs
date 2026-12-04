//! Between Figma variables and the tokens of `style.kdl` (spec 22.4): colors per mode,
//! lengths in px, durations in ms and easing names. Typography and shadows have no Figma
//! variable type; they are left out with a note.

use std::collections::BTreeMap;
use std::fmt::Write as _;

use strata::resource::style::{Style, Token};

use crate::figma::{Exported, Plain, Variables};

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

/// A KDL string literal.
fn quote(s: &str) -> String {
    let mut out = String::from("\"");
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            c if c.is_control() => {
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

/// What an import was told about the style it writes.
pub(crate) struct Header<'a> {
    /// `style "<id>"`.
    pub(crate) id: &'a str,
    /// `name`.
    pub(crate) name: &'a str,
    /// `extends`, empty for none.
    pub(crate) extends: &'a str,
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
    let first = |v: &BTreeMap<String, Plain>| {
        vars.modes
            .iter()
            .find_map(|m| v.get(m))
            .or_else(|| v.values().next())
            .cloned()
    };
    for var in &vars.list {
        let name = quote(&var.name);
        let colors: Vec<(&String, [f32; 4])> = var
            .values
            .iter()
            .filter_map(|(m, p)| match p {
                Plain::Color(c) => Some((m, *c)),
                _ => None,
            })
            .collect();
        if !colors.is_empty() {
            let in_modes: Vec<(&String, [f32; 4])> = vars
                .modes
                .iter()
                .filter_map(|mode| {
                    colors
                        .iter()
                        .find(|(m, _)| *m == mode)
                        .map(|(m, c)| (*m, *c))
                })
                .collect();
            if in_modes.is_empty() {
                // a variable of another collection (one value, `Value` mode): for every mode
                let _ = writeln!(out, "    color {name} {}", quote(&hex(colors[0].1)));
            } else {
                let mut line = format!("    color {name}");
                for (mode, c) in in_modes {
                    let _ = write!(line, " {mode}={}", quote(&hex(c)));
                }
                let _ = writeln!(out, "{line}");
            }
            continue;
        }
        let distinct = var
            .values
            .values()
            .collect::<Vec<_>>()
            .windows(2)
            .any(|w| w[0] != w[1]);
        if distinct {
            notes.push(format!(
                "{}: differs per mode; style.kdl has one value for non-colors, the first mode's is kept",
                var.name
            ));
        }
        match first(&var.values) {
            Some(Plain::Number(n)) if var.name.starts_with("duration/") => {
                let _ = writeln!(out, "    duration {name} {}", num(n));
            }
            Some(Plain::Number(n)) => {
                let _ = writeln!(out, "    length {name} {}", quote(&format!("{}px", num(n))));
            }
            Some(Plain::Text(t)) if var.name.starts_with("easing/") => {
                let _ = writeln!(out, "    easing {name} {}", quote(&t));
            }
            _ => notes.push(format!("{}: no token kind fits this variable", var.name)),
        }
    }
    out.push_str("}\n");
    out
}

/// The tokens of a style as Figma variables: name, resolved type and value per mode.
#[must_use]
pub(crate) fn from_style(style: &Style, notes: &mut Vec<String>) -> (Vec<String>, Vec<Exported>) {
    let modes: Vec<String> = if style.modes.is_empty() {
        vec!["default".to_owned()]
    } else {
        style.modes.clone()
    };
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
                        let mode = if style.modes.is_empty() {
                            ""
                        } else {
                            m.as_str()
                        };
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

    #[test]
    fn the_standard_style_goes_to_figma_and_back() {
        let bytes = include_bytes!("../../../styles/strata-standard/style.kdl");
        let style = strata::resource::style::parse(bytes).unwrap_or_default();
        let mut notes = Vec::new();
        let (modes, vars) = from_style(&style, &mut notes);
        let json = crate::figma::write("Strata Standard", &modes, &vars);
        let read = crate::figma::read(&json).unwrap_or_default();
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
        let vars = crate::figma::read(&json).unwrap_or_default();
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
            text.contains("color \"accent/default\" light=\"#4D4DE6\" dark=\"#FFFFFF80\""),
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
