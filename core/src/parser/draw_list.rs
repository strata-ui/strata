//! The `DrawList` of a `canvas` (spec 14.7): decoding with bounded work, and encoding into a
//! self-contained form that `SET_DATA` stores.
//!
//! A draw list has no count: it is a sequence of commands up to the end of its entry, each a
//! `u32 op` followed by its arguments. `FILL_PAINT` and `TEXT` hold `DataRef`s into the data
//! area of their batch, which is gone after the batch; [`encode`] therefore appends what they
//! point to after an end mark (op 0, which no command uses), with offsets that count from the
//! start of the stored bytes. Decoding the stored bytes with themselves as the data area gives
//! back the same commands.

use super::formats::{Cursor, string_list, validate};
use super::{DataError, DataRef, resolve, utf8};
use crate::schema::DataFormat;
use crate::schema::enums::{fill_rule, stroke_cap, stroke_join};

/// The op codes of spec 14.7. The schema lists properties and buffer opcodes only; the
/// commands of this sub-format are defined by the spec table, as the kinds of a `PaintList`.
mod op {
    pub(super) const END: u32 = 0;
    pub(super) const BEGIN_PATH: u32 = 1;
    pub(super) const MOVE_TO: u32 = 2;
    pub(super) const LINE_TO: u32 = 3;
    pub(super) const QUAD_TO: u32 = 4;
    pub(super) const CUBIC_TO: u32 = 5;
    pub(super) const ARC_TO: u32 = 6;
    pub(super) const CLOSE: u32 = 7;
    pub(super) const RECT: u32 = 8;
    pub(super) const ROUNDED_RECT: u32 = 9;
    pub(super) const ELLIPSE: u32 = 10;
    pub(super) const FILL: u32 = 11;
    pub(super) const FILL_PAINT: u32 = 12;
    pub(super) const STROKE: u32 = 13;
    pub(super) const SAVE: u32 = 14;
    pub(super) const RESTORE: u32 = 15;
    pub(super) const TRANSFORM: u32 = 16;
    pub(super) const CLIP: u32 = 17;
    pub(super) const IMAGE: u32 = 18;
    pub(super) const TEXT: u32 = 19;
    pub(super) const SET_OPACITY: u32 = 20;
}

/// Coordinates, lengths and matrix entries must lie within this; smaller magnitudes than
/// [`MIN_COORD`] count as 0 (rule N6: kurbo divides arcs into a number of curves that grows
/// with their radius, and almost equal arc ends trip its checks; as for `path_data`).
pub const MAX_COORD: f32 = 1.0e6;

/// See [`MAX_COORD`].
pub const MIN_COORD: f32 = 1.0e-6;

/// Nesting of `SAVE` at most; a deeper `SAVE` ends the list with `LIMIT_EXCEEDED`.
pub const MAX_SAVE_DEPTH: usize = 64;

/// `CLIP`s in effect at the same time at most; one more ends the list with `LIMIT_EXCEEDED`.
pub const MAX_CLIPS: usize = 64;

/// Work one list may cost at most, in units: every command 1, every `FILL`, `FILL_PAINT`,
/// `STROKE` and `CLIP` the elements of the current path, every `FILL_PAINT` the bytes of its
/// paint list, every `TEXT` the bytes of its text and of its family list. A list that would
/// cost more ends with `LIMIT_EXCEEDED` (rule N6: bounded work per frame; the bytes also bound
/// the copies the decoded and the stored list keep).
pub const MAX_WORK: usize = 1 << 22;

/// Largest text size of `TEXT`, as for `font_size`.
const MAX_TEXT_SIZE: f32 = 4096.0;

