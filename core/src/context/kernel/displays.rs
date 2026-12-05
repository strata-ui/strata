//! Displays and saved window geometry (spec 09.3 `monitors` and `window_geometry`, spec 06
//! `WINDOW_RESTORE_GEOMETRY`, spec 08 `MONITORS_CHANGED`).

use super::{D, Diagnostic, Kernel, diag};
use crate::context::events::{Event, Payload, PayloadWriter};
use crate::parser::{Batch, Record};
use crate::platform::monitors::Monitor;
use crate::schema::enums::{query_status, window_state};
use crate::schema::{NodeId, NodeType, event_type, query_kind};

/// The geometry blob (spec 16): "SWG1" (little-endian), x, y, width, height, `WindowState`,
/// display ID and that display's bounds.
const MAGIC: u32 = u32::from_le_bytes(*b"SWG1");
/// Bytes of a geometry blob.
const BLOB_LEN: usize = 44;
/// Larger windows are not restored: a blob with such values is damaged.
const MAX_EXTENT: f32 = 100_000.0;

/// A window geometry as saved and restored.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Geometry {
    /// Outer position in desktop coordinates; NaN lets the platform place the window.
    pub(super) position: [f32; 2],
    /// Content size.
    pub(super) size: [f32; 2],
    /// Enum `WindowState`; never minimized.
    pub(super) state: u32,
    /// The display it was on, 0 when unknown.
    display: u32,
    /// That display's bounds when it was saved.
    display_bounds: [f32; 4],
    /// Not in the blob: the scale of the display a restore places the window on, so the
    /// platform can put it there in physical px (see [`Monitor`] on the coordinates).
    pub(super) target_scale: Option<f32>,
}

impl Geometry {
    fn encode(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(BLOB_LEN);
        out.extend(MAGIC.to_le_bytes());
        for f in [
            self.position[0],
            self.position[1],
            self.size[0],
            self.size[1],
        ] {
            out.extend(f.to_le_bytes());
        }
        out.extend(self.state.to_le_bytes());
        out.extend(self.display.to_le_bytes());
        for f in self.display_bounds {
            out.extend(f.to_le_bytes());
        }
        out
    }

    /// Reads a blob; `None` for anything that is not one this core wrote (spec 26.2: total).
    fn decode(bytes: &[u8]) -> Option<Self> {
        if bytes.len() != BLOB_LEN {
            return None;
        }
        let word = |i: usize| {
            let b = bytes.get(i * 4..i * 4 + 4)?;
            Some(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
        };
        let float = |i: usize| word(i).map(f32::from_bits);
        if word(0)? != MAGIC {
            return None;
        }
        let position = [float(1)?, float(2)?];
        let size = [float(3)?, float(4)?];
        let state = word(5)?;
        let display = word(6)?;
        let display_bounds = [float(7)?, float(8)?, float(9)?, float(10)?];
        // NaN position: placed by the platform; both coordinates or none
        let placed = position
            .iter()
            .all(|p| p.is_finite() && p.abs() <= MAX_EXTENT);
        let unplaced = position.iter().all(|p| p.is_nan());
        let sized = size
            .iter()
            .all(|s| s.is_finite() && *s > 0.0 && *s <= MAX_EXTENT);
        let bounded = display_bounds
            .iter()
            .all(|b| b.is_finite() && b.abs() <= MAX_EXTENT);
        let states = [
            window_state::NORMAL,
            window_state::MAXIMIZED,
            window_state::FULLSCREEN,
        ];
        ((placed || unplaced) && sized && bounded && states.contains(&state)).then_some(Self {
            position,
            size,
            state,
            display,
            display_bounds,
            target_scale: None,
        })
    }
}

/// spec 04.4 `MonitorList`.
fn monitor_list(list: &[Monitor]) -> Payload {
    let mut w = PayloadWriter::default();
    w.u32(u32::try_from(list.len()).unwrap_or(0));
    for m in list {
        w.u32(m.id);
        for f in m.bounds.into_iter().chain(m.work_area) {
            w.f32(f);
        }
        w.f32(m.scale).f32(m.refresh_hz).u32(u32::from(m.primary));
        w.data_ref(m.name.as_bytes());
    }
    w.finish()
}

/// Whether `rect` (x, y, width, height) contains the point.
fn contains(rect: [f32; 4], point: [f32; 2]) -> bool {
    point[0] >= rect[0]
        && point[1] >= rect[1]
        && point[0] < rect[0] + rect[2]
        && point[1] < rect[1] + rect[3]
}

/// `geometry` moved and shrunk so that it lies fully in `area` (spec 06: on the primary
/// display when its own is gone).
fn fit_into(mut g: Geometry, area: [f32; 4]) -> Geometry {
    g.size = [g.size[0].min(area[2]), g.size[1].min(area[3])];
    let x = if g.position[0].is_finite() {
        g.position[0]
    } else {
        area[0]
    };
    let y = if g.position[1].is_finite() {
        g.position[1]
    } else {
        area[1]
    };
    // min, then max: rounding may put the far edge a hair before the near one, where
    // `clamp` would panic
    g.position = [
        x.min(area[0] + area[2] - g.size[0]).max(area[0]),
        y.min(area[1] + area[3] - g.size[1]).max(area[1]),
    ];
    g
}

impl Kernel {
    /// `monitors` (spec 09.3): answered from the platform's last report. Before the first
    /// report of a platform that sends one the query waits for it (false: no answer yet).
    pub(super) fn monitors_query(&mut self, e: &mut Event) -> bool {
        match &self.monitors {
            Some(list) => e.data = Some(monitor_list(list)),
            None if self.info.monitors => {
                self.monitor_waiting.push(e.b);
                return false;
            }
            None => e.a = query_status::UNSUPPORTED,
        }
        true
    }

