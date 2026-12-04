//! Style metadata and tokens (spec 22.1, 22.4): `style.kdl` parsed into a [`Style`], token
//! values per theme mode and the mode a window gets (spec 22.2).

use std::collections::BTreeMap;

use super::expr::Val;
use super::kdl::{self, Node, Value};
use super::template::{color, length};
use crate::schema::enums::unit;

/// Tokens a style may define at most (rule N6).
pub const MAX_TOKENS: usize = 4096;

/// Modes a style may name at most.
const MAX_MODES: usize = 16;

/// Entries of one `shadow` token at most (the `ShadowList` limit of spec 05.7).
const MAX_SHADOWS: usize = 64;

/// One entry of a shadow token.
#[derive(Clone, Debug, PartialEq)]
pub struct Shadow {
    /// Offset x, offset y, blur, spread in px.
    pub numbers: [f32; 4],
    /// The color, or the name of a color token.
    pub color: Result<[f32; 4], String>,
    /// `inset`: an inner shadow.
    pub inset: bool,
}

/// A typography token (spec 22.4): all font properties at once.
#[derive(Clone, Debug, PartialEq)]
pub struct Typography {
    /// Font families in order of preference.
    pub family: Vec<String>,
    /// Size in px.
    pub size: f32,
    /// Line height as `length` words (spec 04.1).
    pub line_height: [u32; 4],
    /// Weight 1..1000.
    pub weight: f32,
    /// Letter spacing in px.
    pub letter_spacing: f32,
}

/// A token's value.
#[derive(Clone, Debug, PartialEq)]
pub enum Token {
    /// A color per mode; `all` applies to modes without a value of their own.
    Color {
        /// The value for every mode.
        all: Option<[f32; 4]>,
        /// Values per mode.
        modes: Vec<(String, [f32; 4])>,
    },
    /// A length as `length` words.
    Length([u32; 4]),
    /// Font properties.
    Typography(Typography),
    /// `x y blur spread color [inset]` entries separated by commas; colors may be tokens.
    Shadow(Vec<Shadow>),
    /// A duration in ms.
    Duration(f32),
    /// An easing name.
    Easing(String),
}

/// A parsed `style.kdl`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Style {
    /// The style's identifier (`style "strata-standard"`).
    pub id: String,
    /// Display name.
    pub name: String,
    /// Version.
    pub version: String,
    /// The base style's identifier, empty without one.
    pub extends: String,
    /// The theme modes in the style's order.
    pub modes: Vec<String>,
    /// System setting (`light`, `dark`, `more_contrast_light`, `more_contrast_dark`) to mode.
    pub mapping: Vec<(String, String)>,
    /// Accent tokens follow the system accent (spec 22.3).
    pub accent_from_system: bool,
    /// The tokens by name.
    pub tokens: BTreeMap<String, Token>,
}

/// Parses `style.kdl` (spec 22.1).
///
/// # Errors
///
/// A message with the line for KDL errors, a missing header or style block, unknown token
/// kinds, malformed values or too many tokens.
pub fn parse(bytes: &[u8]) -> Result<Style, String> {
    let text = std::str::from_utf8(bytes).map_err(|_| "style.kdl is not UTF-8".to_owned())?;
    let nodes = kdl::parse(text).map_err(|e| format!("{}:{}: {}", e.line, e.col, e.message))?;
    let at = |n: &Node| format!("{}:{}", n.at.0, n.at.1);
    let header = nodes
        .iter()
        .find(|n| n.name == "strata-style")
        .ok_or("style.kdl needs the header `strata-style version=1`")?;
    if header.prop("version").and_then(Value::as_f64) != Some(1.0) {
        return Err(format!("{}: unknown style format version", at(header)));
    }
    let mut style = Style::default();
    let block = nodes
        .iter()
        .find(|n| n.name == "style")
        .ok_or("style.kdl needs a `style` block")?;
    style.id = first_str(block).ok_or_else(|| format!("{}: the style needs an id", at(block)))?;
    for n in &block.children {
        match n.name.as_str() {
            "name" => style.name = first_str(n).unwrap_or_default(),
            "version" => style.version = first_str(n).unwrap_or_default(),
            "extends" => style.extends = first_str(n).unwrap_or_default(),
            "modes" => {
                style.modes = n
                    .args
                    .iter()
                    .filter_map(|v| v.as_str().map(str::to_owned))
                    .collect();
                if style.modes.len() > MAX_MODES {
                    return Err(format!("{}: more than {MAX_MODES} modes", at(n)));
                }
            }
            "system-mapping" => {
                style.mapping = n
                    .props
                    .iter()
                    .filter_map(|(k, v)| Some((k.clone(), v.as_str()?.to_owned())))
                    .collect();
            }
            "accent-from-system" => {
                style.accent_from_system = matches!(n.args.first(), Some(Value::Bool(true)));
            }
            // license, description and later fields are metadata the core does not need
            _ => {}
        }
    }
    for block in nodes.iter().filter(|n| n.name == "tokens") {
        for n in &block.children {
            if style.tokens.len() >= MAX_TOKENS
                && !style.tokens.contains_key(&first_str(n).unwrap_or_default())
            {
                return Err(format!("{}: more than {MAX_TOKENS} tokens", at(n)));
            }
            let name = first_str(n).ok_or_else(|| format!("{}: a token needs a name", at(n)))?;
            let token = token(n, &style.modes).map_err(|m| format!("{}: {name}: {m}", at(n)))?;
            style.tokens.insert(name, token);
        }
    }
    Ok(style)
}

