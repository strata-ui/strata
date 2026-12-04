//! A total parser for KDL version 2 documents (template files, spec 21.1; rule N6): nodes with
//! arguments, properties and children, comments including slashdash, quoted and raw strings,
//! numbers, keywords and type annotations (which are read and dropped). Any input gives a
//! document or an error with line and column; depth and size are limited.

use std::fmt;

/// Nesting deeper than this is an error.
const MAX_DEPTH: usize = 64;

/// More nodes than this are an error.
const MAX_NODES: usize = 100_000;

/// A KDL value.
#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    /// A string (quoted, raw or a bare identifier in value position).
    String(String),
    /// An integer (decimal, hex, octal or binary).
    Int(i64),
    /// A number with a fraction or exponent, or `#inf`, `#-inf`, `#nan`.
    Float(f64),
    /// `#true` or `#false`.
    Bool(bool),
    /// `#null`.
    Null,
}

impl Value {
    /// The value as a number, if it is one.
    pub fn as_f64(&self) -> Option<f64> {
        match self {
            #[expect(clippy::cast_precision_loss, reason = "template numbers are small")]
            Self::Int(i) => Some(*i as f64),
            Self::Float(f) => Some(*f),
            _ => None,
        }
    }

    /// The value as a string, if it is one.
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Self::String(s) => Some(s),
            _ => None,
        }
    }
}

/// One node of a document.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Node {
    /// The node name.
    pub name: String,
    /// Arguments in order.
    pub args: Vec<Value>,
    /// Properties in order; a repeated key keeps its last value (KDL rule), both are listed.
    pub props: Vec<(String, Value)>,
    /// Child nodes.
    pub children: Vec<Node>,
    /// Line and column (1-based) where the node starts.
    pub at: (u32, u32),
}

impl Node {
    /// The last value of property `key`.
    pub fn prop(&self, key: &str) -> Option<&Value> {
        self.props
            .iter()
            .rev()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v)
    }
}

/// A syntax error.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Error {
    /// Line (1-based).
    pub line: u32,
    /// Column (1-based, in characters).
    pub col: u32,
    /// What is wrong.
    pub message: String,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}:{}: {}", self.line, self.col, self.message)
    }
}

/// Parses a KDL document into its top-level nodes.
///
/// # Errors
///
/// [`Error`] with the position of the first problem.
pub fn parse(text: &str) -> Result<Vec<Node>, Error> {
    let mut p = Parser {
        chars: text.chars().collect(),
        pos: 0,
        line: 1,
        col: 1,
        nodes: 0,
    };
    // a byte order mark at the start is allowed
    if p.peek() == Some('\u{FEFF}') {
        p.bump();
    }
    let nodes = p.nodes(0)?;
    if p.peek().is_some() {
        return Err(p.error("unexpected `}`"));
    }
    Ok(nodes)
}

struct Parser {
    chars: Vec<char>,
    pos: usize,
    line: u32,
    col: u32,
    nodes: usize,
}

fn is_newline(c: char) -> bool {
    matches!(
        c,
        '\n' | '\r' | '\u{85}' | '\u{0B}' | '\u{0C}' | '\u{2028}' | '\u{2029}'
    )
}

fn is_space(c: char) -> bool {
    matches!(
        c,
        '\t' | ' ' | '\u{A0}' | '\u{1680}' | '\u{2000}'
            ..='\u{200A}' | '\u{202F}' | '\u{205F}' | '\u{3000}'
    )
}

/// Characters that cannot appear in a bare identifier.
fn is_ident_char(c: char) -> bool {
    !(is_space(c)
        || is_newline(c)
        || c.is_control()
        || matches!(
            c,
            '\\' | '/' | '(' | ')' | '{' | '}' | ';' | '[' | ']' | '"' | '#' | '='
        )
        || c == '\u{FEFF}')
}

impl Parser {
    fn peek(&self) -> Option<char> {
        self.chars.get(self.pos).copied()
    }

    fn peek_at(&self, n: usize) -> Option<char> {
        self.chars.get(self.pos + n).copied()
    }

