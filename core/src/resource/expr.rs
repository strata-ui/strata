//! The expression language of templates (spec 21.1, `when` and `bind`): identifiers,
//! literals, `! && || == != < <= > >= + - * / ? :`, parentheses and a fixed set of functions.
//! No side effects; parsing and evaluating are total (rule N6).

use std::fmt;

/// Expressions nested deeper than this are an error.
const MAX_DEPTH: usize = 64;

/// Longer expressions are an error.
const MAX_LEN: usize = 4096;

/// A value while evaluating.
#[derive(Clone, Debug, PartialEq)]
pub enum Val {
    /// A number.
    Num(f64),
    /// A boolean.
    Bool(bool),
    /// A string (also a theme token's name inside `token(...)`).
    Str(String),
    /// An sRGB color with straight alpha, channels 0..1.
    Color([f32; 4]),
    /// A length: value and `Unit` (enum value).
    Len(f32, u32),
}

impl Val {
    /// Truthiness: `false`, 0, NaN and the empty string are false.
    pub fn truthy(&self) -> bool {
        match self {
            Self::Bool(b) => *b,
            Self::Num(n) => *n != 0.0 && !n.is_nan(),
            Self::Str(s) => !s.is_empty(),
            Self::Color(_) | Self::Len(..) => true,
        }
    }
}

/// A value for `format`: numbers with at most two decimals and no trailing zeros, since
/// they come from f32 values (`0.3 * 100` shows `30`, not `30.000001192092896`).
fn format_val(v: &Val) -> String {
    match v {
        Val::Num(n) if n.is_finite() => {
            let s = format!("{n:.2}");
            let s = s.trim_end_matches('0').trim_end_matches('.');
            if s == "-0" {
                "0".to_owned()
            } else {
                s.to_owned()
            }
        }
        other => other.to_string(),
    }
}

impl fmt::Display for Val {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Num(n) => write!(f, "{n}"),
            Self::Bool(b) => write!(f, "{b}"),
            Self::Str(s) => f.write_str(s),
            Self::Color(c) => write!(f, "{c:?}"),
            Self::Len(v, u) => write!(f, "{v} ({u})"),
        }
    }
}

/// Binary operators.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Op {
    /// `&&`
    And,
    /// `||`
    Or,
    /// `==`
    Eq,
    /// `!=`
    Ne,
    /// `<`
    Lt,
    /// `<=`
    Le,
    /// `>`
    Gt,
    /// `>=`
    Ge,
    /// `+`
    Add,
    /// `-`
    Sub,
    /// `*`
    Mul,
    /// `/`
    Div,
}

/// A parsed expression.
#[derive(Clone, Debug, PartialEq)]
pub enum Expr {
    /// A literal.
    Lit(Val),
    /// A parameter, a state name, `mode` or `platform`.
    Ident(String),
    /// `!e`
    Not(Box<Expr>),
    /// `-e`
    Neg(Box<Expr>),
    /// `a op b`
    Bin(Op, Box<Expr>, Box<Expr>),
    /// `c ? a : b`
    Cond(Box<Expr>, Box<Expr>, Box<Expr>),
    /// `name(args)`
    Call(String, Vec<Expr>),
}

/// The functions an expression may call.
const FUNCTIONS: [&str; 11] = [
    "token", "icon", "mix", "alpha", "px", "percent", "min", "max", "clamp", "len", "format",
];

impl Expr {
    /// The identifiers the expression reads, each once.
    pub fn idents(&self, out: &mut Vec<String>) {
        match self {
            Self::Ident(n) => {
                if !out.contains(n) {
                    out.push(n.clone());
                }
            }
            Self::Lit(_) => {}
            Self::Not(e) | Self::Neg(e) => e.idents(out),
            Self::Bin(_, a, b) => {
                a.idents(out);
                b.idents(out);
            }
            Self::Cond(c, a, b) => {
                c.idents(out);
                a.idents(out);
                b.idents(out);
            }
            // `token(a/b)` and `icon(name)` name a token or icon, not a value
            Self::Call(name, args) => {
                let skip = usize::from(
                    matches!(name.as_str(), "token" | "icon")
                        && matches!(args.first(), Some(Self::Ident(_))),
                );
                args.iter().skip(skip).for_each(|a| a.idents(out));
            }
        }
    }