/// One decoded command. Colors are straight-alpha sRGB, held to 0..1 (spec 04.1).
#[derive(Clone, Debug, PartialEq)]
pub enum DrawOp {
    /// Starts a new, empty path.
    BeginPath,
    /// Starts a subpath at x, y.
    MoveTo([f32; 2]),
    /// A line to x, y.
    LineTo([f32; 2]),
    /// A quadratic curve: control point, end point.
    QuadTo([f32; 4]),
    /// A cubic curve: two control points, end point.
    CubicTo([f32; 6]),
    /// An elliptical arc to `to`, as in SVG.
    ArcTo {
        /// Radii x and y.
        radii: [f32; 2],
        /// Rotation of the x axis in degrees.
        rotation: f32,
        /// Take the larger arc.
        large: bool,
        /// Sweep in the positive angle direction.
        sweep: bool,
        /// End point.
        to: [f32; 2],
    },
    /// Closes the current subpath.
    Close,
    /// Adds a rectangle x, y, w, h.
    Rect([f32; 4]),
    /// Adds a rounded rectangle x, y, w, h and radii top-left, top-right, bottom-right,
    /// bottom-left.
    RoundedRect([f32; 8]),
    /// Adds an ellipse: center x, y and radii x, y.
    Ellipse([f32; 4]),
    /// Fills the path with a color.
    Fill {
        /// The color.
        color: [f32; 4],
        /// `FillRule evenodd`.
        even_odd: bool,
    },
    /// Fills the path with the one entry of a `PaintList` (spec 04.4), kept as its bytes.
    FillPaint {
        /// The `PaintList`, validated, with exactly one entry.
        paint: Vec<u8>,
        /// `FillRule evenodd`.
        even_odd: bool,
    },
    /// Strokes the path.
    Stroke {
        /// The color.
        color: [f32; 4],
        /// Line width.
        width: f32,
        /// `StrokeCap`.
        cap: u32,
        /// `StrokeJoin`.
        join: u32,
        /// Miter limit.
        miter_limit: f32,
    },
    /// Saves transform, opacity and clip.
    Save,
    /// Restores what the matching `SAVE` saved.
    Restore,
    /// Appends an affine matrix a, b, c, d, e, f.
    Transform([f32; 6]),
    /// Clips to the current path.
    Clip {
        /// `FillRule evenodd`.
        even_odd: bool,
    },
    /// Draws an image resource into x, y, w, h.
    Image {
        /// The resource ID.
        resource: u32,
        /// x, y, w, h.
        rect: [f32; 4],
        /// Opacity 0..1.
        opacity: f32,
    },
    /// Draws one line of text.
    Text {
        /// The text.
        text: String,
        /// Start x and baseline y.
        origin: [f32; 2],
        /// Size in px.
        size: f32,
        /// The color.
        color: [f32; 4],
        /// Weight 1..1000.
        weight: u32,
        /// Font families, first choice first.
        families: Vec<String>,
    },
    /// Opacity of the following draw commands until `RESTORE`, 0..1.
    SetOpacity(f32),
}

/// Why decoding stopped or skipped a command: the index of the command (counting from 0) and
/// what was wrong.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Problem {
    /// Index of the command.
    pub index: u32,
    /// Its op code.
    pub op: u32,
    /// What was wrong.
    pub kind: ProblemKind,
}

/// What was wrong with a command.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProblemKind {
    /// The list ends here: an unknown op, missing arguments, a reference outside the data
    /// area or a limit. The rest of the list is not evaluated (spec 14.7).
    End(DataError),
    /// An argument is out of range (`INVALID_VALUE`); the command is skipped.
    Invalid,
}

/// A decoded list.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Decoded {
    /// The commands that are drawn, in order.
    pub ops: Vec<DrawOp>,
    /// Where the list ended early, if it did.
    pub end: Option<Problem>,
    /// The first command that was skipped, if any.
    pub skipped: Option<Problem>,
}

impl Decoded {
    /// The one problem to report: where the list ended, else the first skipped command.
    pub fn problem(&self) -> Option<Problem> {
        self.end.or(self.skipped)
    }
}

/// A number of a coordinate, length or matrix: finite and within [`MAX_COORD`]; magnitudes
/// below [`MIN_COORD`] become 0.
fn coord(v: f32) -> Option<f32> {
    if !v.is_finite() || v.abs() > MAX_COORD {
        None
    } else if v.abs() < MIN_COORD {
        Some(0.0)
    } else {
        Some(v)
    }
}

fn coords<const N: usize>(raw: [f32; N]) -> Option<[f32; N]> {
    let mut out = [0.0; N];
    for (o, v) in out.iter_mut().zip(raw) {
        *o = coord(v)?;
    }
    Some(out)
}