    fn bump(&mut self) -> Option<char> {
        let c = self.peek()?;
        self.pos += 1;
        // CRLF counts as one line break
        if c == '\r' && self.peek() == Some('\n') {
            self.col += 1;
        } else if is_newline(c) {
            self.line += 1;
            self.col = 1;
        } else {
            self.col += 1;
        }
        Some(c)
    }

    fn error(&self, message: impl Into<String>) -> Error {
        Error {
            line: self.line,
            col: self.col,
            message: message.into(),
        }
    }

    fn starts(&self, s: &str) -> bool {
        s.chars()
            .enumerate()
            .all(|(i, c)| self.peek_at(i) == Some(c))
    }

    /// Skips spaces, comments and escaped line breaks (inside a node).
    fn skip_inline(&mut self) -> Result<(), Error> {
        loop {
            match self.peek() {
                Some(c) if is_space(c) => {
                    self.bump();
                }
                Some('/') if self.peek_at(1) == Some('*') => self.block_comment()?,
                Some('\\') => {
                    // a line continuation: `\`, optional spaces and a comment, a line break
                    self.bump();
                    while self.peek().is_some_and(is_space) {
                        self.bump();
                    }
                    if self.starts("//") {
                        while self.peek().is_some_and(|c| !is_newline(c)) {
                            self.bump();
                        }
                    }
                    match self.peek() {
                        Some(c) if is_newline(c) => {
                            self.bump();
                        }
                        None => {}
                        Some(_) => return Err(self.error("`\\` must end the line")),
                    }
                }
                _ => return Ok(()),
            }
        }
    }

    fn block_comment(&mut self) -> Result<(), Error> {
        // nested `/* /* */ */`
        let mut depth = 0usize;
        loop {
            if self.starts("/*") {
                self.bump();
                self.bump();
                depth += 1;
            } else if self.starts("*/") {
                self.bump();
                self.bump();
                depth -= 1;
                if depth == 0 {
                    return Ok(());
                }
            } else if self.bump().is_none() {
                return Err(self.error("unclosed `/*` comment"));
            }
        }
    }

    /// Skips everything between nodes: spaces, line breaks, `;` and comments.
    fn skip_between(&mut self) -> Result<(), Error> {
        loop {
            match self.peek() {
                Some(c) if is_space(c) || is_newline(c) || c == ';' => {
                    self.bump();
                }
                Some('/') if self.peek_at(1) == Some('/') => {
                    while self.peek().is_some_and(|c| !is_newline(c)) {
                        self.bump();
                    }
                }
                Some('/') if self.peek_at(1) == Some('*') => self.block_comment()?,
                Some('\\') => self.skip_inline()?,
                _ => return Ok(()),
            }
        }
    }

    /// Nodes until `}` or the end.
    fn nodes(&mut self, depth: usize) -> Result<Vec<Node>, Error> {
        if depth > MAX_DEPTH {
            return Err(self.error("nested too deeply"));
        }
        let mut out = Vec::new();
        loop {
            self.skip_between()?;
            match self.peek() {
                None | Some('}') => return Ok(out),
                _ => {}
            }
            // `/-` comments out the next node
            let dashed = self.starts("/-");
            if dashed {
                self.bump();
                self.bump();
                self.skip_between()?;
            }
            let node = self.node(depth)?;
            if !dashed {
                out.push(node);
            }
        }
    }

    fn node(&mut self, depth: usize) -> Result<Node, Error> {
        self.nodes += 1;
        if self.nodes > MAX_NODES {
            return Err(self.error("too many nodes"));
        }
        let at = (self.line, self.col);
        self.annotation()?;
        let name = match self.value_token()? {
            Token::Value(Value::String(s)) | Token::Bare(s) => s,
            Token::Value(_) => return Err(self.error("a node name must be a string")),
        };
        let mut node = Node {
            name,
            at,
            ..Node::default()
        };
        let mut had_children = false;
        loop {
            let before = self.pos;
            self.skip_inline()?;
            let spaced = self.pos > before;
            match self.peek() {
                None | Some('}') => return Ok(node),
                Some(c) if is_newline(c) || c == ';' => {
                    self.bump();
                    return Ok(node);
                }
                Some('/') if self.peek_at(1) == Some('/') => {
                    while self.peek().is_some_and(|c| !is_newline(c)) {
                        self.bump();
                    }
                }
                Some('{') if !had_children => {
                    self.bump();
                    node.children = self.nodes(depth + 1)?;
                    if self.bump() != Some('}') {
                        return Err(self.error("missing `}`"));
                    }
                    had_children = true;
                }
                Some('/') if self.peek_at(1) == Some('-') => {
                    self.bump();
                    self.bump();
                    self.skip_inline()?;
                    if self.peek() == Some('{') {
                        self.bump();
                        let _ = self.nodes(depth + 1)?;
                        if self.bump() != Some('}') {
                            return Err(self.error("missing `}`"));
                        }
                    } else {
                        let _ = self.entry()?;
                    }
                }
                Some(_) if had_children => {
                    return Err(self.error("nothing may follow the children block"));
                }
                Some(_) if !spaced => {
                    return Err(self.error("entries must be separated by space"));
                }
                Some(_) => match self.entry()? {
                    Entry::Arg(v) => node.args.push(v),
                    Entry::Prop(k, v) => node.props.push((k, v)),
                },
            }
        }
    }

