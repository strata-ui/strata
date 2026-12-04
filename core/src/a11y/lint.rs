//! Lint checks (spec 18.6): interactive nodes without a role or a name, text with too
//! little contrast, hit areas below 24 × 24 px and focusable nodes that cannot be reached.
//!
//! The checks read the node tree through [`Source`] like the semantics tree does; the kernel
//! adds the orphan check and turns findings into diagnostics once per node.

use super::{MAX_DEPTH, Source, effective_role, name_of};
use crate::schema::enums::{focusable, role, state_mask};
use crate::schema::{NodeType, prop};

/// Smallest interactive area per side in px (WCAG 2.2 target size, minimum).
const MIN_TARGET: f32 = 24.0;

/// What a lint check found.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Lint {
    /// `LINT_MISSING_ROLE`.
    MissingRole,
    /// `LINT_MISSING_LABEL`.
    MissingLabel,
    /// `LINT_LOW_CONTRAST`.
    LowContrast,
    /// `LINT_SMALL_TARGET`.
    SmallTarget,
    /// `LINT_FOCUS_UNREACHABLE`.
    FocusUnreachable,
    /// `LINT_ORPHAN_NODE` (found by the kernel, which knows the roots).
    Orphan,
}

impl Lint {
    /// The lint as one bit, for the kernel's per-node bookkeeping.
    #[must_use]
    pub fn bit(self) -> u8 {
        1 << (self as u8)
    }
}

/// One finding: the node, the check and a message.
#[derive(Clone, Debug, PartialEq)]
pub struct Finding {
    /// The node.
    pub node: u32,
    /// The check.
    pub lint: Lint,
    /// What is wrong, for the diagnostic.
    pub message: String,
}

fn f32_of(w: [u32; 4], i: usize) -> f32 {
    f32::from_bits(w[i])
}

fn color(w: [u32; 4]) -> [f32; 4] {
    [0, 1, 2, 3].map(|i| {
        let c = f32_of(w, i);
        if c.is_finite() {
            c.clamp(0.0, 1.0)
        } else {
            0.0
        }
    })
}

/// `top` drawn over the opaque `below`.
fn over(top: [f32; 4], below: [f32; 4]) -> [f32; 4] {
    let a = top[3];
    [
        top[0] * a + below[0] * (1.0 - a),
        top[1] * a + below[1] * (1.0 - a),
        top[2] * a + below[2] * (1.0 - a),
        1.0,
    ]
}