fn first_str(n: &Node) -> Option<String> {
    n.args.first().and_then(Value::as_str).map(str::to_owned)
}

fn second(n: &Node) -> Option<&Value> {
    n.args.get(1)
}

fn rgba(s: &str) -> Result<[f32; 4], String> {
    color(s).map(|w| w.map(f32::from_bits))
}

fn token(n: &Node, modes: &[String]) -> Result<Token, String> {
    let text = || {
        second(n)
            .and_then(Value::as_str)
            .ok_or_else(|| "needs a value".to_owned())
    };
    Ok(match n.name.as_str() {
        "color" => {
            let all = second(n).and_then(Value::as_str).map(rgba).transpose()?;
            let mut per_mode = Vec::new();
            for (k, v) in &n.props {
                if !modes.is_empty() && !modes.contains(k) {
                    return Err(format!("unknown mode `{k}`"));
                }
                let v = v.as_str().ok_or("a color is a string")?;
                per_mode.push((k.clone(), rgba(v)?));
            }
            if all.is_none() && per_mode.is_empty() {
                return Err("needs a value".into());
            }
            Token::Color {
                all,
                modes: per_mode,
            }
        }
        "length" => match second(n) {
            Some(Value::String(s)) => Token::Length(length(s)?),
            Some(v) => {
                let px = v.as_f64().ok_or("needs a length")?;
                Token::Length(length(&format!("{px}px"))?)
            }
            None => return Err("needs a length".into()),
        },
        "typography" => {
            let num = |key: &str, default: f64| -> Result<f32, String> {
                let v = match n.prop(key) {
                    None => default,
                    Some(Value::String(s)) => s
                        .strip_suffix("px")
                        .unwrap_or(s)
                        .trim()
                        .parse()
                        .map_err(|_| format!("`{key}` is no number"))?,
                    Some(v) => v.as_f64().ok_or_else(|| format!("`{key}` is no number"))?,
                };
                finite(v)
            };
            let family = n
                .prop("family")
                .and_then(Value::as_str)
                .unwrap_or("system-ui")
                .split(',')
                .map(|f| f.trim().to_owned())
                .filter(|f| !f.is_empty())
                .collect();
            let line_height = match n.prop("line_height") {
                None => [0, unit::AUTO, 0, 0],
                Some(Value::String(s)) => length(s)?,
                Some(v) => length(&format!("{}px", v.as_f64().ok_or("`line_height`")?))?,
            };
            // `line_height` takes auto, px, em and percent (spec 07)
            if !matches!(
                line_height[1],
                unit::AUTO | unit::PX | unit::EM | unit::PERCENT
            ) {
                return Err("`line_height` takes auto, px, em or %".into());
            }
            let size = num("size", 14.0)?;
            let weight = num("weight", 400.0)?;
            if size < 0.0 || !(1.0..=1000.0).contains(&weight) {
                return Err("`size` must not be negative, `weight` lies in 1..1000".into());
            }
            Token::Typography(Typography {
                family,
                size,
                line_height,
                weight,
                letter_spacing: num("letter_spacing", 0.0)?,
            })
        }
        "shadow" => Token::Shadow(shadows(text()?)?),
        "duration" => {
            let ms = finite(
                second(n)
                    .and_then(Value::as_f64)
                    .ok_or("needs a number of ms")?,
            )?;
            if ms < 0.0 {
                return Err("a duration is not negative".into());
            }
            Token::Duration(ms)
        }
        "easing" => Token::Easing(text()?.to_owned()),
        other => return Err(format!("unknown token kind `{other}`")),
    })
}