/// A color: finite components, held to 0..1 (spec 04.1).
fn color(raw: [f32; 4]) -> Option<[f32; 4]> {
    raw.iter()
        .all(|v| v.is_finite())
        .then(|| raw.map(|v| v.clamp(0.0, 1.0)))
}

/// An opacity: finite, held to 0..1.
fn opacity(v: f32) -> Option<f32> {
    v.is_finite().then(|| v.clamp(0.0, 1.0))
}

fn rule(v: u32) -> Option<bool> {
    match v {
        fill_rule::NONZERO => Some(false),
        fill_rule::EVENODD => Some(true),
        _ => None,
    }
}

fn flag(v: u32) -> Option<bool> {
    match v {
        0 => Some(false),
        1 => Some(true),
        _ => None,
    }
}

fn floats<const N: usize>(c: &mut Cursor<'_>) -> Result<[f32; N], DataError> {
    let mut out = [0.0; N];
    for v in &mut out {
        *v = c.f32()?;
    }
    Ok(out)
}

/// What the decoder tracks to keep the list balanced and its work bounded.
struct State {
    /// `CLIP`s per `SAVE` level; the bottom entry is the list itself.
    clips: Vec<usize>,
    /// Path elements since the last `BEGIN_PATH`.
    path: usize,
    /// Work so far, see [`MAX_WORK`].
    work: usize,
}

/// Decodes a list the app sent: `entry`, whose `DataRef`s point into `area`. Total: any input
/// gives a result, the work is bounded by the input length and [`MAX_WORK`].
pub fn decode(entry: &[u8], area: &[u8]) -> Decoded {
    decode_with(entry, area, false)
}

/// Decodes a list [`encode`] made: its references point into itself and op 0 ends it.
pub fn decode_stored(bytes: &[u8]) -> Decoded {
    decode_with(bytes, bytes, true)
}

fn decode_with(entry: &[u8], area: &[u8], end_mark: bool) -> Decoded {
    let mut c = Cursor::new(entry);
    let mut out = Decoded::default();
    let mut st = State {
        clips: vec![0],
        path: 0,
        work: 0,
    };
    let mut index = 0u32;
    while c.remaining() > 0 {
        let code = c.u32();
        let problem = |op, kind| Problem { index, op, kind };
        let result = match code {
            Ok(op::END) if end_mark => break,
            Ok(code) => command(code, &mut c, area, &mut st).map_err(|e| (code, e)),
            Err(e) => Err((op::END, e)),
        };
        match result {
            Ok(Some(cmd)) => out.ops.push(cmd),
            Ok(None) => {
                let code = code.unwrap_or(op::END);
                out.skipped
                    .get_or_insert(problem(code, ProblemKind::Invalid));
            }
            Err((code, e)) => {
                out.end = Some(problem(code, ProblemKind::End(e)));
                break;
            }
        }
        index = index.saturating_add(1);
    }
    out
}