    /// When the expression only joins identifiers with `&&`, those identifiers.
    pub fn conjunction(&self) -> Option<Vec<String>> {
        match self {
            Self::Ident(n) => Some(vec![n.clone()]),
            Self::Bin(Op::And, a, b) => {
                let mut v = a.conjunction()?;
                v.extend(b.conjunction()?);
                Some(v)
            }
            _ => None,
        }
    }
}

/// A syntax error, at a character position of the expression.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParseError {
    /// Character position.
    pub at: usize,
    /// What is wrong.
    pub message: String,
}

/// Parses an expression.
///
/// # Errors
///
/// [`ParseError`] for any syntax problem.
pub fn parse(text: &str) -> Result<Expr, ParseError> {
    if text.len() > MAX_LEN {
        return Err(ParseError {
            at: 0,
            message: "expression too long".into(),
        });
    }
    let mut p = Parser {
        chars: text.chars().collect(),
        pos: 0,
        depth: 0,
        naming: false,
    };
    let e = p.cond()?;
    p.space();
    if p.pos < p.chars.len() {
        return Err(p.err("unexpected text"));
    }
    Ok(e)
}

struct Parser {
    chars: Vec<char>,
    pos: usize,
    depth: usize,
    /// Inside the name argument of `token(...)` or `icon(...)`: `/`, `-` and `.` belong to
    /// the name.
    naming: bool,
}

impl Parser {
    fn err(&self, m: &str) -> ParseError {
        ParseError {
            at: self.pos,
            message: m.into(),
        }
    }

    fn space(&mut self) {
        while self.chars.get(self.pos).is_some_and(|c| c.is_whitespace()) {
            self.pos += 1;
        }
    }

    fn eat(&mut self, s: &str) -> bool {
        self.space();
        let n = s.chars().count();
        if s.chars()
            .enumerate()
            .all(|(i, c)| self.chars.get(self.pos + i) == Some(&c))
        {
            self.pos += n;
            true
        } else {
            false
        }
    }

    fn deeper(&mut self) -> Result<(), ParseError> {
        self.depth += 1;
        if self.depth > MAX_DEPTH {
            return Err(self.err("expression nested too deeply"));
        }
        Ok(())
    }

    fn cond(&mut self) -> Result<Expr, ParseError> {
        self.deeper()?;
        let c = self.or()?;
        let e = if self.eat("?") {
            let a = self.cond()?;
            if !self.eat(":") {
                return Err(self.err("expected `:`"));
            }
            let b = self.cond()?;
            Expr::Cond(Box::new(c), Box::new(a), Box::new(b))
        } else {
            c
        };
        self.depth -= 1;
        Ok(e)
    }