/// Parses `x y blur spread color [inset]` entries separated by commas.
fn shadows(text: &str) -> Result<Vec<Shadow>, String> {
    let entries: Vec<&str> = text.split(',').map(str::trim).collect();
    if entries.len() > MAX_SHADOWS {
        return Err(format!("more than {MAX_SHADOWS} shadows"));
    }
    let mut out = Vec::with_capacity(entries.len());
    for entry in entries {
        let parts: Vec<&str> = entry.split_whitespace().collect();
        let (inset, parts) = match parts.split_last() {
            Some((&"inset", rest)) => (true, rest),
            _ => (false, parts.as_slice()),
        };
        let [x, y, blur, spread, color] = parts else {
            return Err(format!("`{entry}` is no `x y blur spread color [inset]`"));
        };
        let mut numbers = [0.0f32; 4];
        for (w, p) in numbers.iter_mut().zip([x, y, blur, spread]) {
            let v: f64 = p
                .strip_suffix("px")
                .unwrap_or(p)
                .parse()
                .map_err(|_| format!("`{p}` is no number"))?;
            *w = finite(v)?;
        }
        let color = match color
            .strip_prefix("token(")
            .and_then(|c| c.strip_suffix(')'))
        {
            Some(t) => Err(t.to_owned()),
            None => Ok(rgba(color)?),
        };
        out.push(Shadow {
            numbers,
            color,
            inset,
        });
    }
    Ok(out)
}

#[expect(clippy::cast_possible_truncation, reason = "token values are f32")]
fn finite(v: f64) -> Result<f32, String> {
    let f = v as f32;
    if f.is_finite() {
        Ok(f)
    } else {
        Err("the number is not finite".into())
    }
}

impl Style {
    /// This style on top of `base` (spec 22.1 `extends`): a token the style defines replaces
    /// the base's whole token, values of every mode included; the rest is inherited.
    #[must_use]
    pub fn over(mut self, base: &Self) -> Self {
        for (k, v) in &base.tokens {
            self.tokens.entry(k.clone()).or_insert_with(|| v.clone());
        }
        if self.modes.is_empty() {
            self.modes.clone_from(&base.modes);
        }
        if self.mapping.is_empty() {
            self.mapping.clone_from(&base.mapping);
        }
        self
    }

    /// Checks that color tokens name only modes of the style (after `extends` gave it its
    /// base's modes).
    ///
    /// # Errors
    ///
    /// The first token with an unknown mode.
    pub fn check_modes(&self) -> Result<(), String> {
        if self.modes.is_empty() {
            return Ok(());
        }
        for (name, t) in &self.tokens {
            if let Token::Color { modes, .. } = t
                && let Some((m, _)) = modes.iter().find(|(m, _)| !self.modes.contains(m))
            {
                return Err(format!("{name}: unknown mode `{m}`"));
            }
        }
        Ok(())
    }

    /// The mode the style uses for `wanted` (spec 22.2 step 4): the mode itself, else the
    /// closest one, else the style's first.
    pub fn resolve_mode(&self, wanted: &str) -> String {
        if self.modes.is_empty() || self.modes.iter().any(|m| m == wanted) {
            return wanted.to_owned();
        }
        let closest = match wanted {
            "high_contrast_light" => "light",
            "high_contrast_dark" => "dark",
            _ => "",
        };
        if self.modes.iter().any(|m| m == closest) {
            return closest.to_owned();
        }
        self.modes.first().cloned().unwrap_or_default()
    }

    /// The mode for the system's color scheme and contrast (spec 22.2 step 3).
    pub fn system_mode(&self, dark: bool, more_contrast: bool) -> String {
        let key = match (more_contrast, dark) {
            (false, false) => "light",
            (false, true) => "dark",
            (true, false) => "more_contrast_light",
            (true, true) => "more_contrast_dark",
        };
        let mapped = self
            .mapping
            .iter()
            .find(|(k, _)| k == key)
            .map_or(key, |(_, v)| v.as_str());
        self.resolve_mode(mapped)
    }

