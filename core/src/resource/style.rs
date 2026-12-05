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
    /// Accent tokens follow the system accent (spec 22.3); `None` when the file does not
    /// say, so `extends` inherits the base's choice.
    pub accent_from_system: Option<bool>,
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
    parse_nodes(&nodes_of(bytes)?)
}

fn nodes_of(bytes: &[u8]) -> Result<Vec<Node>, String> {
    let text = std::str::from_utf8(bytes).map_err(|_| "style.kdl is not UTF-8".to_owned())?;
    kdl::parse(text).map_err(|e| format!("{}:{}: {}", e.line, e.col, e.message))
}

fn at(n: &Node) -> String {
    format!("{}:{}", n.at.0, n.at.1)
}

/// The first `strata-style` header, which must be version 1.
fn header(nodes: &[Node]) -> Result<&Node, String> {
    let header = nodes
        .iter()
        .find(|n| n.name == "strata-style")
        .ok_or("style.kdl needs the header `strata-style version=1`")?;
    if header.prop("version").and_then(Value::as_f64) != Some(1.0) {
        return Err(format!("{}: unknown style format version", at(header)));
    }
    Ok(header)
}

fn parse_nodes(nodes: &[Node]) -> Result<Style, String> {
    header(nodes)?;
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
                style.accent_from_system = Some(matches!(n.args.first(), Some(Value::Bool(true))));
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
        self.accent_from_system = self.accent_from_system.or(base.accent_from_system);
        self
    }

    /// The style with its accent tokens derived from the system accent (spec 22.3) when it
    /// sets `accent-from-system #true`; otherwise unchanged.
    ///
    /// The high-contrast modes keep the style's own values: they are the platform's fixed
    /// palettes, not the accent's (spec 18.5).
    #[must_use]
    pub fn with_system_accent(mut self, accent: [f32; 4]) -> Self {
        if self.accent_from_system != Some(true) {
            return self;
        }
        let modes: Vec<String> = if self.modes.is_empty() {
            vec![String::new()]
        } else {
            self.modes
                .iter()
                .filter(|m| !m.starts_with("high_contrast"))
                .cloned()
                .collect()
        };
        for mode in modes {
            let on_accent = self.color("text/on-accent", &mode).unwrap_or([1.0; 4]);
            let surface = self.color("bg/surface", &mode).unwrap_or([1.0; 4]);
            let default = oklch::reach_contrast(accent, on_accent);
            let l = oklch::lightness(default);
            let subtle = std::array::from_fn(|i| {
                if i == 3 {
                    surface[3]
                } else {
                    surface[i] + (default[i] - surface[i]) * 0.12
                }
            });
            for (name, value) in [
                ("accent/default", default),
                ("accent/hover", oklch::with_lightness(default, l - 0.08)),
                ("accent/pressed", oklch::with_lightness(default, l - 0.16)),
                ("accent/subtle", subtle),
                ("accent/text", oklch::reach_contrast(default, surface)),
                ("focus/ring", default),
            ] {
                self.set_color(name, &mode, value);
            }
        }
        self
    }

    /// Sets a color token's value in `mode` (`""`: the value for all modes).
    fn set_color(&mut self, name: &str, mode: &str, value: [f32; 4]) {
        let token = self.tokens.entry(name.to_owned()).or_insert(Token::Color {
            all: None,
            modes: Vec::new(),
        });
        if !matches!(token, Token::Color { .. }) {
            *token = Token::Color {
                all: None,
                modes: Vec::new(),
            };
        }
        let Token::Color { all, modes } = token else {
            return;
        };
        if mode.is_empty() {
            *all = Some(value);
        } else if let Some(entry) = modes.iter_mut().find(|(m, _)| m == mode) {
            entry.1 = value;
        } else {
            modes.push((mode.to_owned(), value));
        }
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
    /// The second name spec 21.4 gives the widget, e.g. `Accordion` for `Collapsible`
    /// (`alias="Accordion"`). Metadata only: nothing reads it yet (a generator would emit
    /// the widget under both names); unique across the manifest's names and aliases.
    pub alias: Option<String>,
}