/// WCAG 2.2 contrast ratio of two opaque sRGB colors.
#[must_use]
pub fn contrast(a: [f32; 4], b: [f32; 4]) -> f32 {
    let lum = |c: [f32; 4]| {
        let ch = |v: f32| {
            if v <= 0.040_45 {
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

/// The lint findings in the tree below `root`. `backdrop` is what lies behind the root
/// (`None`: unknown, a transparent window); contrast is only checked where an opaque
/// background is known.
#[must_use]
pub fn check(src: &dyn Source, root: u32, backdrop: Option<[f32; 4]>) -> Vec<Finding> {
    let mut out = Vec::new();
    // node, the opaque color behind it, the product of the opacities above, shown, depth
    let mut stack = vec![(root, backdrop, 1.0_f32, true, 0usize)];
    while let Some((id, behind, alpha, shown, depth)) = stack.pop() {
        if depth > MAX_DEPTH {
            continue;
        }
        let shown = shown && src.fixed(id, prop::VISIBLE)[0] != 0;
        let opacity = f32_of(src.fixed(id, prop::OPACITY), 0);
        let alpha = alpha
            * if opacity.is_finite() {
                opacity.clamp(0.0, 1.0)
            } else {
                1.0
            };
        let mut own = color(src.fixed(id, prop::BACKGROUND_COLOR));
        own[3] *= alpha;
        let bg = match behind {
            Some(b) => Some(over(own, b)),
            None if own[3] >= 1.0 => Some(own),
            None => None,
        };
        if !src.internal(id) {
            check_interactive(src, id, shown, &mut out);
        }
        if src.node_type(id) == Some(NodeType::Text)
            && shown
            && let Some(bg) = bg
        {
            check_contrast(src, id, bg, alpha, &mut out);
        }
        for child in src.children(id).into_iter().rev() {
            stack.push((child, bg, alpha, shown, depth + 1));
        }
    }
    out
}

/// Role, name, target size and reachability of a focusable or activatable node.
fn check_interactive(src: &dyn Source, id: u32, shown: bool, out: &mut Vec<Finding>) {
    let focus = src.focus_mode(id) != focusable::NONE;
    let activatable = src.fixed(id, prop::ACTIVATABLE)[0] != 0;
    if !focus && !activatable {
        return;
    }
    let mut add = |lint: Lint, message: String| {
        out.push(Finding {
            node: id,
            lint,
            message,
        });
    };
    let r = effective_role(src, id);
    if activatable && matches!(r, role::GENERIC | role::NONE) {
        add(
            Lint::MissingRole,
            format!("node {id}: activatable without a role"),
        );
    }
    if r != role::NONE && name_of(src, id).trim().is_empty() {
        add(
            Lint::MissingLabel,
            format!("node {id}: interactive without an accessible name"),
        );
    }
    let rect = src.rect(id).filter(|r| r.width > 0.0 && r.height > 0.0);
    let disabled = src.states(id) & state_mask::DISABLED != 0;
    if focus && (disabled || !shown || rect.is_none()) {
        add(
            Lint::FocusUnreachable,
            format!("node {id}: focusable but hidden or disabled"),
        );
    }
    // the hit area: the border box grown by `hit_slop` (top, right, bottom, left)
    let slop = src.fixed(id, prop::HIT_SLOP).map(|w| {
        let v = f32::from_bits(w);
        if v.is_finite() { v } else { 0.0 }
    });
    if let Some(rect) = rect.filter(|_| shown) {
        let (w, h) = (
            rect.width + slop[1] + slop[3],
            rect.height + slop[0] + slop[2],
        );
        if w < MIN_TARGET || h < MIN_TARGET {
            add(
                Lint::SmallTarget,
                format!("node {id}: interactive area {w}x{h} px is below 24x24"),
            );
        }
    }
}

/// Text contrast against the background behind it (WCAG 2.2 AA).
fn check_contrast(src: &dyn Source, id: u32, bg: [f32; 4], alpha: f32, out: &mut Vec<Finding>) {
    if src.content(id).is_none_or(|t| t.trim().is_empty()) || src.rect(id).is_none() {
        return;
    }
    let mut fg = color(src.fixed(id, prop::COLOR));
    fg[3] *= alpha;
    let fg = over(fg, bg);
    let size = f32_of(src.fixed(id, prop::FONT_SIZE), 0);
    let weight = f32_of(src.fixed(id, prop::FONT_WEIGHT), 0);
    // large text: 24 px, or 18.66 px bold
    let large = size >= 24.0 || (size >= 18.66 && weight >= 700.0);
    let wanted = if large { 3.0 } else { 4.5 };
    let ratio = contrast(fg, bg);
    if ratio < wanted {
        out.push(Finding {
            node: id,
            lint: Lint::LowContrast,
            message: format!("node {id}: text contrast {ratio:.2}:1 is below {wanted}:1"),
        });
    }
}

#[cfg(test)]
mod tests {
    use super::contrast;

    #[test]
    fn contrast_follows_wcag() {
        let white = [1.0; 4];
        let black = [0.0, 0.0, 0.0, 1.0];
        assert!((contrast(white, black) - 21.0).abs() < 0.01);
        assert!((contrast(white, white) - 1.0).abs() < 0.01);
        // #767676 on white is the classic 4.54:1
        let grey = [f32::from(0x76_u8) / 255.0; 3];
        let grey = [grey[0], grey[1], grey[2], 1.0];
        assert!((contrast(grey, white) - 4.54).abs() < 0.02);
    }
}