    /// A color token in `mode`: its own value, else the closest mode's, else the value for
    /// all modes, else the first.
    pub fn color(&self, name: &str, mode: &str) -> Option<[f32; 4]> {
        let Token::Color { all, modes } = self.tokens.get(name)? else {
            return None;
        };
        let find = |m: &str| modes.iter().find(|(k, _)| k == m).map(|(_, c)| *c);
        let closest = match mode {
            "high_contrast_light" => "light",
            "high_contrast_dark" => "dark",
            _ => "",
        };
        find(mode)
            .or_else(|| find(closest))
            .or(*all)
            .or_else(|| modes.first().map(|(_, c)| *c))
    }

    /// A token as a value for expressions (`token(name)`, spec 21.1).
    pub fn val(&self, name: &str, mode: &str) -> Option<Val> {
        Some(match self.tokens.get(name)? {
            Token::Color { .. } => Val::Color(self.color(name, mode)?),
            Token::Length(w) => Val::Len(f32::from_bits(w[0]), w[1]),
            Token::Duration(ms) => Val::Num(f64::from(*ms)),
            Token::Easing(s) => Val::Str(s.clone()),
            Token::Typography(_) | Token::Shadow(_) => return None,
        })
    }

    /// A typography token.
    pub fn typography(&self, name: &str) -> Option<&Typography> {
        match self.tokens.get(name)? {
            Token::Typography(t) => Some(t),
            _ => None,
        }
    }

    /// A shadow token as a `ShadowList` (spec 04.4) in `mode`.
    pub fn shadow_list(&self, name: &str, mode: &str) -> Option<Vec<u8>> {
        let Token::Shadow(list) = self.tokens.get(name)? else {
            return None;
        };
        let mut out = Vec::new();
        out.extend(u32::try_from(list.len()).ok()?.to_le_bytes());
        for s in list {
            let c = match &s.color {
                Ok(c) => *c,
                Err(t) => self.color(t, mode)?,
            };
            for v in s.numbers.into_iter().chain(c) {
                out.extend(v.to_bits().to_le_bytes());
            }
            out.extend(u32::from(s.inset).to_le_bytes());
            out.extend([0u8; 4]);
        }
        Some(out)
    }
}

/// One widget of a style's manifest `widgets.kdl` (spec 22.1): its template's name and the
/// template file, relative to the style. Parameters, IDs, slots and events are the
/// template's own.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Widget {
    /// The template's name, e.g. `Button`.
    pub name: String,
    /// The template file, e.g. `templates/button.kdl`.
    pub file: String,
}

/// Parses a manifest `widgets.kdl`: `strata-widgets version=1`, then
/// `widget "Name" file="templates/name.kdl"` per widget.
///
/// # Errors
///
/// A message for KDL errors, a missing header, a widget without a file, a path that leaves
/// the style (`..`, absolute) or more than [`MAX_TOKENS`] widgets.
pub fn parse_manifest(bytes: &[u8]) -> Result<Vec<Widget>, String> {
    let text = std::str::from_utf8(bytes).map_err(|_| "widgets.kdl is not UTF-8".to_owned())?;
    let nodes = kdl::parse(text).map_err(|e| format!("{}:{}: {}", e.line, e.col, e.message))?;
    let header = nodes
        .iter()
        .find(|n| n.name == "strata-widgets")
        .ok_or("widgets.kdl needs the header `strata-widgets version=1`")?;
    if header.prop("version").and_then(Value::as_f64) != Some(1.0) {
        return Err("unknown manifest format version".into());
    }
    let mut out = Vec::new();
    for n in nodes.iter().filter(|n| n.name == "widget") {
        if out.len() >= MAX_TOKENS {
            return Err(format!("more than {MAX_TOKENS} widgets"));
        }
        let at = format!("{}:{}", n.at.0, n.at.1);
        let name = first_str(n).ok_or_else(|| format!("{at}: a widget needs a name"))?;
        let file = n
            .prop("file")
            .and_then(Value::as_str)
            .ok_or_else(|| format!("{at}: {name} needs `file`"))?;
        // spec 26.2: paths stay inside the style
        if file.starts_with('/')
            || file.contains('\\')
            || file.split('/').any(|p| p == ".." || p.contains(':'))
        {
            return Err(format!("{at}: {name}: `{file}` leaves the style"));
        }
        out.push(Widget {
            name,
            file: file.to_owned(),
        });
    }
    Ok(out)
}