/// Decodes one command after its op code. `Ok(None)`: skipped for an invalid argument.
fn command(
    code: u32,
    c: &mut Cursor<'_>,
    area: &[u8],
    st: &mut State,
) -> Result<Option<DrawOp>, DataError> {
    st.work = st.work.saturating_add(1);
    if st.work > MAX_WORK {
        return Err(DataError::Limit);
    }
    // path commands grow the current path; the limit is the work it costs to paint it
    let grow = |st: &mut State, n: usize| st.path = st.path.saturating_add(n);
    let painted = |st: &mut State| charge(st, st.path);
    let cmd = match code {
        op::BEGIN_PATH => {
            st.path = 0;
            Some(DrawOp::BeginPath)
        }
        op::MOVE_TO => coords(floats::<2>(c)?).map(DrawOp::MoveTo),
        op::LINE_TO => coords(floats::<2>(c)?).map(DrawOp::LineTo),
        op::QUAD_TO => coords(floats::<4>(c)?).map(DrawOp::QuadTo),
        op::CUBIC_TO => coords(floats::<6>(c)?).map(DrawOp::CubicTo),
        op::ARC_TO => {
            let [rx, ry, rotation] = floats::<3>(c)?;
            let (large, sweep) = (c.u32()?, c.u32()?);
            let to = floats::<2>(c)?;
            match (
                coords([rx, ry, rotation]),
                flag(large),
                flag(sweep),
                coords(to),
            ) {
                (Some([rx, ry, rotation]), Some(large), Some(sweep), Some(to)) => {
                    Some(DrawOp::ArcTo {
                        radii: [rx, ry],
                        rotation,
                        large,
                        sweep,
                        to,
                    })
                }
                _ => None,
            }
        }
        op::CLOSE => Some(DrawOp::Close),
        op::RECT => coords(floats::<4>(c)?).map(DrawOp::Rect),
        op::ROUNDED_RECT => coords(floats::<8>(c)?)
            .filter(|v| v[4..].iter().all(|r| *r >= 0.0))
            .map(DrawOp::RoundedRect),
        op::ELLIPSE => coords(floats::<4>(c)?)
            .filter(|v| v[2] >= 0.0 && v[3] >= 0.0)
            .map(DrawOp::Ellipse),
        op::FILL => {
            let rgba = floats::<4>(c)?;
            let even_odd = rule(c.u32()?);
            painted(st)?;
            color(rgba)
                .zip(even_odd)
                .map(|(color, even_odd)| DrawOp::Fill { color, even_odd })
        }
        op::FILL_PAINT => {
            let paint = resolve(area, c.data_ref()?)?;
            let even_odd = rule(c.u32()?);
            painted(st)?;
            charge(st, paint.len())?;
            // exactly one valid entry (spec 14.7)
            let one = Cursor::new(paint).u32().ok() == Some(1)
                && validate(DataFormat::PaintList, paint, area).is_ok();
            even_odd.filter(|_| one).map(|even_odd| DrawOp::FillPaint {
                paint: paint.to_vec(),
                even_odd,
            })
        }
        op::STROKE => {
            let rgba = floats::<4>(c)?;
            let width = c.f32()?;
            let (cap, join) = (c.u32()?, c.u32()?);
            let miter_limit = c.f32()?;
            painted(st)?;
            let caps = [stroke_cap::BUTT, stroke_cap::ROUND, stroke_cap::SQUARE];
            let joins = [stroke_join::MITER, stroke_join::ROUND, stroke_join::BEVEL];
            match (color(rgba), coord(width), coord(miter_limit)) {
                (Some(color), Some(width), Some(miter_limit))
                    if width >= 0.0
                        && miter_limit >= 0.0
                        && caps.contains(&cap)
                        && joins.contains(&join) =>
                {
                    Some(DrawOp::Stroke {
                        color,
                        width,
                        cap,
                        join,
                        miter_limit,
                    })
                }
                _ => None,
            }
        }
        op::SAVE => {
            if st.clips.len() > MAX_SAVE_DEPTH {
                return Err(DataError::Limit);
            }
            st.clips.push(0);
            Some(DrawOp::Save)
        }
        op::RESTORE => {
            // a RESTORE without its SAVE is skipped
            (st.clips.len() > 1).then(|| {
                st.clips.pop();
                DrawOp::Restore
            })
        }
        op::TRANSFORM => coords(floats::<6>(c)?).map(DrawOp::Transform),
        op::CLIP => {
            let even_odd = rule(c.u32()?);
            painted(st)?;
            match even_odd {
                Some(even_odd) => {
                    if st.clips.iter().sum::<usize>() >= MAX_CLIPS {
                        return Err(DataError::Limit);
                    }
                    if let Some(top) = st.clips.last_mut() {
                        *top += 1;
                    }
                    Some(DrawOp::Clip { even_odd })
                }
                None => None,
            }
        }
        op::IMAGE => {
            let resource = c.u32()?;
            let rect = floats::<4>(c)?;
            let alpha = c.f32()?;
            coords(rect)
                .zip(opacity(alpha))
                .map(|(rect, opacity)| DrawOp::Image {
                    resource,
                    rect,
                    opacity,
                })
        }
        op::TEXT => text(c, area, st)?,
        op::SET_OPACITY => opacity(c.f32()?).map(DrawOp::SetOpacity),
        _ => return Err(DataError::Malformed),
    };
    match &cmd {
        Some(DrawOp::MoveTo(_) | DrawOp::LineTo(_) | DrawOp::QuadTo(_) | DrawOp::CubicTo(_)) => {
            grow(st, 1);
        }
        // an arc becomes cubic curves: kurbo makes ceil((1.1163 r / tol)^(1/6) * sweep / 2 pi)
        // of them, at most 24 for radii up to about 1.4e6 (after SVG radius scaling) and the
        // renderer's tolerance of 0.01; a rectangle five elements, an ellipse and a rounded
        // rectangle at most ten
        Some(DrawOp::ArcTo { .. }) => grow(st, 24),
        Some(DrawOp::Close) => grow(st, 1),
        Some(DrawOp::Rect(_)) => grow(st, 5),
        Some(DrawOp::RoundedRect(_) | DrawOp::Ellipse(_)) => grow(st, 10),
        _ => {}
    }
    Ok(cmd)
}