    /// The platform's displays: answers waiting queries; a change is `MONITORS_CHANGED`.
    pub(super) fn monitors_reported(&mut self, list: Vec<Monitor>) {
        let changed = self.monitors.as_ref().is_some_and(|old| *old != list);
        for request in std::mem::take(&mut self.monitor_waiting) {
            let mut e = Event::new(event_type::QUERY_RESULT);
            e.sub = u16::try_from(query_kind::MONITORS).unwrap_or(u16::MAX);
            e.b = request;
            e.data = Some(monitor_list(&list));
            self.events.push(e);
        }
        if changed {
            let mut e = Event::new(event_type::MONITORS_CHANGED);
            e.data = Some(monitor_list(&list));
            self.events.push(e);
        }
        self.monitors = Some(list);
    }

    /// The display a window at `position` is on: the one containing it, else the primary.
    /// Only a guess where displays of different scale overlap in desktop coordinates; the
    /// display the platform reports for the window comes first.
    fn display_at(&self, position: [f32; 2]) -> Option<&Monitor> {
        let list = self.monitors.as_ref()?;
        list.iter()
            .find(|m| position.iter().all(|p| p.is_finite()) && contains(m.bounds, position))
            .or_else(|| list.iter().find(|m| m.primary))
    }

    /// `window_geometry` (spec 09.3): position, size and state of the window as it is when
    /// not maximized, and its display.
    pub(super) fn window_geometry_query(&self, id: u32, e: &mut Event) {
        let Some(slot) = self
            .nodes
            .slot(NodeId(id))
            .filter(|s| self.nodes.node_type(*s) == Some(NodeType::Window))
        else {
            e.a = query_status::NOT_FOUND;
            return;
        };
        let spec = self.spec(slot, false);
        let model = self.windows.get(&id);
        let position = model.and_then(|m| m.position).unwrap_or(spec.position);
        let size = model.and_then(|m| m.size).unwrap_or(spec.size);
        let state = model.and_then(|m| m.state).unwrap_or(spec.state);
        // a minimized window comes back as a normal one
        let state = if state == window_state::MINIMIZED {
            window_state::NORMAL
        } else {
            state
        };
        // the display the platform reports the window on: with mixed scales the logical
        // rectangles of the displays can overlap, so the position alone may name another
        let reported = model.and_then(|m| m.display).and_then(|id| {
            self.monitors
                .as_ref()
                .and_then(|list| list.iter().find(|m| m.id == id))
        });
        let display = reported.or_else(|| self.display_at(position));
        let g = Geometry {
            position: if position.iter().all(|p| p.is_finite()) {
                position
            } else {
                [f32::NAN; 2]
            },
            size,
            state,
            display: display.map_or(0, |m| m.id),
            display_bounds: display.map_or([0.0; 4], |m| m.bounds),
            target_scale: None,
        };
        e.data = Some(Payload::plain(&g.encode()));
    }