    fn binary(
        &mut self,
        ops: &[(&str, Op)],
        next: fn(&mut Self) -> Result<Expr, ParseError>,
    ) -> Result<Expr, ParseError> {
        let mut left = next(self)?;
        // a long chain nests as deeply as parentheses do
        let mut chain = 0usize;
        'outer: loop {
            for (s, op) in ops {
                // `<` must not take the first character of `<=`
                if self.peek_op(s, ops) && self.eat(s) {
                    chain += 1;
                    if chain > MAX_DEPTH {
                        return Err(self.err("expression too long"));
                    }
                    let right = next(self)?;
                    left = Expr::Bin(*op, Box::new(left), Box::new(right));
                    continue 'outer;
                }
            }
            return Ok(left);
        }
    }

    fn peek_op(&mut self, s: &str, ops: &[(&str, Op)]) -> bool {
        self.space();
        let longer = ops
            .iter()
            .any(|(o, _)| o.len() > s.len() && o.starts_with(s) && self.at(o));
        !longer && self.at(s)
    }

    fn at(&self, s: &str) -> bool {
        s.chars()
            .enumerate()
            .all(|(i, c)| self.chars.get(self.pos + i) == Some(&c))
    }

    fn or(&mut self) -> Result<Expr, ParseError> {
        self.binary(&[("||", Op::Or)], Self::and)
    }

    fn and(&mut self) -> Result<Expr, ParseError> {
        self.binary(&[("&&", Op::And)], Self::equality)
    }

    fn equality(&mut self) -> Result<Expr, ParseError> {
        self.binary(&[("==", Op::Eq), ("!=", Op::Ne)], Self::compare)
    }

    fn compare(&mut self) -> Result<Expr, ParseError> {
        self.binary(
            &[("<=", Op::Le), (">=", Op::Ge), ("<", Op::Lt), (">", Op::Gt)],
            Self::sum,
        )
    }

    fn sum(&mut self) -> Result<Expr, ParseError> {
        self.binary(&[("+", Op::Add), ("-", Op::Sub)], Self::product)
    }

    fn product(&mut self) -> Result<Expr, ParseError> {
        self.binary(&[("*", Op::Mul), ("/", Op::Div)], Self::unary)
    }

    fn unary(&mut self) -> Result<Expr, ParseError> {
        self.deeper()?;
        let e = if self.peek_op("!", &[("!=", Op::Ne)]) && self.eat("!") {
            Expr::Not(Box::new(self.unary()?))
        } else if self.eat("-") {
            Expr::Neg(Box::new(self.unary()?))
        } else {
            self.primary()?
        };
        self.depth -= 1;
        Ok(e)
    }

    fn primary(&mut self) -> Result<Expr, ParseError> {
        self.space();
        let Some(&c) = self.chars.get(self.pos) else {
            return Err(self.err("expected a value"));
        };
        if c == '(' {
            self.pos += 1;
            let e = self.cond()?;
            if !self.eat(")") {
                return Err(self.err("expected `)`"));
            }
            return Ok(e);
        }
        if c == '\'' || c == '"' {
            self.pos += 1;
            let mut s = String::new();
            loop {
                match self.chars.get(self.pos) {
                    Some(&q) if q == c => {
                        self.pos += 1;
                        return Ok(Expr::Lit(Val::Str(s)));
                    }
                    Some(&ch) => {
                        s.push(ch);
                        self.pos += 1;
                    }
                    None => return Err(self.err("unclosed string")),
                }
            }
        }
        if c.is_ascii_digit() || c == '.' {
            let start = self.pos;
            while self
                .chars
                .get(self.pos)
                .is_some_and(|c| c.is_ascii_digit() || *c == '.')
            {
                self.pos += 1;
            }
            let text: String = self.chars[start..self.pos].iter().collect();
            let n: f64 = text.parse().map_err(|_| self.err("bad number"))?;
            return Ok(Expr::Lit(Val::Num(n)));
        }
        if c.is_alphabetic() || c == '_' {
            let start = self.pos;
            while self.chars.get(self.pos).is_some_and(|c| {
                c.is_alphanumeric() || *c == '_' || (self.naming && matches!(c, '/' | '-' | '.'))
            }) {
                self.pos += 1;
            }
            let name: String = self.chars[start..self.pos].iter().collect();
            match name.as_str() {
                "true" => return Ok(Expr::Lit(Val::Bool(true))),
                "false" => return Ok(Expr::Lit(Val::Bool(false))),
                _ => {}
            }
            if self.eat("(") {
                if !FUNCTIONS.contains(&name.as_str()) {
                    return Err(self.err("unknown function"));
                }
                let mut args = Vec::new();
                // `token(spacing/sm)`: a bare name is the argument's text
                if !self.eat(")") {
                    loop {
                        self.naming = args.is_empty() && matches!(name.as_str(), "token" | "icon");
                        let arg = self.cond();
                        self.naming = false;
                        args.push(arg?);
                        if self.eat(")") {
                            break;
                        }
                        if !self.eat(",") {
                            return Err(self.err("expected `,` or `)`"));
                        }
                    }
                }
                return Ok(Expr::Call(name, args));
            }
            return Ok(Expr::Ident(name));
        }
        Err(self.err("unexpected character"))
    }
}