    /// An argument or a `key=value` property.
    fn entry(&mut self) -> Result<Entry, Error> {
        self.annotation()?;
        let first = self.value_token()?;
        let key_like = matches!(first, Token::Bare(_) | Token::Value(Value::String(_)));
        if key_like && self.peek() == Some('=') {
            self.bump();
            self.annotation()?;
            let value = match self.value_token()? {
                Token::Value(v) => v,
                Token::Bare(s) => Value::String(s),
            };
            let key = match first {
                Token::Bare(s) | Token::Value(Value::String(s)) => s,
                Token::Value(_) => String::new(),
            };
            return Ok(Entry::Prop(key, value));
        }
        Ok(Entry::Arg(match first {
            Token::Value(v) => v,
            Token::Bare(s) => Value::String(s),
        }))
    }

    /// `(type)` before a node or value: read and dropped.
    fn annotation(&mut self) -> Result<(), Error> {
        if self.peek() != Some('(') {
            return Ok(());
        }
        self.bump();
        let _ = self.value_token()?;
        if self.bump() != Some(')') {
            return Err(self.error("missing `)`"));
        }
        Ok(())
    }

    fn value_token(&mut self) -> Result<Token, Error> {
        match self.peek() {
            Some('"') => self.quoted().map(|s| Token::Value(Value::String(s))),
            Some('#') => self.hash(),
            Some(c) if c.is_ascii_digit() => self.number().map(Token::Value),
            Some('+' | '-') if self.peek_at(1).is_some_and(|c| c.is_ascii_digit()) => {
                self.number().map(Token::Value)
            }
            Some(c) if is_ident_char(c) => {
                let mut s = String::new();
                while let Some(c) = self.peek().filter(|c| is_ident_char(*c)) {
                    s.push(c);
                    self.bump();
                }
                if matches!(
                    s.as_str(),
                    "true" | "false" | "null" | "inf" | "-inf" | "nan"
                ) {
                    return Err(self.error(format!("`{s}` needs `#` in KDL 2")));
                }
                Ok(Token::Bare(s))
            }
            Some(c) => Err(self.error(format!("unexpected `{c}`"))),
            None => Err(self.error("unexpected end")),
        }
    }

    /// `#true`, `#false`, `#null`, `#inf`, `#-inf`, `#nan` or a raw string `#"..."#`.
    fn hash(&mut self) -> Result<Token, Error> {
        let mut hashes = 0usize;
        while self.peek() == Some('#') {
            self.bump();
            hashes += 1;
        }
        if self.peek() == Some('"') {
            return self.raw(hashes).map(|s| Token::Value(Value::String(s)));
        }
        if hashes != 1 {
            return Err(self.error("expected a raw string"));
        }
        let mut word = String::new();
        while let Some(c) = self.peek().filter(|c| is_ident_char(*c)) {
            word.push(c);
            self.bump();
        }
        Ok(Token::Value(match word.as_str() {
            "true" => Value::Bool(true),
            "false" => Value::Bool(false),
            "null" => Value::Null,
            "inf" => Value::Float(f64::INFINITY),
            "-inf" => Value::Float(f64::NEG_INFINITY),
            "nan" => Value::Float(f64::NAN),
            other => return Err(self.error(format!("unknown keyword `#{other}`"))),
        }))
    }