/// The bundled standard style "Strata Standard" (spec 22.5).
///
/// # Panics
///
/// Never: the bundled file is checked by the test `the_bundled_style_parses`.
pub fn standard() -> Style {
    parse(include_bytes!("../../../styles/strata-standard/style.kdl")).unwrap_or_default()
}

/// An official style by its ID (spec 22.6), merged over its base; `None` for other IDs.
///
/// The official styles are bundled, so `extends` can name them and the meta style System
/// can pick one without files.
pub fn official(id: &str) -> Option<Style> {
    let own: &[u8] = match id {
        "strata-standard" => return Some(standard()),
        "fusion" => include_bytes!("../../../styles/fusion/style.kdl"),
        "fluent-2" => include_bytes!("../../../styles/fluent-2/style.kdl"),
        "material-3" => include_bytes!("../../../styles/material-3/style.kdl"),
        _ => return None,
    };
    // the bundled files extend the standard style (test `the_official_styles_resolve`)
    parse(own).ok().map(|s| s.over(&standard()))
}

/// The style the meta style System stands for on this platform (spec 22.6): Fluent 2 on
/// Windows, Material 3 on Android, Strata Standard elsewhere.
pub fn system_choice() -> &'static str {
    if cfg!(target_os = "windows") {
        "fluent-2"
    } else if cfg!(target_os = "android") {
        "material-3"
    } else {
        "strata-standard"
    }
}

