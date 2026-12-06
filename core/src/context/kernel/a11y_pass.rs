//! The semantics tree in the kernel (spec 18): the node tree as [`a11y::Source`], the
//! `a11y_snapshot` query, updates for the platform's accessibility interface and the actions
//! assistive technology requests.

use super::Kernel;
use crate::a11y::{self, SemTree};
use crate::layout::Rect;
use crate::nodes::IdMap;
use crate::platform::{A11yRequest, WindowOp};
use crate::schema::enums::{
    activate_source, focus_reason, input_kind, scroll_align, scroll_behavior,
};
use crate::schema::{EnumInfo, NodeId, NodeType, event_type, prop};

/// The trees last sent to the platform, per window.
pub(super) type Sent = IdMap<u32, SemTree>;

struct Source<'a> {
    kernel: &'a Kernel,
    layout: Option<&'a crate::layout::Layout>,
}

impl a11y::Source for Source<'_> {
    fn node_type(&self, id: u32) -> Option<NodeType> {
        let k = self.kernel;
        k.nodes.slot(NodeId(id)).and_then(|s| k.nodes.node_type(s))
    }

    fn children(&self, id: u32) -> Vec<u32> {
        let k = self.kernel;
        let mut out: Vec<u32> = k.nodes.slot(NodeId(id)).map_or_else(Vec::new, |s| {
            k.nodes.children(s).map(|c| k.nodes.id(c).0).collect()
        });
        // spec 16.5: a window's open overlays follow its content in opening order
        if k.windows.contains_key(&id) {
            out.extend(k.overlays_of(id));
        }
        out
    }

    fn fixed(&self, id: u32, p: u16) -> [u32; 4] {
        let k = self.kernel;
        k.nodes.slot(NodeId(id)).map_or([0; 4], |s| k.words(s, p))
    }

    fn text(&self, id: u32, p: u16) -> String {
        let k = self.kernel;
        k.nodes
            .slot(NodeId(id))
            .map_or_else(String::new, |s| k.text(s, p))
    }

    fn content(&self, id: u32) -> Option<String> {
        let k = self.kernel;
        let slot = k.nodes.slot(NodeId(id))?;
        match k.nodes.node_type(slot)? {
            NodeType::Text => k.text_of(slot).map(std::borrow::Cow::into_owned),
            // spec 18.3: a password's content stays out
            NodeType::Input if k.words(slot, prop::INPUT_KIND)[0] != input_kind::PASSWORD => {
                Some(k.input_text(id))
            }
            _ => None,
        }
    }

    fn rect(&self, id: u32) -> Option<Rect> {
        self.layout?.rect(id)
    }

    fn states(&self, id: u32) -> u32 {
        let k = self.kernel;
        k.nodes.slot(NodeId(id)).map_or(0, |s| k.state(s).0)
    }

    fn focusable(&self, id: u32) -> bool {
        self.kernel.can_focus(id)
    }

    fn focus_mode(&self, id: u32) -> u32 {
        let k = self.kernel;
        k.nodes.slot(NodeId(id)).map_or(0, |s| k.focus_mode(s))
    }

    fn live_set(&self, id: u32) -> bool {
        self.kernel.overlay_live_set(id)
    }

    fn template_role(&self, id: u32) -> Option<u32> {
        self.kernel.instance_role(id)
    }

    fn internal(&self, id: u32) -> bool {
        super::instance::is_internal(id)
    }

    fn links(&self, id: u32) -> Vec<a11y::Link> {
        let k = self.kernel;
        let reachable = k.links_reachable(id);
        k.links_of(id)
            .into_iter()
            .map(|span| a11y::Link {
                span,
                name: k.link_text(id, span),
                bounds: self
                    .layout
                    .and_then(|l| k.link_bounds(l, id, span))
                    .unwrap_or_default(),
                reachable,
            })
            .collect()
    }
}

impl Kernel {
    /// The semantics key of the focused node or link (spec 12.4) of the active window.
    fn focused_key(&self) -> Option<u64> {
        self.focused_now()
            .map(|(w, n, _)| a11y::key(n, self.focused_link(w)))
    }

    /// The semantics tree below `node`.
    pub(super) fn semantics_of(&self, node: u32) -> SemTree {
        let layout = self.layout.get().and_then(Option::as_ref);
        let focused = self.focused_key();
        a11y::build(
            &Source {
                kernel: self,
                layout,
            },
            node,
            focused,
        )
    }