    fn raw(&mut self, hashes: usize) -> Result<String, Error> {
        // `#"` ... `"#` with as many `#` on both sides; `"""` starts a multi-line raw string
        self.bump();
        let multi = self.starts("\"\"");
        if multi {
            self.bump();
            self.bump();
        }
        let mut s = String::new();
        loop {
            let close = if multi { "\"\"\"" } else { "\"" };
            if self.starts(close) && (0..hashes).all(|i| self.peek_at(close.len() + i) == Some('#'))
            {
                for _ in 0..close.len() + hashes {
                    self.bump();
                }
                return Ok(if multi { dedent(&s) } else { s });
            }
            match self.bump() {
                Some(c) if !multi && is_newline(c) => {
                    return Err(self.error("a raw string ends at the line"));
                }
                Some(c) => s.push(c),
                None => return Err(self.error("unclosed raw string")),
            }
        }
    }

    fn quoted(&mut self) -> Result<String, Error> {
        self.bump();
        let multi = self.starts("\"\"");
        if multi {
            self.bump();
            self.bump();
        }
        let mut s = String::new();
        loop {
            if !multi && self.peek().is_some_and(is_newline) {
                return Err(self.error("a string ends at the line; use `\"\"\"`"));
            }
            if multi && self.starts("\"\"\"") {
                for _ in 0..3 {
                    self.bump();
                }
                return Ok(dedent(&s));
            }
            match self.bump() {
                Some('"') if !multi => return Ok(s),
                Some('\\') => self.escape(&mut s)?,
                Some(c) if !multi && is_newline(c) => {
                    return Err(self.error("a string ends at the line; use `\"\"\"`"));
                }
                Some(c) => s.push(c),
                None => return Err(self.error("unclosed string")),
            }
        }
    }

    fn escape(&mut self, s: &mut String) -> Result<(), Error> {
        let c = self.bump().ok_or_else(|| self.error("unclosed string"))?;
        match c {
            'n' => s.push('\n'),
            'r' => s.push('\r'),
            't' => s.push('\t'),
            '\\' => s.push('\\'),
            '"' => s.push('"'),
            'b' => s.push('\u{8}'),
            'f' => s.push('\u{C}'),
            's' => s.push(' '),
            'u' => {
                if self.bump() != Some('{') {
                    return Err(self.error("`\\u` needs `{`"));
                }
                let mut hex = String::new();
                while let Some(c) = self.peek().filter(char::is_ascii_hexdigit) {
                    if hex.len() >= 6 {
                        return Err(self.error("`\\u{...}` has at most 6 digits"));
                    }
                    hex.push(c);
                    self.bump();
                }
                if self.bump() != Some('}') {
                    return Err(self.error("`\\u{...}` needs `}`"));
                }
                let ch = u32::from_str_radix(&hex, 16)
                    .ok()
                    .and_then(char::from_u32)
                    .ok_or_else(|| self.error("`\\u{...}` is no character"))?;
                s.push(ch);
            }
            // whitespace escape: `\` followed by whitespace drops all of it
            c if is_space(c) || is_newline(c) => {
                while self.peek().is_some_and(|c| is_space(c) || is_newline(c)) {
                    self.bump();
                }
            }
            other => return Err(self.error(format!("unknown escape `\\{other}`"))),
        }
        Ok(())
    }

    fn number(&mut self) -> Result<Value, Error> {
        let mut raw = String::new();
        while let Some(c) = self.peek().filter(|c| is_ident_char(*c)) {
            raw.push(c);
            self.bump();
        }
        parse_number(&raw).ok_or_else(|| self.error(format!("`{raw}` is no number")))
    }
}

enum Token {
    Value(Value),
    Bare(String),
}

enum Entry {
    Arg(Value),
    Prop(String, Value),
}