/// What an expression reads its identifiers from.
pub trait Env {
    /// The value of a parameter, state, `mode` or `platform`; `None` if unknown.
    fn get(&self, name: &str) -> Option<Val>;
    /// The value of a theme token, if the style defines it.
    fn token(&self, name: &str) -> Option<Val>;
}

/// Evaluates an expression; anything that does not fit gives `None` (the binding keeps the
/// property's default).
pub fn eval(e: &Expr, env: &dyn Env) -> Option<Val> {
    eval_at(e, env, 0)
}

fn eval_at(e: &Expr, env: &dyn Env, depth: usize) -> Option<Val> {
    if depth > MAX_DEPTH * 2 {
        return None;
    }
    let ev = |x: &Expr| eval_at(x, env, depth + 1);
    Some(match e {
        Expr::Lit(v) => v.clone(),
        Expr::Ident(n) => env.get(n)?,
        Expr::Not(x) => Val::Bool(!ev(x)?.truthy()),
        Expr::Neg(x) => match ev(x)? {
            Val::Num(n) => Val::Num(-n),
            Val::Len(v, u) => Val::Len(-v, u),
            _ => return None,
        },
        Expr::Cond(c, a, b) => {
            if ev(c)?.truthy() {
                ev(a)?
            } else {
                ev(b)?
            }
        }
        Expr::Bin(Op::And, a, b) => Val::Bool(ev(a)?.truthy() && ev(b)?.truthy()),
        Expr::Bin(Op::Or, a, b) => Val::Bool(ev(a)?.truthy() || ev(b)?.truthy()),
        Expr::Bin(op, a, b) => binary(*op, ev(a)?, ev(b)?)?,
        Expr::Call(name, args) => call(name, args, env, depth)?,
    })
}

fn binary(op: Op, a: Val, b: Val) -> Option<Val> {
    use Val::{Bool, Len, Num, Str};
    Some(match (op, a, b) {
        (Op::Eq, a, b) => Bool(a == b),
        (Op::Ne, a, b) => Bool(a != b),
        (Op::Add, Str(a), b) => Str(format!("{a}{b}")),
        (op, Num(a), Num(b)) => match op {
            Op::Lt => Bool(a < b),
            Op::Le => Bool(a <= b),
            Op::Gt => Bool(a > b),
            Op::Ge => Bool(a >= b),
            Op::Add => Num(a + b),
            Op::Sub => Num(a - b),
            Op::Mul => Num(a * b),
            // a division by zero gives no value
            Op::Div if b == 0.0 => return None,
            Op::Div => Num(a / b),
            _ => return None,
        },
        (Op::Add | Op::Sub, Len(a, u), Len(b, w)) if u == w => {
            Len(if op == Op::Add { a + b } else { a - b }, u)
        }
        (Op::Mul, Len(a, u), Num(b)) | (Op::Mul, Num(b), Len(a, u)) =>
        {
            #[expect(clippy::cast_possible_truncation, reason = "lengths are f32")]
            Len(a * b as f32, u)
        }
        _ => return None,
    })
}

fn num(v: &Val) -> Option<f64> {
    match v {
        Val::Num(n) => Some(*n),
        _ => None,
    }
}