    /// The lint findings below `root` (spec 18.6).
    pub(super) fn lint_findings(
        &self,
        root: u32,
        backdrop: Option<[f32; 4]>,
    ) -> Vec<a11y::lint::Finding> {
        let layout = self.layout.get().and_then(Option::as_ref);
        a11y::lint::check(
            &Source {
                kernel: self,
                layout,
            },
            root,
            backdrop,
        )
    }

    /// The `a11y_snapshot` query (spec 09.3): the subtree as JSON.
    pub(super) fn a11y_snapshot(&self, node: u32) -> String {
        self.semantics_of(node).to_json()
    }

    /// Stage 8: the semantics trees of the windows drawn in this frame go to the platform
    /// when they changed (spec 18.4: at the latest with the frame that shows the change).
    pub(super) fn semantics_for(&mut self, window: u32, layout: &crate::layout::Layout) {
        // spec 19.5: a Win32 child window gets the tree through UI Automation like a window
        // of its own; other host surfaces have no bridge in the core
        if self
            .surface(window)
            .is_some_and(|s| s.kind != crate::schema::enums::surface_kind::WIN32_HWND)
        {
            return;
        }
        let focused = self.focused_key();
        let mut tree = a11y::build(
            &Source {
                kernel: self,
                layout: Some(layout),
            },
            window,
            focused,
        );
        if let Some(&(_, scale)) = self.window_metrics.get(&window) {
            tree.scale = scale;
        }
        if self.sent_semantics.get(&window) == Some(&tree) {
            return;
        }
        self.sent_semantics.insert(window, tree.clone());
        // spec 18.7: agents that subscribed hear about it
        self.agent.version += 1;
        self.ops.push(WindowOp::Semantics(window, Box::new(tree)));
    }

    /// An action of assistive technology (spec 18.3) on the semantics node `key`: click,
    /// focus and scrolling the core does itself; the rest becomes `A11Y_ACTION`.
    pub(super) fn a11y_action(&mut self, window: u32, key: u64, request: &A11yRequest) {
        let (node, span) = a11y::split(key);
        let Some(slot) = self.nodes.slot(NodeId(node)) else {
            return;
        };
        if self.window_of_slot(slot) != Some(window) || self.disabled(slot) {
            return;
        }
        if let Some(span) = span {
            self.a11y_link_action(window, node, span, request);
            return;
        }
        match request {
            A11yRequest::Click => {
                if self.words(slot, prop::ACTIVATABLE)[0] != 0 {
                    self.activate_from(node, activate_source::A11Y);
                }
            }
            A11yRequest::Focus => {
                if self.can_focus(node) {
                    self.focus_from_a11y(window, node);
                }
            }
            A11yRequest::ScrollIntoView => {
                self.reveal_later(node, scroll_behavior::INSTANT, scroll_align::NEAREST);
            }
            A11yRequest::Other(name, value) => {
                let Some(bit) = EnumInfo::by_name("A11yActions").and_then(|e| e.value(name)) else {
                    return;
                };
                let mut e = crate::context::events::Event::new(event_type::A11Y_ACTION);
                e.node = node;
                e.node_bound = true;
                e.a = bit.trailing_zeros();
                if let Some(v) = value {
                    e.v = [v.to_bits(), 0, 0, 0];
                }
                self.events.push(e);
            }
        }
    }

    /// Spec 12.4: assistive technology triggers or focuses a link of a text node.
    fn a11y_link_action(&mut self, window: u32, node: u32, span: u32, request: &A11yRequest) {
        if !self.can_focus_link(node, span) {
            return;
        }
        match request {
            A11yRequest::Click => self.activate_link(node, span, activate_source::A11Y),
            A11yRequest::Focus => {
                self.focus_link(window, node, span, focus_reason::PROGRAMMATIC, true);
            }
            A11yRequest::ScrollIntoView => {
                self.reveal_later(node, scroll_behavior::INSTANT, scroll_align::NEAREST);
            }
            // a link offers no other actions
            A11yRequest::Other(..) => {}
        }
    }

    fn focus_from_a11y(&mut self, window: u32, node: u32) {
        self.focus_programmatic(window, node, focus_reason::PROGRAMMATIC);
    }

    /// Forgets the tree of a closed or destroyed window.
    pub(super) fn semantics_removed(&mut self, id: u32) {
        self.sent_semantics.remove(&id);
    }
}