/// Adds `n` units of work; `LIMIT_EXCEEDED` once the list costs more than [`MAX_WORK`].
fn charge(st: &mut State, n: usize) -> Result<(), DataError> {
    st.work = st.work.saturating_add(n);
    if st.work > MAX_WORK {
        Err(DataError::Limit)
    } else {
        Ok(())
    }
}

/// `TEXT`: the text and the family list are references into `area`.
fn text(c: &mut Cursor<'_>, area: &[u8], st: &mut State) -> Result<Option<DrawOp>, DataError> {
    let content = resolve(area, c.data_ref()?)?;
    // charged before it is checked, so a large text shared by many commands is not copied
    // or checked again and again
    charge(st, content.len())?;
    let content = utf8(content)?;
    let origin = floats::<2>(c)?;
    let size = c.f32()?;
    let rgba = floats::<4>(c)?;
    let weight = c.u32()?;
    let families = resolve(area, c.data_ref()?)?;
    charge(st, families.len())?;
    let families = if families.is_empty() {
        Vec::new()
    } else {
        string_list(&mut Cursor::new(families))?
            .into_iter()
            .map(str::to_owned)
            .collect()
    };
    let usable = size.is_finite() && size > 0.0 && size <= MAX_TEXT_SIZE;
    Ok(match (coords(origin), color(rgba)) {
        (Some(origin), Some(color)) if usable && (1..=1000).contains(&weight) => {
            Some(DrawOp::Text {
                text: content.to_owned(),
                origin,
                size,
                color,
                weight,
                families,
            })
        }
        _ => None,
    })
}

fn put(out: &mut Vec<u8>, words: &[u32]) {
    for w in words {
        out.extend(w.to_le_bytes());
    }
}

fn put_f(out: &mut Vec<u8>, values: &[f32]) {
    for v in values {
        out.extend(v.to_bits().to_le_bytes());
    }
}

fn rule_value(even_odd: bool) -> u32 {
    if even_odd {
        fill_rule::EVENODD
    } else {
        fill_rule::NONZERO
    }
}