/// Whether a `style.kdl` is the meta style System: `system` in its header (spec 22.6).
#[must_use]
pub fn is_system(bytes: &[u8]) -> bool {
    let Ok(text) = std::str::from_utf8(bytes) else {
        return false;
    };
    kdl::parse(text).is_ok_and(|nodes| {
        nodes.iter().any(|n| {
            n.name == "strata-style"
                && (n.args.iter().any(|a| a.as_str() == Some("system"))
                    || matches!(n.prop("system"), Some(Value::Bool(true))))
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// WCAG 2.2 contrast of two sRGB colors (alpha ignored).
    fn contrast(a: [f32; 4], b: [f32; 4]) -> f32 {
        let lum = |c: [f32; 4]| {
            let ch = |v: f32| {
                if v <= 0.039_28 {
                    v / 12.92
                } else {
                    ((v + 0.055) / 1.055).powf(2.4)
                }
            };
            0.2126 * ch(c[0]) + 0.7152 * ch(c[1]) + 0.0722 * ch(c[2])
        };
        let (x, y) = (lum(a), lum(b));
        (x.max(y) + 0.05) / (x.min(y) + 0.05)
    }

    /// Spec 18.5: text and controls of the official styles stay readable in every mode;
    /// Strata Standard's documented deviations (spec 22.5) are its borders.
    #[test]
    fn the_official_styles_keep_their_contrast() {
        let pairs: [(&str, &str, f32, bool); 8] = [
            ("text/primary", "bg/surface", 4.5, true),
            ("text/secondary", "bg/surface", 4.5, true),
            ("accent/text", "bg/surface", 4.5, true),
            ("text/on-accent", "accent/default", 4.5, true),
            ("text/on-accent", "accent/hover", 4.5, true),
            ("text/on-accent", "danger/solid", 4.5, true),
            ("focus/ring", "bg/canvas", 3.0, true),
            ("border/strong", "bg/surface", 3.0, false),
        ];
        for id in ["strata-standard", "fusion", "fluent-2", "material-3"] {
            let style = official(id).unwrap_or_default();
            for mode in ["light", "dark", "high_contrast_light", "high_contrast_dark"] {
                for (fg, bg, min, everywhere) in pairs {
                    if !everywhere && id == "strata-standard" && !mode.starts_with("high") {
                        continue;
                    }
                    let (Some(a), Some(b)) = (style.color(fg, mode), style.color(bg, mode)) else {
                        panic!("{id} {mode}: {fg} or {bg} missing");
                    };
                    let ratio = contrast(a, b);
                    assert!(ratio >= min, "{id} {mode}: {fg} on {bg} is {ratio:.2}");
                }
            }
        }
    }

    #[test]
    fn the_official_styles_resolve() {
        for id in ["strata-standard", "fusion", "fluent-2", "material-3"] {
            let style = official(id);
            assert!(style.is_some(), "{id}");
            let style = style.unwrap_or_default();
            assert_eq!(style.id, id);
            // every token of the standard style exists, so no template misses one
            for name in standard().tokens.keys() {
                assert!(style.tokens.contains_key(name), "{id} lacks {name}");
            }
            assert_eq!(style.check_modes(), Ok(()), "{id}");
        }
        assert!(official("cupertino").is_none());
        assert!(is_system(b"strata-style version=1 system=#true"));
        assert!(is_system(b"strata-style \"system\" version=1"));
        assert!(!is_system(include_bytes!(
            "../../../styles/fusion/style.kdl"
        )));
        assert!(official(system_choice()).is_some());
    }

    const STYLE: &str = r##"
strata-style version=1
style "brand" {
    name "Brand"
    extends "strata-standard"
    modes "light" "dark"
    system-mapping light="light" dark="dark" more_contrast_dark="dark"
}
tokens {
    color "bg/canvas" light="#FFFFFF" dark="#000000"
    color "accent/default" "#FF0000"
    length "spacing/sm" "8px"
    length "radius/md" 6
    typography "type/body" family="Inter, system-ui" size=14 line_height="20px" weight=400
    shadow "shadow/sm" "0 1 3 0 token(bg/canvas)"
    duration "duration/fast" 100
    easing "easing/standard" "standard"
}
"##;

    #[test]
    fn tokens_resolve_per_mode() {
        let s = parse(STYLE.as_bytes()).unwrap();
        assert_eq!(s.id, "brand");
        assert_eq!(s.color("bg/canvas", "dark"), Some([0.0, 0.0, 0.0, 1.0]));
        // a missing high contrast mode falls back to the closest one
        assert_eq!(s.color("bg/canvas", "high_contrast_light"), Some([1.0; 4]));
        assert_eq!(
            s.color("accent/default", "dark"),
            Some([1.0, 0.0, 0.0, 1.0])
        );
        assert_eq!(s.resolve_mode("high_contrast_dark"), "dark");
        assert_eq!(s.system_mode(true, true), "dark");
        assert_eq!(s.system_mode(false, true), "light");
        assert!(
            matches!(s.val("radius/md", "light"), Some(Val::Len(v, u)) if v.to_bits() == 6.0f32.to_bits() && u == unit::PX)
        );
        let t = s.typography("type/body").unwrap();
        assert_eq!(t.family, ["Inter", "system-ui"]);
        let list = s.shadow_list("shadow/sm", "dark").unwrap();
        assert_eq!(list.len(), 4 + 40);
        // the shadow's color is the token's dark value: opaque black
        assert_eq!(&list[4 + 28..4 + 32], &1.0f32.to_bits().to_le_bytes());
    }

    #[test]
    fn bad_styles_are_errors_not_panics() {
        for bad in [
            "",
            "strata-style version=2\nstyle \"x\" {}",
            "strata-style version=1",
            "strata-style version=1\nstyle \"x\" {}\ntokens { color \"a\" }",
            "strata-style version=1\nstyle \"x\" { modes \"light\" }\ntokens { color \"a\" dark=\"#000000\" }",
            "strata-style version=1\nstyle \"x\" {}\ntokens { frobnicate \"a\" 1 }",
            "strata-style version=1\nstyle \"x\" {}\ntokens { duration \"a\" #inf }",
            "strata-style version=1\nstyle \"x\" {}\ntokens { shadow \"a\" \"0 1 3 0 #000000,\" }",
            "strata-style version=1\nstyle \"x\" {}\ntokens { shadow \"a\" \"0 1 inf 0 #000000\" }",
            "strata-style version=1\nstyle \"x\" {}\ntokens { typography \"a\" weight=0 }",
            "strata-style version=1\nstyle \"x\" {}\ntokens { typography \"a\" line_height=\"1fr\" }",
        ] {
            assert!(parse(bad.as_bytes()).is_err(), "{bad}");
        }
    }

    #[test]
    fn manifests_stay_inside_the_style() {
        let ok = parse_manifest(b"strata-widgets version=1\nwidget \"A\" file=\"templates/a.kdl\"")
            .unwrap();
        assert_eq!(ok[0].file, "templates/a.kdl");
        for bad in [
            "widget \"A\" file=\"a.kdl\"",
            "strata-widgets version=1\nwidget \"A\" file=\"../a.kdl\"",
            "strata-widgets version=1\nwidget \"A\" file=\"/a.kdl\"",
            "strata-widgets version=1\nwidget \"A\" file=\"C:/a.kdl\"",
            "strata-widgets version=1\nwidget \"A\"",
        ] {
            assert!(parse_manifest(bad.as_bytes()).is_err(), "{bad}");
        }
    }

    /// spec 21.4: every widget of the standard style compiles, is named as in the manifest,
    /// has the parameters of the table with fixed IDs below 0xC000 and its own from 0xC000 on,
    /// none used by another widget.
    #[test]
    fn the_standard_widgets_compile_with_their_parameters() {
        let dir =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../styles/strata-standard");
        let manifest = parse_manifest(include_bytes!(
            "../../../styles/strata-standard/widgets.kdl"
        ))
        .unwrap();
        let mut ids = BTreeMap::new();
        for w in &manifest {
            let bytes = std::fs::read(dir.join(&w.file)).unwrap();
            let file = super::super::template::compile(&bytes)
                .unwrap_or_else(|e| panic!("{}: {}", w.file, e.0));
            let t = file.templates.first().unwrap();
            assert_eq!(t.name, w.name, "{}", w.file);
            let names: Vec<&str> = t.params.iter().map(|p| p.name.as_str()).collect();
            let main: &[&str] = match w.name.as_str() {
                "Button" => &["label", "icon", "variant", "size", "disabled"],
                "ToggleButton" | "Switch" => &["label", "checked"],
                "Checkbox" => &["label", "checked", "mixed", "disabled"],
                "Radio" => &["label", "value"],
                "RadioGroup" => &["value", "orientation"],
                "Slider" => &["value", "min", "max", "step", "orientation"],
                "ProgressBar" => &["value", "label", "show_value"],
                "TextField" => &[
                    "value",
                    "label",
                    "placeholder",
                    "kind",
                    "error",
                    "help",
                    "leading_icon",
                ],
                "Badge" | "Tag" => &["label", "tone", "removable"],
                "Card" => &["title"],
                "Divider" => &["orientation"],
                "Collapsible" => &["title", "expanded"],
                "Link" => &["label", "href"],
                "Popover" => &["open", "placement"],
                "Dialog" => &["open", "title"],
                "Tooltip" => &["text", "placement"],
                "Toast" => &["message", "tone", "action_label", "duration_ms"],
                "TextArea" => &["value", "label", "placeholder", "error", "help", "rows"],
                "SearchField" => &["value", "placeholder"],
                "NumberField" => &["value", "min", "max", "step", "decimals"],
                "Tabs" | "NavigationList" => &["value"],
                "Tab" => &["label", "value", "icon"],
                "Avatar" => &["image", "initials"],
                "Image" => &["source", "fit", "alt"],
                "Splitter" => &["ratio", "orientation", "min", "max"],
                "Spinner" => &["size"],
                _ => &[],
            };
            for m in main {
                assert!(names.contains(m), "{} lacks `{m}`", w.name);
            }
            // the table's parameters have fixed IDs below 0xC000, a style's own from 0xC000 on
            for p in &t.params {
                let fixed = main.contains(&p.name.as_str());
                assert!(
                    fixed == (0x8000..0xC000).contains(&p.id) && p.id >= 0x8000,
                    "{}: {} has ID {:#x}",
                    w.name,
                    p.name,
                    p.id
                );
                assert!(
                    ids.insert(p.id, (w.name.clone(), p.name.clone())).is_none(),
                    "{}: ID {:#x} taken",
                    w.name,
                    p.id
                );
            }
        }
    }

    #[test]
    fn the_bundled_style_parses() {
        let s = parse(include_bytes!("../../../styles/strata-standard/style.kdl")).unwrap();
        assert_eq!(s.id, "strata-standard");
        assert_eq!(s.color("accent/default", "light"), rgba("#5048E5").ok());
        // spec 22.4: every official style defines all tokens of the table
        for name in [
            "bg/canvas",
            "bg/surface",
            "text/primary",
            "accent/default",
            "focus/ring",
            "shadow/color",
            "spacing/2xs",
            "spacing/2xl",
            "radius/full",
            "type/display",
            "type/code",
            "shadow/lg",
            "duration/slow",
            "easing/emphasized",
            "bg/surface-on-material",
        ] {
            assert!(s.tokens.contains_key(name), "{name}");
        }
    }
}