fn call(name: &str, args: &[Expr], env: &dyn Env, depth: usize) -> Option<Val> {
    let arg = |i: usize| args.get(i).and_then(|a| eval_at(a, env, depth + 1));
    // `token(a/b)` and `icon(name)`: an identifier argument is the name itself
    let name_arg = || match args.first()? {
        Expr::Ident(n) => Some(n.clone()),
        other => match eval_at(other, env, depth + 1)? {
            Val::Str(s) => Some(s),
            _ => None,
        },
    };
    #[expect(
        clippy::cast_possible_truncation,
        reason = "colors and lengths are f32"
    )]
    Some(match name {
        "token" => env.token(&name_arg()?)?,
        "icon" => Val::Str(name_arg()?),
        "px" => Val::Len(num(&arg(0)?)? as f32, crate::schema::enums::unit::PX),
        "percent" => Val::Len(num(&arg(0)?)? as f32, crate::schema::enums::unit::PERCENT),
        "min" => Val::Num(num(&arg(0)?)?.min(num(&arg(1)?)?)),
        "max" => Val::Num(num(&arg(0)?)?.max(num(&arg(1)?)?)),
        "clamp" => {
            let (x, a, b) = (num(&arg(0)?)?, num(&arg(1)?)?, num(&arg(2)?)?);
            if a > b || a.is_nan() || b.is_nan() {
                return None;
            }
            Val::Num(x.clamp(a, b))
        }
        "len" => match arg(0)? {
            #[expect(clippy::cast_precision_loss, reason = "string lengths are small")]
            Val::Str(s) => Val::Num(s.chars().count() as f64),
            _ => return None,
        },
        "alpha" => match (arg(0)?, num(&arg(1)?)?) {
            (Val::Color(mut c), a) => {
                c[3] = (a as f32).clamp(0.0, 1.0);
                Val::Color(c)
            }
            _ => return None,
        },
        "mix" => match (arg(0)?, arg(1)?, num(&arg(2)?)?) {
            (Val::Color(a), Val::Color(b), t) => {
                let t = (t as f32).clamp(0.0, 1.0);
                Val::Color([0, 1, 2, 3].map(|i| a[i] + (b[i] - a[i]) * t))
            }
            _ => return None,
        },
        "format" => {
            let Val::Str(pattern) = arg(0)? else {
                return None;
            };
            let mut out = String::new();
            let mut next = 1;
            let mut rest = pattern.as_str();
            while let Some(i) = rest.find("{}") {
                out.push_str(&rest[..i]);
                out.push_str(&arg(next).map(|v| format_val(&v)).unwrap_or_default());
                next += 1;
                rest = &rest[i + 2..];
            }
            out.push_str(rest);
            Val::Str(out)
        }
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    struct E;
    impl Env for E {
        fn get(&self, name: &str) -> Option<Val> {
            match name {
                "checked" => Some(Val::Bool(true)),
                "hover" => Some(Val::Bool(false)),
                "n" => Some(Val::Num(3.0)),
                "label" => Some(Val::Str("ab".into())),
                _ => None,
            }
        }
        fn token(&self, name: &str) -> Option<Val> {
            (name == "accent/default").then_some(Val::Color([0.0, 0.0, 1.0, 1.0]))
        }
    }

    fn run(s: &str) -> Option<Val> {
        eval(&parse(s).unwrap(), &E)
    }

    #[test]
    fn operators_functions_and_states() {
        assert_eq!(run("hover ? 1 : 0.5"), Some(Val::Num(0.5)));
        assert_eq!(run("!hover && checked"), Some(Val::Bool(true)));
        assert_eq!(run("n * 2 + 1 >= 7"), Some(Val::Bool(true)));
        assert_eq!(run("-(n - 5) / 2"), Some(Val::Num(1.0)));
        assert_eq!(run("len(label) + max(1, 2)"), Some(Val::Num(4.0)));
        assert_eq!(
            run("format('{} of {}', 1, n)"),
            Some(Val::Str("1 of 3".into()))
        );
        assert_eq!(
            run("alpha(token(accent/default), 0.5)"),
            Some(Val::Color([0.0, 0.0, 1.0, 0.5]))
        );
        assert_eq!(run("1 / 0"), None);
        assert_eq!(run("unknown"), None);
        assert_eq!(
            parse("checked && focus").unwrap().conjunction(),
            Some(vec!["checked".into(), "focus".into()])
        );
        assert_eq!(parse("checked || focus").unwrap().conjunction(), None);
    }

    #[test]
    fn syntax_errors_and_limits() {
        for bad in ["", "1 +", "(1", "a ? b", "nope(1)", "'x", "1 2", "#"] {
            assert!(parse(bad).is_err(), "{bad}");
        }
        assert!(parse(&"(".repeat(200)).is_err());
        assert!(parse(&"!".repeat(200)).is_err());
        assert!(parse(&"1+".repeat(3000)).is_err());
    }
}