    /// `WINDOW_RESTORE_GEOMETRY` (spec 06): the blob of `window_geometry`. When its display
    /// is gone the window goes fully visible onto the primary display.
    pub(super) fn window_restore_geometry(
        &mut self,
        batch: &Batch,
        r: Record,
    ) -> Result<(), Diagnostic> {
        let slot = self.slot(r.node)?;
        if self.nodes.node_type(slot) != Some(NodeType::Window) {
            return Err(diag(
                D::WrongNodeType,
                r.node,
                format!("node {}: WINDOW_RESTORE_GEOMETRY needs a window", r.node),
            ));
        }
        let bytes = batch
            .data(r.data_ref())
            .map_err(|e| super::data_diag(e, r.node, "WINDOW_RESTORE_GEOMETRY"))?;
        let mut g = Geometry::decode(bytes).ok_or_else(|| {
            diag(
                D::MalformedData,
                r.node,
                "WINDOW_RESTORE_GEOMETRY: not a geometry blob of window_geometry",
            )
        })?;
        // the display the restored position belongs to; `None` lets the position decide
        let mut target = None;
        if let Some(list) = &self.monitors {
            let bits = |b: [f32; 4]| b.map(f32::to_bits);
            // the position is in logical px of the target display's scale; the platform
            // places it in that display's physical px, whatever scale the window has now
            match list.iter().find(|m| m.id == g.display) {
                // its display is still there and unchanged: as saved
                Some(m) if bits(m.bounds) == bits(g.display_bounds) => {
                    g.target_scale = Some(m.scale);
                    target = Some(m.id);
                }
                // the display changed (resolution, arrangement): kept inside it
                Some(m) => {
                    g = fit_into(g, m.work_area);
                    g.target_scale = Some(m.scale);
                    target = Some(m.id);
                }
                // spec 06: gone, so fully onto the primary display
                None => {
                    if let Some(primary) = list.iter().find(|m| m.primary) {
                        g = fit_into(g, primary.work_area);
                        g.target_scale = Some(primary.scale);
                        target = Some(primary.id);
                    }
                }
            }
        }
        if let Some(model) = self.windows.get_mut(&r.node) {
            let fields = crate::platform::field::POSITION
                | crate::platform::field::SIZE
                | crate::platform::field::STATE;
            model.restore = Some((g, fields));
            model.changed |= fields;
            // the normal geometry, also for a window restored straight into maximized
            model.size = Some(g.size);
            if g.position.iter().all(|p| p.is_finite()) {
                model.position = Some(g.position);
                // the restored position names its display until the platform reports;
                // also for the next normal move, which brings no display change of its own
                model.display = target;
                model.on_display = target;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Geometry {
        Geometry {
            position: [100.0, 50.0],
            size: [800.0, 600.0],
            state: window_state::MAXIMIZED,
            display: 7,
            display_bounds: [0.0, 0.0, 1920.0, 1080.0],
            target_scale: None,
        }
    }

    #[test]
    fn blob_round_trips() {
        let g = sample();
        assert_eq!(Geometry::decode(&g.encode()), Some(g));
    }

    #[test]
    fn damaged_blobs_are_refused() {
        let good = sample().encode();
        assert_eq!(Geometry::decode(&good[..40]), None);
        let mut magic = good.clone();
        magic[0] = b'X';
        assert_eq!(Geometry::decode(&magic), None);
        // zero width, a minimized state, an infinite position
        for (at, value) in [(12, 0.0f32.to_bits()), (20, window_state::MINIMIZED)] {
            let mut bad = good.clone();
            bad[at..at + 4].copy_from_slice(&value.to_le_bytes());
            assert_eq!(Geometry::decode(&bad), None);
        }
        let mut far = good;
        far[4..8].copy_from_slice(&f32::INFINITY.to_le_bytes());
        assert_eq!(Geometry::decode(&far), None);
    }

    #[test]
    fn fitting_keeps_the_window_inside() {
        let g = Geometry {
            position: [3000.0, -200.0],
            size: [2500.0, 400.0],
            ..sample()
        };
        // a left taskbar of 44 px at scale 1.25: the far edge rounds below the near one
        let area = [35.2, 0.0, 1500.8, 864.0];
        let wide = fit_into(
            Geometry {
                position: [f32::NAN; 2],
                size: [2000.0, 400.0],
                ..sample()
            },
            area,
        );
        assert!(wide.position[0] >= area[0]);
        let fitted = fit_into(g, [0.0, 0.0, 1920.0, 1040.0]);
        assert_eq!(
            fitted.size.map(f32::to_bits),
            [1920.0f32, 400.0].map(f32::to_bits)
        );
        assert_eq!(
            fitted.position.map(f32::to_bits),
            [0.0f32; 2].map(f32::to_bits)
        );
    }
}