/// Encodes `ops` self-contained: the commands, then, if any command refers to bytes, an end
/// mark and those bytes (each padded to 4), with `DataRef`s counting from the start.
///
/// # Errors
///
/// [`DataError::Limit`] when the result would not fit 32-bit offsets.
pub fn encode(ops: &[DrawOp]) -> Result<Vec<u8>, DataError> {
    let mut out = Vec::new();
    // (position of the DataRef in `out`, bytes it points to)
    let mut refs: Vec<(usize, Vec<u8>)> = Vec::new();
    for cmd in ops {
        match cmd {
            DrawOp::BeginPath => put(&mut out, &[op::BEGIN_PATH]),
            DrawOp::MoveTo(p) => {
                put(&mut out, &[op::MOVE_TO]);
                put_f(&mut out, p);
            }
            DrawOp::LineTo(p) => {
                put(&mut out, &[op::LINE_TO]);
                put_f(&mut out, p);
            }
            DrawOp::QuadTo(p) => {
                put(&mut out, &[op::QUAD_TO]);
                put_f(&mut out, p);
            }
            DrawOp::CubicTo(p) => {
                put(&mut out, &[op::CUBIC_TO]);
                put_f(&mut out, p);
            }
            DrawOp::ArcTo {
                radii,
                rotation,
                large,
                sweep,
                to,
            } => {
                put(&mut out, &[op::ARC_TO]);
                put_f(&mut out, &[radii[0], radii[1], *rotation]);
                put(&mut out, &[u32::from(*large), u32::from(*sweep)]);
                put_f(&mut out, to);
            }
            DrawOp::Close => put(&mut out, &[op::CLOSE]),
            DrawOp::Rect(r) => {
                put(&mut out, &[op::RECT]);
                put_f(&mut out, r);
            }
            DrawOp::RoundedRect(r) => {
                put(&mut out, &[op::ROUNDED_RECT]);
                put_f(&mut out, r);
            }
            DrawOp::Ellipse(e) => {
                put(&mut out, &[op::ELLIPSE]);
                put_f(&mut out, e);
            }
            DrawOp::Fill { color, even_odd } => {
                put(&mut out, &[op::FILL]);
                put_f(&mut out, color);
                put(&mut out, &[rule_value(*even_odd)]);
            }
            DrawOp::FillPaint { paint, even_odd } => {
                put(&mut out, &[op::FILL_PAINT]);
                refs.push((out.len(), paint.clone()));
                put(&mut out, &[0, 0, rule_value(*even_odd)]);
            }
            DrawOp::Stroke {
                color,
                width,
                cap,
                join,
                miter_limit,
            } => {
                put(&mut out, &[op::STROKE]);
                put_f(&mut out, color);
                put_f(&mut out, &[*width]);
                put(&mut out, &[*cap, *join]);
                put_f(&mut out, &[*miter_limit]);
            }
            DrawOp::Save => put(&mut out, &[op::SAVE]),
            DrawOp::Restore => put(&mut out, &[op::RESTORE]),
            DrawOp::Transform(m) => {
                put(&mut out, &[op::TRANSFORM]);
                put_f(&mut out, m);
            }
            DrawOp::Clip { even_odd } => put(&mut out, &[op::CLIP, rule_value(*even_odd)]),
            DrawOp::Image {
                resource,
                rect,
                opacity,
            } => {
                put(&mut out, &[op::IMAGE, *resource]);
                put_f(&mut out, rect);
                put_f(&mut out, &[*opacity]);
            }
            DrawOp::Text {
                text,
                origin,
                size,
                color,
                weight,
                families,
            } => {
                put(&mut out, &[op::TEXT]);
                refs.push((out.len(), text.as_bytes().to_vec()));
                put(&mut out, &[0, 0]);
                put_f(&mut out, origin);
                put_f(&mut out, &[*size]);
                put_f(&mut out, color);
                put(&mut out, &[*weight]);
                if !families.is_empty() {
                    refs.push((out.len(), super::formats::encode_string_list(families)));
                }
                put(&mut out, &[0, 0]);
            }
            DrawOp::SetOpacity(o) => {
                put(&mut out, &[op::SET_OPACITY]);
                put_f(&mut out, &[*o]);
            }
        }
    }
    if refs.iter().any(|(_, bytes)| !bytes.is_empty()) {
        put(&mut out, &[op::END]);
    }
    for (at, bytes) in refs {
        if bytes.is_empty() {
            continue;
        }
        let r = DataRef {
            offset: u32::try_from(out.len()).map_err(|_| DataError::Limit)?,
            length: u32::try_from(bytes.len()).map_err(|_| DataError::Limit)?,
        };
        out.extend_from_slice(&bytes);
        out.resize(out.len().next_multiple_of(4), 0);
        let mut word = |k: usize, v: u32| {
            if let Some(slot) = out.get_mut(at + k..at + k + 4) {
                slot.copy_from_slice(&v.to_le_bytes());
            }
        };
        word(0, r.offset);
        word(4, r.length);
    }
    Ok(out)
}

#[cfg(test)]
mod tests;