/// A KDL number: decimal with `_`, fraction and exponent, or `0x`, `0o`, `0b` integers.
fn parse_number(raw: &str) -> Option<Value> {
    let (neg, body) = match raw.as_bytes().first()? {
        b'-' => (true, &raw[1..]),
        b'+' => (false, &raw[1..]),
        _ => (false, raw),
    };
    if !body.starts_with(|c: char| c.is_ascii_digit()) {
        return None;
    }
    let clean: String = body.chars().filter(|c| *c != '_').collect();
    let radix = match clean.get(..2) {
        Some("0x") => Some(16),
        Some("0o") => Some(8),
        Some("0b") => Some(2),
        _ => None,
    };
    if let Some(radix) = radix {
        let v = i64::from_str_radix(clean.get(2..)?, radix).ok()?;
        return Some(Value::Int(if neg { v.checked_neg()? } else { v }));
    }
    if clean.chars().all(|c| c.is_ascii_digit()) {
        let v: i64 = clean.parse().ok()?;
        return Some(Value::Int(if neg { -v } else { v }));
    }
    // a fraction needs digits on both sides of the point
    let ok = clean
        .chars()
        .all(|c| c.is_ascii_digit() || matches!(c, '.' | 'e' | 'E' | '+' | '-'))
        && !clean.ends_with('.')
        && !clean.contains(".e")
        && !clean.contains(".E");
    if !ok {
        return None;
    }
    let v: f64 = clean.parse().ok()?;
    v.is_finite()
        .then_some(Value::Float(if neg { -v } else { v }))
}

/// A multi-line string without its first line break and the indentation of its last line.
fn dedent(s: &str) -> String {
    let body = s
        .strip_prefix("\r\n")
        .or_else(|| s.strip_prefix('\n'))
        .unwrap_or(s);
    let (head, last) = body.rsplit_once('\n').unwrap_or(("", body));
    let indent = if last.chars().all(is_space) { last } else { "" };
    head.lines()
        .map(|l| l.strip_prefix(indent).unwrap_or(l.trim_start()))
        .collect::<Vec<_>>()
        .join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nodes_entries_and_children() {
        let doc = parse(
            "strata-template version=1\n\
             // a comment\n\
             template \"Box\" {\n  param \"n\" type=\"u32\" default=0x10 id=0x8101; flag #true\n\
             /-  gone 1\n  node \"text\" part=label /- x=1 { bind text=\"label\" }\n}\n",
        )
        .unwrap();
        assert_eq!(doc.len(), 2);
        assert_eq!(doc[0].name, "strata-template");
        assert_eq!(doc[0].prop("version"), Some(&Value::Int(1)));
        let t = &doc[1];
        assert_eq!(t.args, [Value::String("Box".into())]);
        assert_eq!(t.children.len(), 3);
        assert_eq!(t.children[0].prop("default"), Some(&Value::Int(16)));
        assert_eq!(t.children[1].args, [Value::Bool(true)]);
        let node = &t.children[2];
        assert_eq!(node.prop("part"), Some(&Value::String("label".into())));
        assert!(node.prop("x").is_none());
        assert_eq!(node.children[0].name, "bind");
        assert_eq!(node.at, (6, 3));
    }

    #[test]
    fn strings_numbers_and_errors() {
        let doc = parse("a \"x\\n\\u{41}\" #\"raw \\n\"# 1.5e2 -3 0b101 1_000\n").unwrap();
        assert_eq!(
            doc[0].args,
            [
                Value::String("x\nA".into()),
                Value::String("raw \\n".into()),
                Value::Float(150.0),
                Value::Int(-3),
                Value::Int(5),
                Value::Int(1000),
            ]
        );
        let e = parse("a {\n  b \"open\n").unwrap_err();
        assert_eq!((e.line, e.col), (2, 10));
        assert!(parse("a true").is_err());
        assert!(parse("a 1.").is_err());
        assert!(parse("}").is_err());
        assert!(parse(&"a {".repeat(100)).is_err());
    }

    #[test]
    fn any_bytes_parse_or_fail_without_panic() {
        // a small fixed corpus of awkward inputs (the fuzz target covers the rest)
        for s in [
            "",
            "#",
            "\"",
            "#\"",
            "a /*",
            "a \\",
            "(",
            "a (t)1",
            "a 0x",
            "a -",
            "a b=",
            "/-",
            "a{}{}",
            "a\r\nb",
            "\u{FEFF}a",
            "a \"\\u{110000}\"",
            "a #\"\"\"\nx\n\"\"\"#",
        ] {
            let _ = parse(s);
        }
    }
}