/// Parses a manifest `widgets.kdl`: `strata-widgets version=1`, then
/// `widget "Name" file="templates/name.kdl"` per widget, optionally with `alias="Other"`.
///
/// # Errors
///
/// A message for KDL errors, a missing header, a widget without a file, a path that leaves
/// the style (`..`, absolute), an `alias` that is no string, a name or alias used twice
/// (an alias may not repeat any widget's name) or more than [`MAX_TOKENS`] widgets.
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
    // every name and alias names one widget (bounded: at most MAX_TOKENS widgets)
    let mut seen = std::collections::BTreeSet::new();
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
        let alias = match n.prop("alias") {
            None => None,
            Some(Value::String(a)) => Some(a.clone()),
            Some(_) => return Err(format!("{at}: {name}: `alias` must be a string")),
        };
        for n in std::iter::once(&name).chain(&alias) {
            if !seen.insert(n.clone()) {
                return Err(format!("{at}: `{n}` names more than one widget"));
            }
        }
        out.push(Widget {
            name,
            file: file.to_owned(),
            alias,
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
    official_at(id, 4)
}

/// [`official`] with at most `depth` bases, so a bundled `extends` cycle ends.
fn official_at(id: &str, depth: u8) -> Option<Style> {
    let own: &[u8] = match id {
        "strata-standard" => return Some(standard()),
        "fusion" => include_bytes!("../../../styles/fusion/style.kdl"),
        "fluent-2" => include_bytes!("../../../styles/fluent-2/style.kdl"),
        "material-3" => include_bytes!("../../../styles/material-3/style.kdl"),
        _ => return None,
    };
    let style = parse(own).ok()?;
    match style.extends.as_str() {
        "" => Some(style),
        base if depth > 0 && base != id => official_at(base, depth - 1).map(|b| style.over(&b)),
        _ => None,
    }
}

/// The system accent until the platform's is read; `SYSTEM_SETTINGS` reports the same.
pub const SYSTEM_ACCENT: [f32; 4] = [0.0, 0.47, 0.84, 1.0];

/// Decodes a style resource (spec 22.1, 22.6): the meta style System becomes the platform's
/// official style, `extends` merges over an official style, and the accent tokens follow
/// `accent` where the style asks for it (spec 22.3).
///
/// # Errors
///
/// Parse errors, an unknown base style, a System file with its own blocks, a `system`
/// value that is not a boolean, or a token in an unknown mode.
pub fn load(bytes: &[u8], accent: [f32; 4]) -> Result<Style, String> {
    let nodes = nodes_of(bytes)?;
    let head = header(&nodes)?;
    let system = match head.prop("system") {
        None => head.args.iter().any(|a| a.as_str() == Some("system")),
        Some(Value::Bool(on)) => *on,
        Some(_) => return Err(format!("{}: `system` is #true or #false", at(head))),
    };
    let style = if system {
        if let Some(n) = nodes
            .iter()
            .find(|n| n.name == "style" || n.name == "tokens")
        {
            return Err(format!(
                "{}: the meta style System has no `{}` block of its own",
                at(n),
                n.name
            ));
        }
        let mut chosen = official(system_choice()).ok_or("the system style is missing")?;
        // spec 22.6: with System, the accent always follows the system
        chosen.accent_from_system = Some(true);
        chosen
    } else {
        let own = parse_nodes(&nodes)?;
        match own.extends.as_str() {
            "" => own,
            "system" => {
                return Err(
                    "the meta style System cannot be extended; extend an official \
                            style by its ID"
                        .into(),
                );
            }
            base => match official(base) {
                Some(base) => own.over(&base),
                None => return Err(format!("unknown base style `{base}`")),
            },
        }
    };
    style.check_modes()?;
    Ok(style.with_system_accent(accent))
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

/// Lightness in OKLCH (spec 22.3), for deriving the accent tokens.
mod oklch {
    fn to_linear(c: f32) -> f32 {
        if c <= 0.040_45 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    }

    fn from_linear(c: f32) -> f32 {
        if c <= 0.003_130_8 {
            12.92 * c
        } else {
            1.055 * c.powf(1.0 / 2.4) - 0.055
        }
    }

    /// Oklab of an sRGB color (Björn Ottosson's matrices).
    fn lab(color: [f32; 4]) -> [f32; 3] {
        let [red, green, blue] = [color[0], color[1], color[2]].map(to_linear);
        let long = (0.412_221_46 * red + 0.536_332_55 * green + 0.051_445_995 * blue).cbrt();
        let mid = (0.211_903_5 * red + 0.680_699_5 * green + 0.107_396_96 * blue).cbrt();
        let short = (0.088_302_46 * red + 0.281_718_85 * green + 0.629_978_7 * blue).cbrt();
        [
            0.210_454_26 * long + 0.793_617_8 * mid - 0.004_072_047 * short,
            1.977_998_5 * long - 2.428_592_2 * mid + 0.450_593_7 * short,
            0.025_904_037 * long + 0.782_771_77 * mid - 0.808_675_77 * short,
        ]
    }

    /// sRGB of an Oklab color, clipped to the gamut.
    fn rgb([lightness, green_red, blue_yellow]: [f32; 3], alpha: f32) -> [f32; 4] {
        let cone = |x: f32, y: f32| (lightness + x * green_red + y * blue_yellow).powi(3);
        let long = cone(0.396_337_78, 0.215_803_76);
        let mid = cone(-0.105_561_346, -0.063_854_17);
        let short = cone(-0.089_484_18, -1.291_485_5);
        let channel = |v: f32| from_linear(v.clamp(0.0, 1.0)).clamp(0.0, 1.0);
        [
            channel(4.076_741_7 * long - 3.307_711_6 * mid + 0.230_969_94 * short),
            channel(-1.268_438 * long + 2.609_757_4 * mid - 0.341_319_38 * short),
            channel(-0.004_196_086_3 * long - 0.703_418_6 * mid + 1.707_614_7 * short),
            alpha,
        ]
    }

    /// OKLCH lightness of an sRGB color.
    pub(super) fn lightness(c: [f32; 4]) -> f32 {
        lab(c)[0]
    }

    /// The color with OKLCH lightness `l`, chroma and hue kept.
    pub(super) fn with_lightness(c: [f32; 4], l: f32) -> [f32; 4] {
        let [_, a, b] = lab(c);
        rgb([l.clamp(0.0, 1.0), a, b], c[3])
    }

    /// WCAG 2.2 relative luminance.
    fn luminance(c: [f32; 4]) -> f32 {
        let [r, g, b] = [c[0], c[1], c[2]].map(to_linear);
        0.2126 * r + 0.7152 * g + 0.0722 * b
    }

    /// WCAG 2.2 contrast ratio.
    pub(super) fn contrast(a: [f32; 4], b: [f32; 4]) -> f32 {
        let (x, y) = (luminance(a), luminance(b));
        (x.max(y) + 0.05) / (x.min(y) + 0.05)
    }

    /// `c` darkened or lightened in OKLCH, away from `other`, until the two reach 4.5:1
    /// (at most to black or white).
    pub(super) fn reach_contrast(c: [f32; 4], other: [f32; 4]) -> [f32; 4] {
        let start = lightness(c);
        let darker = luminance(other) >= luminance(c);
        let mut out = c;
        for step in 0..=100_u8 {
            if contrast(out, other) >= 4.5 {
                break;
            }
            let delta = f32::from(step + 1) * 0.01;
            out = with_lightness(c, if darker { start - delta } else { start + delta });
        }
        out
    }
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
        assert!(official(system_choice()).is_some());
    }

    #[test]
    fn the_meta_style_system_loads_the_platform_style() {
        for header in [
            "strata-style version=1 system=#true",
            "strata-style \"system\" version=1",
        ] {
            let style = load(header.as_bytes(), SYSTEM_ACCENT);
            assert_eq!(style.as_ref().map(|s| s.id.as_str()), Ok(system_choice()));
            assert_eq!(style.map(|s| s.accent_from_system), Ok(Some(true)));
        }
        for bad in [
            "strata-style version=2 system=#true",
            "strata-style version=1 system=\"true\"",
            "strata-style version=1 system=#true\ntokens {\n}",
            "strata-style version=1\nstyle \"mine\" {\n    extends \"system\"\n}",
        ] {
            assert!(load(bad.as_bytes(), SYSTEM_ACCENT).is_err(), "{bad}");
        }
        // a style extending Fluent 2 inherits its `accent-from-system #true`
        let own = load(
            b"strata-style version=1\nstyle \"mine\" {\n    extends \"fluent-2\"\n}",
            SYSTEM_ACCENT,
        );
        assert_eq!(own.map(|s| s.accent_from_system), Ok(Some(true)));
    }

    #[test]
    fn the_system_accent_derives_the_accent_tokens() {
        let base = official("fluent-2").unwrap_or_default();
        // a light yellow and a dark red: both must be moved to reach the contrast
        for accent in [[1.0, 0.9, 0.3, 1.0], [0.35, 0.0, 0.05, 1.0], SYSTEM_ACCENT] {
            let style = base.clone().with_system_accent(accent);
            for mode in ["light", "dark"] {
                let get = |name: &str| style.color(name, mode).unwrap_or_default();
                let default = get("accent/default");
                assert!(
                    contrast(default, get("text/on-accent")) >= 4.49,
                    "{mode} {accent:?}"
                );
                assert!(
                    contrast(get("accent/text"), get("bg/surface")) >= 4.49,
                    "{mode}"
                );
                assert_eq!(
                    get("focus/ring").map(f32::to_bits),
                    default.map(f32::to_bits)
                );
                let l = oklch::lightness(default);
                assert!(oklch::lightness(get("accent/hover")) < l);
                assert!(
                    oklch::lightness(get("accent/pressed")) < oklch::lightness(get("accent/hover"))
                );
            }
            // the high-contrast palettes stay the style's own
            for mode in ["high_contrast_light", "high_contrast_dark"] {
                assert_eq!(
                    style.color("accent/default", mode),
                    base.color("accent/default", mode)
                );
            }
        }
        // styles without `accent-from-system #true` keep their accent
        assert_eq!(
            standard().with_system_accent([1.0, 0.0, 0.0, 1.0]),
            standard()
        );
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
        assert_eq!(ok[0].alias, None);
        let aliased = parse_manifest(
            b"strata-widgets version=1\nwidget \"A\" file=\"templates/a.kdl\" alias=\"B\"",
        )
        .unwrap();
        assert_eq!(aliased[0].alias.as_deref(), Some("B"));
        for bad in [
            "widget \"A\" file=\"a.kdl\"",
            "strata-widgets version=1\nwidget \"A\" file=\"../a.kdl\"",
            "strata-widgets version=1\nwidget \"A\" file=\"/a.kdl\"",
            "strata-widgets version=1\nwidget \"A\" file=\"C:/a.kdl\"",
            "strata-widgets version=1\nwidget \"A\"",
            "strata-widgets version=1\nwidget \"A\" file=\"templates/a.kdl\" alias=1",
        ] {
            assert!(parse_manifest(bad.as_bytes()).is_err(), "{bad}");
        }
        // an alias repeats no widget's name or alias, before or after it
        for bad in [
            "widget \"A\" file=\"templates/a.kdl\" alias=\"A\"",
            "widget \"A\" file=\"templates/a.kdl\"\nwidget \"B\" file=\"templates/b.kdl\" alias=\"A\"",
            "widget \"A\" file=\"templates/a.kdl\" alias=\"B\"\nwidget \"B\" file=\"templates/b.kdl\"",
            "widget \"A\" file=\"templates/a.kdl\" alias=\"C\"\nwidget \"B\" file=\"templates/b.kdl\" alias=\"C\"",
            "widget \"A\" file=\"templates/a.kdl\"\nwidget \"A\" file=\"templates/b.kdl\"",
        ] {
            let bad = format!("strata-widgets version=1\n{bad}");
            let e = parse_manifest(bad.as_bytes()).unwrap_err();
            assert!(e.contains("names more than one widget"), "{bad}: {e}");
            // the position is that of the widget line repeating the name
            let line = format!("{}:", bad.lines().count());
            assert!(e.starts_with(&line), "{bad}: {e}");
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
        // spec 21.4 gives these widgets a second name
        let aliases: Vec<(&str, Option<&str>)> = manifest
            .iter()
            .map(|w| (w.name.as_str(), w.alias.as_deref()))
            .filter(|(_, a)| a.is_some())
            .collect();
        assert_eq!(
            aliases,
            [
                ("Collapsible", Some("Accordion")),
                ("NavigationList", Some("Sidebar"))
            ]
        );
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
                "IconButton" => &["icon", "label", "variant", "toggled"],
                // `first_index`: RFC 0002
                "VirtualList" => &["count", "estimated_size", "first_index"],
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
