//! The UI-thread state of a context and the command apply loop (spec 03.6, 06, 10.2 stage 2).
//!
//! This is the one place where typed errors of the modules become diagnostic codes
//! (docs/rules/error-handling.md).

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::Arc;

use super::events::{Event, EventQueue, Payload};
use super::platform_info;
use crate::layout::Layout;
use crate::nodes::{NodeTable, Slot, TreeError};
use crate::parser::formats;
use crate::parser::{Batch, DataError, DataRef, Record, flags, utf8};
use crate::platform::{PlatformInfo, ThreadBound, WindowOp};
use crate::schema::{
    DiagnosticCode as D, NodeId, NodeType, PropertyId, PropertyInfo, StateMask, ValueType, enums,
    event_type, opcode, prop, query_kind,
};
use crate::style::{Resolved, Store, Value, ValueError, validate_fixed};
use crate::text::TextEngine;

/// `DEBUG_SET` bit 5: the clock only advances with `DEBUG_ADVANCE_TIME` (spec 06.10).
pub(super) const MANUAL_CLOCK: u32 = 1 << 5;

/// How many diagnostics of one code a batch reports in full before merging (spec 24.2).
const DIAGNOSTICS_PER_CODE: u32 = 16;

/// Windows at the same time at most (spec 05.7).
const MAX_WINDOWS: usize = 64;

/// The properties that set a state, with their state bit (spec 07.2).
const STATE_PROPS: [(u16, u32); 5] = [
    (prop::SELECTED, enums::state_mask::SELECTED),
    (prop::CHECKED, enums::state_mask::CHECKED),
    (prop::EXPANDED, enums::state_mask::EXPANDED),
    (prop::INVALID, enums::state_mask::INVALID),
    (prop::READ_ONLY, enums::state_mask::READ_ONLY),
];

/// Whether property `p` sets a state (spec 07.2).
fn sets_state(p: u16) -> bool {
    STATE_PROPS.iter().any(|&(id, _)| id == p)
}

/// A problem with one command, turned into a `DIAGNOSTIC` event.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Diagnostic {
    /// Diagnostic code.
    pub code: D,
    /// Affected node or 0.
    pub node: u32,
    /// English developer message.
    pub message: String,
    /// Reported as a warning although the code is an error (spec 06.7 `FOCUS`): it neither
    /// counts as an error of the batch nor rejects a `STRICT` batch.
    pub warning: bool,
}

fn diag(code: D, node: u32, message: impl Into<String>) -> Diagnostic {
    Diagnostic {
        code,
        node,
        message: message.into(),
        warning: false,
    }
}

/// Writes a diagnostic to the log (spec 24.4) at the level of its severity. Info diagnostics
/// such as lints can come every frame, so they log at debug: info is for lifecycle events.
fn log_diagnostic(severity: u32, d: &Diagnostic, batch: u32, index: u32) {
    let level = match severity {
        enums::severity::ERROR => crate::log::Level::Error,
        enums::severity::WARNING => crate::log::Level::Warn,
        _ => crate::log::Level::Debug,
    };
    log!(
        level,
        "diagnostic {} (batch {batch}, command {index}, node {}): {}",
        d.code.name(),
        d.node,
        d.message
    );
}

fn tree_diag(e: TreeError, node: u32) -> Diagnostic {
    match e {
        TreeError::UnknownNode(id) => {
            diag(D::UnknownNode, id.0, format!("node {}: unknown node", id.0))
        }
        TreeError::NodeExists => diag(
            D::NodeExists,
            node,
            format!("node {node}: id already in use"),
        ),
        TreeError::InvalidParent => diag(
            D::InvalidParent,
            node,
            format!("node {node}: parent does not accept this child"),
        ),
        TreeError::Cycle => diag(
            D::Cycle,
            node,
            format!("node {node}: the move would create a cycle"),
        ),
        TreeError::Limit => diag(
            D::LimitExceeded,
            node,
            format!("node {node}: tree limit exceeded (spec 05.7)"),
        ),
        TreeError::WrongNodeType => diag(
            D::WrongNodeType,
            node,
            format!("node {node}: command does not fit the node type"),
        ),
        TreeError::InvalidValue => diag(
            D::InvalidValue,
            node,
            format!("node {node}: invalid argument"),
        ),
    }
}

/// A stored data value as event data: the references of a self-contained list (spec 04.4
/// `ClipboardData`, `FormatList`) move with it into the event buffer.
fn stored_payload(info: &PropertyInfo, d: &[u8]) -> Payload {
    let size = match info.ty {
        ValueType::Data(format) => formats::ref_entry_size(format),
        _ => None,
    };
    let relocs = size
        .and_then(|size| {
            let list = formats::list_part(d, size).ok()?;
            let count = list.len().saturating_sub(4) / size;
            let per = (size - 4) / 8;
            Some(
                (0..count)
                    .flat_map(|i| (0..per).map(move |k| 4 + i * size + 4 + k * 8))
                    .filter_map(|at| u32::try_from(at).ok())
                    .collect::<Vec<u32>>(),
            )
        })
        .unwrap_or_default();
    Payload {
        bytes: d.into(),
        relocs: relocs.into(),
    }
}

fn data_diag(e: DataError, node: u32, what: &str) -> Diagnostic {
    match e {
        DataError::OutOfRange => diag(
            D::DataOutOfRange,
            node,
            format!("node {node}: {what} reaches past the data area"),
        ),
        DataError::Malformed => diag(
            D::MalformedData,
            node,
            format!("node {node}: {what} is malformed"),
        ),
        DataError::InvalidUtf8 => diag(
            D::InvalidUtf8,
            node,
            format!("node {node}: {what} is not valid UTF-8"),
        ),
        DataError::Limit => diag(
            D::LimitExceeded,
            node,
            format!("node {node}: {what} exceeds a limit of spec 05.7"),
        ),
    }
}

fn value_diag(e: ValueError, node: u32, info: &PropertyInfo) -> Diagnostic {
    let why = match e {
        ValueError::WrongCommand => {
            "needs SET for fixed-size and SET_DATA for string or data properties"
        }
        ValueError::NotFinite => "does not accept NaN or infinity",
        ValueError::NotBool => "expects 0 or 1",
        ValueError::UnknownEnumValue => "got an unknown enum value",
        ValueError::UnitNotAllowed => "does not accept this unit",
    };
    diag(
        D::InvalidValue,
        node,
        format!("node {node}: property {} {why}", info.name),
    )
}

/// State shared by all commands of one batch.
struct BatchState {
    batch_id: u32,
    errors: u32,
    /// Per code and warning flag: count, first index, opcode.
    per_code: HashMap<(D, bool), (u32, usize, u16)>,
}

/// What the kernel keeps for a recording (spec 27.4).
#[derive(Debug, Default)]
struct RecordState {
    /// Recording is on.
    on: bool,
    /// Per record of the last applied batch: whether it carries password content, decided
    /// while the record was applied.
    records: Vec<bool>,
    /// Nodes whose text is password content, for the whole session: password inputs and the
    /// template instances their password parts report through.
    nodes: std::collections::HashSet<u32>,
    /// The last event buffer with password content masked.
    events: Vec<u8>,
}

/// UI-thread state of a context.
#[derive(Debug)]
pub struct Kernel {
    nodes: NodeTable,
    store: Store,
    states: Vec<StateMask>,
    events: EventQueue,
    debug_flags: u32,
    debug: debug_pass::DebugState,
    /// Request IDs of the dialogs open (spec 06.9).
    dialogs: Vec<u32>,
    inspector: inspector::Inspector,
    lints: lint_pass::Lints,
    clock_ms: f64,
    info: PlatformInfo,
    renderer: u32,
    /// Drag and drop (spec 13.5).
    dnd: dnd::Dnd,
    /// Trays, badge and recent documents as the platform knows them (spec 17.5).
    shell: shell::Shell,
    /// The displays the platform reported last (spec 09.3 `monitors`).
    monitors: Option<Vec<crate::platform::monitors::Monitor>>,
    /// `monitors` queries waiting for the platform's first report.
    monitor_waiting: Vec<u32>,
    windows: BTreeMap<u32, windows::WindowModel>,
    ops: Vec<WindowOp>,
    /// Taffy's tree is not `Send`; layout runs only on the UI thread that created the kernel.
    layout: ThreadBound<Option<Layout>>,
    layout_dirty: layout_pass::Dirty,
    layout_queries: Vec<layout_pass::PendingQuery>,
    /// Content size and scale factor per window, as the platform last reported them.
    window_metrics: HashMap<u32, ([f32; 2], f32)>,
    /// Shaped text per node; Parley's state is not `Send`, so it stays on the UI thread.
    text: ThreadBound<RefCell<TextEngine>>,
    /// Pointer state per pointer ID (spec 13.2).
    pointers: input::Pointers,
    /// Start of the real clock, for click counts outside the manual clock.
    started: std::time::Instant,
    /// Registered resources (spec 05.6).
    resources: resources::Resources,
    /// Windows to draw again in this frame (spec 10.3).
    repaint: BTreeSet<u32>,
    /// The last frame of each window, kept by the headless renderer for tests (spec 27.1).
    frames: HashMap<u32, crate::render::Frame>,
    /// Transitions and running animations (spec 15).
    animations: animation::Animations,
    /// The system setting "reduce motion" (spec 15.6, 17.1); no platform reports it yet.
    reduce_motion: bool,
    /// Focus per window and keyboard state (spec 13.3, 08.5).
    focus: focus::FocusState,
    /// The mouse cursor last shown per window (spec 13.6).
    cursors: crate::nodes::IdMap<u32, u32>,
    /// Scroll positions and smooth scrolls (spec 11, 06).
    scroll: scroll::ScrollState,
    /// Nodes on which a property of the Transform group was ever set or animated; the others
    /// skip reading five properties in scene and hit test.
    transformed: crate::nodes::IdSet<u32>,
    /// The last mouse or pen position per window, to find the cursor again.
    cursor_at: crate::nodes::IdMap<u32, [f32; 2]>,
    /// Layout, the tree or a `cursor` changed since the cursor was found.
    cursor_dirty: bool,
    /// What a recording needs (spec 27.4).
    rec: RecordState,
    /// The agent endpoint's subscriptions (spec 18.7).
    agent: agent::AgentState,
    /// Undo history, password text and selection reports of `input` nodes (spec 12.7).
    inputs: edit::Inputs,
    /// Menus shown as overlays (spec 17.4).
    menus: menu::Menus,
    /// `destroy_doomed_overlays` is running.
    draining_overlays: bool,
    /// The bundled style and the theme the instances were resolved with (spec 22).
    theme: theme::Theme,
    /// Overlays and the order they opened in (spec 16.5).
    overlays: overlay::Overlays,
    /// The clipboard (spec 17.5): in memory until the context sets the system's.
    clipboard: Box<dyn crate::platform::clipboard::Clipboard>,
    /// Title bar state per window (spec 16.3).
    chrome: titlebar::Chromes,
    /// Thumb drags, touch pans, flings and stretched edges (spec 13.2).
    scroll_input: scroll_input::ScrollInput,
    /// Host surfaces of embedded windows (spec 19).
    embedding: embed::Embedding,
    /// Template instances (spec 21.2).
    instances: instance::Instances,
    /// The semantics trees last sent to the platform (spec 18.4).
    sent_semantics: a11y_pass::Sent,
}

impl Kernel {
    /// A fresh kernel with the implicit app node (spec 05.5).
    pub fn new(info: PlatformInfo, renderer: u32) -> Self {
        let mut nodes = NodeTable::default();
        // the table is empty, so creating the app node cannot fail
        let _ = nodes.create(NodeId::APP, NodeType::App);
        Self {
            nodes,
            store: Store::default(),
            states: Vec::new(),
            events: EventQueue::default(),
            debug_flags: 0,
            debug: debug_pass::DebugState::default(),
            dialogs: Vec::new(),
            inspector: inspector::Inspector::default(),
            lints: lint_pass::Lints::default(),
            clock_ms: 0.0,
            info,
            renderer,
            dnd: dnd::Dnd::default(),
            shell: shell::Shell::default(),
            monitors: None,
            monitor_waiting: Vec::new(),
            windows: BTreeMap::new(),
            ops: Vec::new(),
            layout: ThreadBound::new(Some(Layout::default())),
            layout_dirty: layout_pass::Dirty::default(),
            layout_queries: Vec::new(),
            window_metrics: HashMap::new(),
            // spec 12.1: headless uses only bundled fonts
            text: ThreadBound::new(RefCell::new(TextEngine::new(
                info.platform != enums::platform::HEADLESS,
            ))),
            pointers: input::Pointers::default(),
            started: std::time::Instant::now(),
            resources: resources::Resources::default(),
            repaint: BTreeSet::new(),
            frames: HashMap::new(),
            animations: animation::Animations::default(),
            reduce_motion: false,
            focus: focus::FocusState::default(),
            cursors: crate::nodes::IdMap::default(),
            scroll: scroll::ScrollState::default(),
            transformed: crate::nodes::IdSet::default(),
            cursor_at: crate::nodes::IdMap::default(),
            cursor_dirty: false,
            rec: RecordState::default(),
            agent: agent::AgentState::default(),
            inputs: edit::Inputs::default(),
            menus: menu::Menus::default(),
            draining_overlays: false,
            theme: theme::Theme::default(),
            overlays: overlay::Overlays::default(),
            clipboard: Box::new(crate::platform::clipboard::Memory::default()),
            chrome: titlebar::Chromes::default(),
            scroll_input: scroll_input::ScrollInput::default(),
            embedding: embed::Embedding::default(),
            instances: instance::Instances::default(),
            sent_semantics: a11y_pass::Sent::default(),
        }
    }

    /// spec 02.1 `max_event_coalesce_ms`: 1 delivers every event, 0 coalesces per frame (08.3).
    pub fn set_event_coalescing(&mut self, max_event_coalesce_ms: u32) {
        self.events.set_coalescing(max_event_coalesce_ms != 1);
    }

    /// Queues `CAPABILITIES` and `SYSTEM_SETTINGS` (spec 02.2, 08.1).
    pub fn startup_events(&mut self) {
        let mut caps = Event::new(event_type::CAPABILITIES);
        caps.data = Some(platform_info::capabilities(self.info, self.renderer));
        self.events.push(caps);
        let mut settings = Event::new(event_type::SYSTEM_SETTINGS);
        settings.data = Some(platform_info::system_settings());
        self.events.push(settings);
    }

    /// Whether events are waiting; events of destroyed nodes do not count (spec 08.1).
    pub fn has_events(&mut self) -> bool {
        self.retarget_events();
        let nodes = &self.nodes;
        self.events.prune(|id| nodes.slot(NodeId(id)).is_some());
        !self.events.is_empty()
    }

    /// Whether the focused node of `window` is a password input: what a host forwards to
    /// that window is typed into it (spec 19.2, 27.4).
    fn typing_into_password(&self, window: u32) -> bool {
        self.focused_now()
            .is_some_and(|(w, node, _)| w == window && self.is_password(node))
    }

    /// Writes queued events into `out`, dropping those of destroyed nodes (spec 08.1).
    pub fn write_events(&mut self, out: &mut [u8]) -> Option<super::events::Written> {
        self.retarget_events();
        if self.rec.on {
            // the same events as delivered, with password text and keys masked (spec 27.4)
            let mut copy = self.events.redacted(|e| {
                matches!(
                    e.ty,
                    event_type::TEXT_CHANGED
                        | event_type::COMPOSITION
                        | event_type::TEXT_INPUT
                        | event_type::VALUE_CHANGED
                        | event_type::QUERY_RESULT
                        | event_type::KEY_DOWN
                        | event_type::KEY_UP
                ) && self.secret_node(e.node)
            });
            let mut recorded = vec![0; out.len()];
            let nodes = &self.nodes;
            let written = copy.write(&mut recorded, |id| nodes.slot(NodeId(id)).is_some());
            recorded.truncate(written.map_or(0, |w| w.bytes));
            self.rec.events = recorded;
        }
        // spec 27.4: the Inspector logs what the app gets, as it gets it
        let lines = self.inspector_lines_of_queue();
        let nodes = &self.nodes;
        let written = self
            .events
            .write(out, |id| nodes.slot(NodeId(id)).is_some());
        if let (Some(lines), Some(w)) = (lines, written.as_ref()) {
            self.inspector_log(lines, w.count as usize);
        }
        written
    }

    /// The last event buffer as a recording keeps it (spec 27.4).
    pub fn recorded_events(&self) -> &[u8] {
        &self.rec.events
    }

    /// Events of a template's internal nodes name the instance instead (spec 05.2: the app
    /// cannot address internal nodes).
    fn retarget_events(&mut self) {
        // spec 27.4: the Inspector's own events stay in the core
        if self.inspector.window != 0 {
            let own: std::collections::HashSet<u32> = self
                .events
                .iter()
                .map(|e| e.node)
                .filter(|n| self.in_inspector(*n))
                .collect();
            if !own.is_empty() {
                self.events.retain_after(0, |e| !own.contains(&e.node));
            }
        }
        let nodes = &self.nodes;
        let overlays = self.instances.overlay_map();
        let recording = self.rec.on;
        let secret = &self.rec.nodes;
        let mut found = Vec::new();
        self.events.map_nodes(|id| {
            let public = instance::public_node(nodes, overlays, id);
            // the instance an internal password input reports through is secret too
            if recording && public != id && secret.contains(&id) {
                found.push(public);
            }
            public
        });
        self.rec.nodes.extend(found);
    }

    /// Turns on what recording needs (spec 27.4).
    pub fn start_recording(&mut self) {
        self.rec.on = true;
    }

    /// Per record of the last applied batch: whether it carries password content.
    pub fn secret_records(&self) -> &[bool] {
        &self.rec.records
    }

    /// Whether events of node `id` carry password content (spec 27.4).
    pub fn secret_node(&self, id: u32) -> bool {
        self.rec.nodes.contains(&id) || self.is_password(id)
    }

    /// Whether `record` writes or forwards password text in the current state.
    fn record_is_secret(&self, record: Record) -> bool {
        match record.opcode {
            opcode::SET_DATA => record.prop == prop::VALUE && self.is_password(record.node),
            opcode::INPUT_REPLACE => self.is_password(record.node),
            opcode::HOST_TEXT | opcode::HOST_IME | opcode::HOST_KEY => {
                self.typing_into_password(record.node)
            }
            _ => false,
        }
    }

    /// The node table.
    pub fn nodes(&self) -> &NodeTable {
        &self.nodes
    }

    fn state(&self, slot: Slot) -> StateMask {
        let own = self.states.get(slot.index()).copied().unwrap_or_default();
        // spec 07.2: `disabled` is active when set on the node or an ancestor
        let mut disabled = false;
        let mut cur = Some(slot);
        let info = PropertyInfo::get(prop::DISABLED);
        while let (Some(s), Some(info)) = (cur, info) {
            if let Some(Value::Fixed([1, ..])) =
                self.store.own(s, PropertyId(info.id), StateMask::BASE)
            {
                disabled = true;
                break;
            }
            cur = self.nodes.parent(s);
        }
        if disabled {
            StateMask(own.0 | enums::state_mask::DISABLED)
        } else {
            own
        }
    }

    /// The states that properties set (spec 07.2): `selected`, `checked` (`true`, not
    /// `mixed`), `expanded` (`expanded`), `invalid` and `read_only` (only inputs have it).
    /// `prop` limits the update to one property; `None` updates all of them.
    fn property_states(&mut self, slot: Slot, prop: Option<u16>) {
        use enums::{checked, expanded};
        for (id, bit) in STATE_PROPS {
            if prop.is_some_and(|p| p != id) {
                continue;
            }
            let word = match self.store.own(slot, PropertyId(id), StateMask::BASE) {
                Some(Value::Fixed(w)) => w[0],
                _ => 0,
            };
            let on = match id {
                prop::CHECKED => word == checked::TRUE,
                prop::EXPANDED => word == expanded::EXPANDED,
                _ => word != 0,
            };
            self.set_state(slot, bit, on);
        }
    }

    /// Remembers that `node` may be transformed when `info` is in the Transform group.
    pub(super) fn note_transform(&mut self, node: u32, info: &PropertyInfo) {
        if info.group == "Transform" {
            self.transformed.insert(node);
        }
    }

    /// Whether a node may have a transform (spec 07, Transform group).
    pub(super) fn may_transform(&self, node: u32) -> bool {
        self.transformed.contains(&node)
    }

    /// Effective value of a property (spec 07.1).
    pub fn effective(&self, slot: Slot, info: &PropertyInfo) -> Resolved<'_> {
        if info.anim && self.animations.active() {
            // spec 07.1 step 1: a running animation comes first, on the node itself and, for
            // inherited properties, on each ancestor before that ancestor's own value
            let prop = PropertyId(info.id);
            let mut cur = slot;
            loop {
                if let Some(v) = self.shown(cur, info.id) {
                    return Resolved::Set(v);
                }
                if let Some(v) = self.store.own_lazy(cur, prop, || self.state(cur)) {
                    return Resolved::Set(v);
                }
                match self.nodes.parent(cur) {
                    Some(p) if info.inherit => cur = p,
                    _ => return Resolved::Default(info.default),
                }
            }
        }
        self.store
            .resolve(slot, info, |s| self.state(s), |s| self.nodes.parent(s))
    }

    /// Applies one batch in record order (spec 03.6).
    pub fn apply(&mut self, batch: &Batch) {
        let header = batch.header();
        let strict = header.flags & flags::STRICT != 0;
        // spec 03.1 VALIDATE: lint diagnostics for this batch's frame
        if header.flags & flags::VALIDATE != 0 {
            self.lints.once = true;
        }
        self.lints.dirty = true;
        self.inspector.dirty = true;
        let snapshot = strict.then(|| {
            let tree = (self.nodes.clone(), self.store.clone(), self.states.clone());
            (
                tree,
                self.windows.clone(),
                self.ops.len(),
                (
                    self.layout_queries.clone(),
                    self.window_metrics.clone(),
                    self.resources.clone(),
                    self.pointers.clone(),
                    self.animation_snapshot(),
                    self.focus_snapshot(),
                    self.scroll_snapshot(),
                    (self.cursors.clone(), self.cursor_at.clone()),
                    self.input_snapshot(),
                    self.embedding.clone(),
                    (
                        self.instances_snapshot(),
                        self.overlays.clone(),
                        self.menus.clone(),
                        self.lints.clone(),
                        self.debug_flags,
                        self.dialogs.clone(),
                        self.monitor_waiting.clone(),
                        self.dnd.clone(),
                    ),
                ),
            )
        });
        let mark = self.events.len();
        let mut st = BatchState {
            batch_id: header.batch_id,
            errors: 0,
            per_code: HashMap::new(),
        };
        self.rec.records.clear();
        for (index, record) in batch.records().enumerate() {
            let index = u32::try_from(index).unwrap_or(u32::MAX);
            let before = self.rec.on && self.record_is_secret(record);
            // spec 17.5: what the shell shows is looked at again after this batch
            if self.shell_concerns(record.opcode, record.node) {
                self.shell_touched();
            }
            if let Err(d) = self.command(batch, record, &mut st, index) {
                self.report(&mut st, index, record.opcode, &d);
            } else if lint_pass::changes_node(record.opcode) {
                // spec 18.6: a node the app changed may be linted again
                self.lints_forget(record.node);
                if matches!(record.opcode, opcode::APPEND | opcode::INSERT_BEFORE) {
                    self.lints_forget(record.a);
                }
            }
            if self.rec.on {
                // a node that becomes a password input in this record counts too
                let secret = before || self.record_is_secret(record);
                if secret {
                    self.rec.nodes.insert(record.node);
                }
                self.rec.records.push(secret);
            }
        }
        self.flush_merged(&mut st);
        if let (true, Some(((nodes, store, states), windows, ops, queries))) =
            (st.errors > 0, snapshot)
        {
            // spec 03.2 STRICT: roll back the batch, keep only its diagnostics
            self.nodes = nodes;
            self.store = store;
            self.states = states;
            self.windows = windows;
            self.ops.truncate(ops);
            self.layout_reset(queries.0, queries.1);
            self.resources = queries.2;
            // input state belongs to the node states restored above
            self.pointers = queries.3;
            self.animation_restore(queries.4);
            self.focus_restore(queries.5);
            self.scroll_restore(queries.6);
            (self.cursors, self.cursor_at) = queries.7;
            self.input_restore(queries.8);
            self.embedding = queries.9;
            self.instances_restore(queries.10.0);
            self.overlays = queries.10.1;
            self.menus = queries.10.2;
            self.lints = queries.10.3;
            self.debug_flags = queries.10.4;
            self.dialogs = queries.10.5;
            self.monitor_waiting = queries.10.6;
            self.dnd = queries.10.7;
            self.cursor_dirty = true;
            self.events
                .retain_after(mark, |e| e.ty == event_type::DIAGNOSTIC);
            let d = diag(
                D::BatchRejected,
                0,
                format!(
                    "batch {}: rejected because of {} errors",
                    st.batch_id, st.errors
                ),
            );
            self.push_diag(&st, 0, 0, &d);
        }
        self.sync_windows();
        self.sync_shell();
        if header.flags & flags::QUIET == 0 || st.errors > 0 {
            let mut e = Event::new(event_type::BATCH_APPLIED);
            e.a = st.batch_id;
            e.b = st.errors;
            self.events.push(e);
        }
    }

    fn report(&mut self, st: &mut BatchState, index: u32, op: u16, d: &Diagnostic) {
        if d.code.severity() == enums::severity::ERROR && !d.warning {
            st.errors += 1;
        }
        let entry = st.per_code.entry((d.code, d.warning)).or_insert((0, 0, op));
        entry.0 += 1;
        if entry.0 <= DIAGNOSTICS_PER_CODE {
            self.push_diag(st, index, op, d);
        }
    }

    fn flush_merged(&mut self, st: &mut BatchState) {
        let merged: Vec<((D, bool), u32, u16)> = st
            .per_code
            .iter()
            .filter(|(_, (n, _, _))| *n > DIAGNOSTICS_PER_CODE)
            .map(|(code, (n, _, op))| (*code, n - DIAGNOSTICS_PER_CODE, *op))
            .collect();
        for ((code, warning), more, op) in merged {
            let mut d = diag(
                code,
                0,
                format!("and {more} more {} diagnostics in this batch", code.name()),
            );
            d.warning = warning;
            self.push_diag(st, 0, op, &d);
        }
    }

    fn push_diag(&mut self, st: &BatchState, index: u32, op: u16, d: &Diagnostic) {
        // spec 24.2: sub severity, a command index, b code, v batch, opcode, DataRef message
        let mut e = Event::new(event_type::DIAGNOSTIC);
        let severity = if d.warning {
            enums::severity::WARNING
        } else {
            d.code.severity()
        };
        e.sub = u16::try_from(severity).unwrap_or(0);
        e.node = d.node;
        e.a = index;
        e.b = d.code as u32;
        e.v = [st.batch_id, u32::from(op), 0, 0];
        e.data = Some(Payload::plain(d.message.as_bytes()));
        self.events.push(e);
        log_diagnostic(severity, d, st.batch_id, index);
    }

    /// Reports a call of a UI-thread function from another thread (spec 24.3 `WRONG_THREAD`),
    /// on the UI thread's next frame; the call itself returned `STRATA_E_NOT_UI_THREAD`.
    pub fn push_wrong_thread(&mut self, message: &str) {
        let d = diag(D::WrongThread, 0, message);
        let mut e = Event::new(event_type::DIAGNOSTIC);
        e.sub = u16::try_from(d.code.severity()).unwrap_or(0);
        e.b = d.code as u32;
        e.data = Some(Payload::plain(d.message.as_bytes()));
        self.events.push(e);
        log_diagnostic(d.code.severity(), &d, 0, 0);
    }

    fn command(
        &mut self,
        batch: &Batch,
        r: Record,
        st: &mut BatchState,
        index: u32,
    ) -> Result<(), Diagnostic> {
        match r.opcode {
            opcode::NOP => Ok(()),
            opcode::CREATE => self.create(r),
            opcode::DESTROY => self.destroy(r),
            opcode::APPEND => self.append(r),
            opcode::INSERT_BEFORE => self.insert_before(r),
            opcode::DETACH => self.detach(r),
            opcode::DESTROY_CHILDREN => self.destroy_children(r),
            opcode::SET => self.set(r),
            opcode::SET_DATA => self.set_data(batch, r),
            opcode::RESET => self.reset(r),
            opcode::SET_BULK => self.set_bulk(batch, r, st, index),
            opcode::MARK => {
                let mut e = Event::new(event_type::MARK_REACHED);
                e.a = r.a;
                e.b = st.batch_id;
                self.events.push(e);
                Ok(())
            }
            opcode::DEBUG_SET => {
                // spec 06.10: the manual clock (bit 5) is for headless contexts only
                if r.a & MANUAL_CLOCK != 0 && self.info.platform != enums::platform::HEADLESS {
                    self.debug_set(r.a & !MANUAL_CLOCK);
                    return Err(diag(
                        D::UnsupportedOnPlatform,
                        0,
                        "DEBUG_SET bit 5 (manual clock) only works headless; the bit is ignored",
                    ));
                }
                self.debug_set(r.a);
                Ok(())
            }
            opcode::DEBUG_ADVANCE_TIME => self.advance_time(r),
            opcode::WINDOW_ACTION => self.window_action(r),
            opcode::WINDOW_RESTORE_GEOMETRY => self.window_restore_geometry(batch, r),
            opcode::QUERY => {
                self.query_room(r)?;
                self.query(batch, r);
                Ok(())
            }
            opcode::HOST_POINTER => self.host_pointer(r),
            opcode::POINTER_CAPTURE => self.pointer_capture(r, true),
            opcode::POINTER_RELEASE => self.pointer_capture(r, false),
            opcode::RESOURCE_CREATE => self.resource_create(batch, r),
            opcode::RESOURCE_DESTROY => self.resource_destroy(r),
            opcode::RESOURCE_WRITE => self.resource_write(batch, r),
            opcode::SET_TRANSITION => self.set_transition(batch, r),
            opcode::ANIMATE => self.animate(batch, r),
            opcode::STOP_ANIMATION => self.stop_animation(r),
            opcode::ANIMATE_KEYFRAMES => self.animate_keyframes(r),
            opcode::FOCUS => self.focus_command(r),
            opcode::HOST_KEY => self.host_key(batch, r),
            opcode::SCROLL_TO => self.scroll_to(r),
            opcode::SCROLL_INTO_VIEW => self.scroll_into_view(r),
            opcode::HOST_TEXT => self.host_text(batch, r),
            opcode::TEMPLATE_INSTANTIATE => self.template_instantiate(r),
            opcode::HOST_IME => self.host_ime(batch, r),
            opcode::HOST_RESIZE => self.host_resize(r),
            opcode::HOST_VISIBILITY => self.host_visibility(r),
            opcode::HOST_FOCUS => self.host_focus(r),
            opcode::INPUT_SET_SELECTION => self.input_set_selection(r),
            opcode::INPUT_REPLACE => self.input_replace(batch, r),
            opcode::CLIPBOARD_WRITE => self.clipboard_write(batch, r),
            opcode::SHOW_CONTEXT_MENU => self.show_context_menu(r),
            // spec 06.9, 17.5: platform services
            opcode::BLUR => self.blur_command(r),
            opcode::OPEN_URI => self.open_uri(batch, r),
            opcode::REVEAL_IN_FILE_MANAGER => self.reveal(batch, r),
            opcode::TASKBAR_PROGRESS | opcode::MESSAGE_BOX | opcode::FILE_DIALOG => {
                let info = match r.opcode {
                    opcode::TASKBAR_PROGRESS => self.taskbar_progress(r)?,
                    opcode::MESSAGE_BOX => self.message_box(batch, r)?,
                    _ => self.file_dialog(batch, r)?,
                };
                // spec 06.9: a service this platform lacks is an info diagnostic
                if let Some(d) = info {
                    self.report(st, index, r.opcode, &d);
                }
                Ok(())
            }
            opcode::NOTIFY | opcode::NOTIFY_WITHDRAW | opcode::HAPTIC => {
                let name = opcode::name(r.opcode).unwrap_or("service");
                let d = Self::service_unsupported(&r, name);
                self.report(st, index, r.opcode, &d);
                Ok(())
            }
            op => match opcode::name(op) {
                Some(name) => {
                    let d = diag(
                        D::UnsupportedOnPlatform,
                        r.node,
                        format!("{name}: not implemented by this core yet"),
                    );
                    self.report(st, index, op, &d);
                    Ok(())
                }
                None => Err(diag(
                    D::UnknownOpcode,
                    r.node,
                    format!("unknown opcode 0x{op:04x}"),
                )),
            },
        }
    }

    // --- Tree (spec 06.1) -------------------------------------------------------------------

    fn slot(&self, node: u32) -> Result<Slot, Diagnostic> {
        // internal nodes of templates cannot be addressed (spec 05.2)
        if instance::is_internal(node) {
            return Err(diag(
                D::UnknownNode,
                node,
                format!("node {node}: internal nodes cannot be addressed"),
            ));
        }
        self.nodes
            .require(NodeId(node))
            .map_err(|e| tree_diag(e, node))
    }

    fn create(&mut self, r: Record) -> Result<(), Diagnostic> {
        let id = NodeId(r.node);
        let node_type = NodeType::from_u32(r.a).ok_or_else(|| {
            diag(
                D::InvalidValue,
                r.node,
                format!("node {}: unknown node type {}", r.node, r.a),
            )
        })?;
        if !node_type.creatable() || node_type == NodeType::TemplateInstance {
            return Err(diag(
                D::InvalidValue,
                r.node,
                format!(
                    "node {}: type {} cannot be created with CREATE",
                    r.node,
                    node_type.name()
                ),
            ));
        }
        if !id.is_app_assignable() {
            return Err(diag(
                D::InvalidValue,
                r.node,
                format!("node {}: id outside the app range (spec 05.2)", r.node),
            ));
        }
        if node_type == NodeType::Window
            && self.windows.len() >= MAX_WINDOWS
            && self.nodes.slot(id).is_none()
        {
            return Err(diag(
                D::LimitExceeded,
                r.node,
                format!("node {}: more than {MAX_WINDOWS} windows", r.node),
            ));
        }
        let slot = self
            .nodes
            .create(id, node_type)
            .map_err(|e| tree_diag(e, r.node))?;
        self.store.clear(slot);
        if let Some(s) = self.states.get_mut(slot.index()) {
            *s = StateMask::BASE;
        }
        if node_type == NodeType::Tray {
            self.shell_tray_created(id.0);
        }
        if node_type == NodeType::Window {
            self.windows.insert(id.0, windows::WindowModel::default());
            // a window is laid out even before it has children
            self.layout_touch(slot, Some(prop::WINDOW_SIZE));
        }
        if node_type == NodeType::Overlay {
            self.overlay_created(id.0);
        }
        Ok(())
    }

    fn not_app(&self, node: u32) -> Result<Slot, Diagnostic> {
        if node == NodeId::APP.0 {
            return Err(diag(
                D::WrongNodeType,
                node,
                "the app node only accepts SET, SET_DATA and RESET (spec 05.5)",
            ));
        }
        self.slot(node)
    }

    fn destroy(&mut self, r: Record) -> Result<(), Diagnostic> {
        let slot = self.not_app(r.node)?;
        // an open overlay closes while its node can still say where focus goes back
        if self.nodes.node_type(slot) == Some(NodeType::Overlay) {
            self.overlay_destroying(r.node);
        }
        let leaving = self.focus_leaving(r.node, false);
        self.layout_rechild(self.nodes.parent(slot));
        let gone = self.nodes.destroy(slot);
        self.forget(&gone);
        self.focus_hand_on(leaving);
        Ok(())
    }

    /// Destroys the overlays of destroyed template instances (each is a root of its own).
    fn destroy_doomed_overlays(&mut self) {
        // only the outermost call drains: the destroys below add to the list instead of
        // recursing, so chains of overlays cannot exhaust the stack (rule N6)
        if self.draining_overlays {
            return;
        }
        self.draining_overlays = true;
        let mut doomed = self.take_doomed_overlays();
        while let Some(o) = doomed.pop() {
            if let Some(slot) = self.nodes.slot(NodeId(o)) {
                self.overlay_destroying(o);
                let gone = self.nodes.destroy(slot);
                self.forget(&gone);
            }
            doomed.extend(self.take_doomed_overlays());
        }
        self.draining_overlays = false;
    }

    fn forget(&mut self, gone: &[crate::nodes::Destroyed]) {
        for d in gone {
            self.inspector_forget(d.id.0);
            self.lints_forget(d.id.0);
            if d.node_type == NodeType::Overlay {
                self.overlay_destroyed(d.id.0);
            }
            if matches!(d.node_type, NodeType::Menu | NodeType::MenuItem) {
                self.menu_node_destroyed(d.id.0);
            }
            self.forget_window(d);
            self.animations_removed(d.id.0);
            self.focus_removed(d.id.0);
            self.scroll_removed(d.id.0);
            self.input_removed(d.id.0);
            self.chrome_removed(d.id.0);
            self.scroll_input_removed(d.id.0);
            self.embed_removed(d.id.0);
            self.instance_removed(d.id.0);
            self.semantics_removed(d.id.0);
            self.transformed.remove(&d.id.0);
            self.layout_removed(d.slot, d.id.0);
            for p in self.pointers.values_mut() {
                p.forget(d.id.0);
            }
            self.dnd_removed(d.id.0);
            self.text_removed(d.id.0);
            self.resource_unused(d.id.0);
            self.store.clear(d.slot);
            if let Some(s) = self.states.get_mut(d.slot.index()) {
                *s = StateMask::BASE;
            }
        }
        // template overlays of destroyed instances follow (nesting is bounded by spec 05.7)
        self.destroy_doomed_overlays();
    }

    fn append(&mut self, r: Record) -> Result<(), Diagnostic> {
        let parent = self.slot(r.node)?;
        let child = self.slot(r.a)?;
        let old = self.nodes.parent(child);
        // spec 21.2: b selects the slot of a template instance; the instance's own nodes are
        // the template's
        let (parent, b) = if self.instance_built(r.node) {
            let n = self.slot_node(r.node, r.b).ok_or_else(|| {
                diag(
                    D::InvalidValue,
                    r.node,
                    format!("node {}: the template has no slot {}", r.node, r.b),
                )
            })?;
            (self.nodes.slot(NodeId(n)).unwrap_or(parent), 0)
        } else {
            (parent, r.b)
        };
        self.nodes
            .append(parent, child, b)
            .map_err(|e| tree_diag(e, r.a))?;
        self.layout_rechild(old);
        self.layout_rechild(Some(parent));
        // inherited properties (font_size for em, layout_direction) come from the new parent
        self.layout_touch(child, None);
        Ok(())
    }

    fn insert_before(&mut self, r: Record) -> Result<(), Diagnostic> {
        let parent = self.slot(r.node)?;
        let child = self.slot(r.a)?;
        let before = if r.b == 0 {
            None
        } else {
            Some(self.slot(r.b)?)
        };
        // into a template instance: the slot of `before`, else slot 0
        let parent = if self.instance_built(r.node) {
            let target = match before {
                Some(b) => self.nodes.parent(b),
                None => self
                    .slot_node(r.node, 0)
                    .and_then(|n| self.nodes.slot(NodeId(n))),
            };
            target.ok_or_else(|| {
                diag(
                    D::InvalidValue,
                    r.node,
                    format!("node {}: the template has no slot for this child", r.node),
                )
            })?
        } else {
            parent
        };
        let old = self.nodes.parent(child);
        self.nodes
            .insert_before(parent, child, before)
            .map_err(|e| tree_diag(e, r.a))?;
        self.layout_rechild(old);
        self.layout_rechild(Some(parent));
        // inherited properties (font_size for em, layout_direction) come from the new parent
        self.layout_touch(child, None);
        Ok(())
    }

    fn detach(&mut self, r: Record) -> Result<(), Diagnostic> {
        let slot = self.not_app(r.node)?;
        let leaving = self.focus_leaving(r.node, false);
        self.layout_rechild(self.nodes.parent(slot));
        self.nodes.detach(slot);
        self.focus_hand_on(leaving);
        Ok(())
    }

    fn destroy_children(&mut self, r: Record) -> Result<(), Diagnostic> {
        let slot = self.slot(r.node)?;
        let leaving = self.focus_leaving(r.node, true);
        // the children of a template's slots live in their placeholders; the template's own
        // nodes are not the app's to destroy
        if self.instance_built(r.node) {
            let placeholders = if r.b == crate::nodes::ALL_SLOTS {
                self.slot_nodes(r.node).unwrap_or_default()
            } else {
                vec![self.slot_node(r.node, r.b).ok_or_else(|| {
                    diag(
                        D::InvalidValue,
                        r.node,
                        format!("node {}: the template has no slot {}", r.node, r.b),
                    )
                })?]
            };
            for p in placeholders {
                if let Some(ps) = self.nodes.slot(NodeId(p)) {
                    self.layout_rechild(Some(ps));
                    let gone = self.nodes.destroy_children(ps, crate::nodes::ALL_SLOTS);
                    self.forget(&gone);
                }
            }
            self.focus_hand_on(leaving);
            return Ok(());
        }
        self.layout_rechild(Some(slot));
        let gone = self.nodes.destroy_children(slot, r.b);
        self.forget(&gone);
        self.focus_hand_on(leaving);
        Ok(())
    }

    // --- Properties (spec 06.2) -------------------------------------------------------------

    fn property(
        &self,
        node: u32,
        slot: Slot,
        id: u16,
    ) -> Result<&'static PropertyInfo, Diagnostic> {
        let info = PropertyInfo::get(id).ok_or_else(|| {
            diag(
                D::UnknownProperty,
                node,
                format!("node {node}: unknown property 0x{id:04x}"),
            )
        })?;
        let node_type = self.nodes.node_type(slot).unwrap_or(NodeType::App);
        let applies = if node_type == NodeType::App {
            info.group == "Application"
        } else {
            info.applies_to(node_type)
        };
        if applies {
            Ok(info)
        } else {
            Err(diag(
                D::PropertyNotApplicable,
                node,
                format!(
                    "node {node}: property {} does not apply to {}",
                    info.name,
                    node_type.name()
                ),
            ))
        }
    }

    /// Parameters have no state variants.
    fn mask_base(node: u32, b: u32) -> Result<(), Diagnostic> {
        if b == 0 {
            Ok(())
        } else {
            Err(diag(
                D::InvalidValue,
                node,
                format!("node {node}: parameters take no state variants"),
            ))
        }
    }

    fn mask(node: u32, b: u32) -> Result<StateMask, Diagnostic> {
        let known = enums::state_mask::KNOWN_BITS;
        if b & !known == 0 {
            Ok(StateMask(b))
        } else {
            Err(diag(
                D::InvalidValue,
                node,
                format!("node {node}: unknown state bits 0x{:x}", b & !known),
            ))
        }
    }

    fn set_fixed(
        &mut self,
        node: u32,
        prop_id: u16,
        b: u32,
        words: [u32; 4],
    ) -> Result<bool, Diagnostic> {
        let slot = self.slot(node)?;
        // a parameter of a template instance (dynamic property ID, spec 21.2)
        if self.is_instance(node) && prop_id >= crate::resource::template::DYNAMIC_FIRST {
            Self::mask_base(node, b)?;
            self.instance_set(node, prop_id, &Value::Fixed(words))?;
            return Ok(false);
        }
        let info = self.property(node, slot, prop_id)?;
        let mask = Self::mask(node, b)?;
        let (value, dropped) =
            validate_fixed(info, words).map_err(|e| value_diag(e, node, info))?;
        if prop_id == prop::VIRTUAL_COUNT && value[0] > crate::layout::virtual_list::MAX_ROWS {
            return Err(diag(
                D::LimitExceeded,
                node,
                format!(
                    "node {node}: virtual_count above {} rows",
                    crate::layout::virtual_list::MAX_ROWS
                ),
            ));
        }
        if prop_id == prop::OPEN && mask == StateMask::BASE && value[0] != 0 {
            self.overlay_room(node)?;
        }
        self.touch(slot, prop_id);
        self.layout_touch(slot, Some(prop_id));
        if prop_id == prop::IMAGE {
            let node = self.nodes.id(slot).0;
            self.resource_used(node, value[0]);
        }
        self.store
            .set(slot, PropertyId(prop_id), mask, Value::Fixed(value));
        self.transitions_after_set(node, Some(prop_id));
        self.note_transform(node, info);
        if prop_id == prop::SCROLL_OFFSET {
            self.scroll_offset_set(slot, value);
        }
        // a count of 0 ends the virtual list: its rows are forgotten
        if prop_id == prop::VIRTUAL_COUNT && value[0] == 0 {
            self.virtual_reset(node);
        }
        if prop_id == prop::CURSOR {
            self.cursor_dirty = true;
        }
        // the app's own value on an instance wins over the template's (its BASE value)
        if mask == StateMask::BASE {
            let _ = self.instance_set(node, prop_id, &Value::Fixed(value));
        }
        if prop_id == prop::INPUT_KIND {
            self.input_kind_set(slot);
        }
        self.property_states(slot, Some(prop_id));
        Ok(dropped)
    }

    fn set(&mut self, r: Record) -> Result<(), Diagnostic> {
        // spec 04.1: unknown flag bits are dropped; the schema has no warning code for the
        // VALIDATE report yet (docs/implementation-status.md)
        self.set_fixed(r.node, r.prop, r.b, r.v_words()).map(|_| ())
    }

    fn set_data(&mut self, batch: &Batch, r: Record) -> Result<(), Diagnostic> {
        let slot = self.slot(r.node)?;
        if self.is_instance(r.node) && r.prop >= crate::resource::template::DYNAMIC_FIRST {
            Self::mask_base(r.node, r.b)?;
            let bytes = batch
                .data(r.data_ref())
                .map_err(|e| data_diag(e, r.node, "parameter"))?;
            // spec 21.5: the DataGrid's lists are checked, its columns kept with their titles
            let stored = self.grid_param_data(r.node, r.prop, batch, bytes)?;
            let bytes = stored.as_deref().unwrap_or(bytes);
            self.instance_set(r.node, r.prop, &Value::Data(Arc::from(bytes)))?;
            return Ok(());
        }
        let info = self.property(r.node, slot, r.prop)?;
        let mask = Self::mask(r.node, r.b)?;
        let bytes = batch
            .data(r.data_ref())
            .map_err(|e| data_diag(e, r.node, info.name))?;
        match info.ty {
            ValueType::String => drop(utf8(bytes).map_err(|e| data_diag(e, r.node, info.name))?),
            ValueType::Data(format) => {
                if !bytes.is_empty() {
                    formats::validate(format, bytes, batch.data_area())
                        .map_err(|e| data_diag(e, r.node, info.name))?;
                }
            }
            _ => return Err(value_diag(ValueError::WrongCommand, r.node, info)),
        }
        // lists with references into the batch's data area (ClipboardData, FormatList) are
        // stored with what they point to: the batch's area is gone after this batch
        let owned;
        let bytes = match info.ty {
            ValueType::Data(format) if !bytes.is_empty() => match formats::ref_entry_size(format) {
                Some(size) => {
                    owned = formats::self_contained(bytes, batch.data_area(), size)
                        .map_err(|e| data_diag(e, r.node, info.name))?
                        .0;
                    owned.as_slice()
                }
                None => bytes,
            },
            _ => bytes,
        };
        self.touch(slot, r.prop);
        self.layout_touch(slot, Some(r.prop));
        self.store.set(
            slot,
            PropertyId(r.prop),
            mask,
            Value::Data(Arc::from(bytes)),
        );
        if r.prop == prop::SHORTCUT {
            self.shortcut_index(r.node);
        }
        if r.prop == prop::VALUE {
            self.input_value_set(slot);
        }
        if mask == StateMask::BASE {
            let _ = self.instance_set(r.node, r.prop, &Value::Data(Arc::from(bytes)));
        }
        Ok(())
    }

    fn reset(&mut self, r: Record) -> Result<(), Diagnostic> {
        let slot = self.slot(r.node)?;
        if self.is_instance(r.node) && r.prop >= crate::resource::template::DYNAMIC_FIRST {
            self.instance_reset(r.node, Some(r.prop));
            return Ok(());
        }
        let prop = if r.prop == 0 {
            None
        } else {
            Some(PropertyId(self.property(r.node, slot, r.prop)?.id))
        };
        let mask = if r.b == u32::MAX {
            None
        } else {
            Some(Self::mask(r.node, r.b)?)
        };
        // only what the reset actually changes may reach a window (a reset of a property that
        // was never set must not undo what the user did to the window)
        let before = self.window_spec(slot);
        self.store.reset(slot, prop, mask);
        self.transitions_after_set(r.node, prop.map(|p| p.0));
        if prop.is_none_or(|p| p.0 == prop::VIRTUAL_COUNT) {
            self.virtual_reset(r.node);
        }
        if prop.is_none_or(|p| p.0 == prop::SHORTCUT) {
            self.shortcut_index(r.node);
        }
        if prop.is_none_or(|p| p.0 == prop::VALUE) {
            self.input_value_set(slot);
        }
        if prop.is_none_or(|p| p.0 == prop::INPUT_KIND) {
            self.input_kind_set(slot);
        }
        // a full reset of an instance leaves the states to its behaviors (spec 21.3)
        if prop.is_some() || !self.is_instance(r.node) {
            self.property_states(slot, prop.map(|p| p.0));
        }
        self.touch_changed(slot, before.as_ref());
        self.layout_touch(slot, prop.map(|p| p.0));
        // the template's value comes back where the app's went, and the states its behaviors
        // derive win over the property the reset took away
        if self.is_instance(r.node) {
            self.instance_reset(r.node, prop.map(|p| p.0));
            self.behavior_states(r.node);
        }
        Ok(())
    }

    fn set_bulk(
        &mut self,
        batch: &Batch,
        r: Record,
        st: &mut BatchState,
        index: u32,
    ) -> Result<(), Diagnostic> {
        let info = PropertyInfo::get(r.prop).ok_or_else(|| {
            diag(
                D::UnknownProperty,
                0,
                format!("SET_BULK: unknown property 0x{:04x}", r.prop),
            )
        })?;
        if info.ty.is_data() {
            return Err(value_diag(ValueError::WrongCommand, 0, info));
        }
        let bytes = batch
            .data(r.data_ref())
            .map_err(|e| data_diag(e, 0, "SET_BULK entries"))?;
        let count = usize::try_from(r.a).unwrap_or(usize::MAX);
        let entries = bytes
            .get(..count.saturating_mul(20))
            .filter(|_| count.checked_mul(20).is_some())
            .ok_or_else(|| {
                diag(
                    D::DataOutOfRange,
                    0,
                    format!(
                        "SET_BULK: {} entries need {} bytes",
                        r.a,
                        count.saturating_mul(20)
                    ),
                )
            })?;
        // spec 06.2: like `a` single SETs in entry order; errors are reported per entry
        for (i, entry) in entries.chunks_exact(20).enumerate() {
            let mut c = formats::Cursor::new(entry);
            let words = (c.u32(), c.u32(), c.u32(), c.u32(), c.u32());
            let (Ok(node), Ok(w0), Ok(w1), Ok(w2), Ok(w3)) = words else {
                continue;
            };
            if let Err(mut d) = self.set_fixed(node, r.prop, r.b, [w0, w1, w2, w3]) {
                d.message = format!("SET_BULK entry {i}: {}", d.message);
                self.report(st, index, r.opcode, &d);
            }
        }
        Ok(())
    }

    // --- Diagnostics and queries ------------------------------------------------------------

    /// Milliseconds on the kernel clock: the manual clock with `DEBUG_SET` bit 5 (spec 27.1),
    /// real time otherwise.
    pub(super) fn now_ms(&self) -> f64 {
        if self.debug_flags & MANUAL_CLOCK != 0 {
            self.clock_ms
        } else {
            self.started.elapsed().as_secs_f64() * 1000.0
        }
    }

    fn advance_time(&mut self, r: Record) -> Result<(), Diagnostic> {
        let ms = r.v_f32(0);
        if self.info.platform != enums::platform::HEADLESS
            || self.debug_flags & MANUAL_CLOCK == 0
            || !ms.is_finite()
            || ms < 0.0
        {
            return Err(diag(
                D::InvalidValue,
                0,
                "DEBUG_ADVANCE_TIME needs the manual clock (DEBUG_SET bit 5, headless)",
            ));
        }
        self.clock_ms += f64::from(ms);
        Ok(())
    }

    fn query(&mut self, batch: &Batch, r: Record) {
        if self.defer_query(r.a, r.node, r.b, [r.v_f32(0), r.v_f32(1)], r.v_u32(0)) {
            return;
        }
        let mut e = Event::new(event_type::QUERY_RESULT);
        e.sub = u16::try_from(r.a).unwrap_or(u16::MAX);
        e.node = r.node;
        e.b = r.b;
        e.a = enums::query_status::OK;
        match r.a {
            query_kind::NODE_STATE => match self.nodes.slot(NodeId(r.node)) {
                Some(slot) => e.v = [self.state(slot).0, 0, 0, 0],
                None => e.a = enums::query_status::NOT_FOUND,
            },
            // spec 09.3: u32[0] property ID; the effective value, a running animation included
            query_kind::PROPERTY_VALUE => {
                let info = u16::try_from(r.v_u32(0)).ok().and_then(PropertyInfo::get);
                match (self.nodes.slot(NodeId(r.node)), info) {
                    (Some(slot), Some(info)) => match self.effective(slot, info) {
                        Resolved::Set(Value::Fixed(w)) => e.v = *w,
                        Resolved::Default(crate::schema::DefaultValue::Fixed(w)) => e.v = w,
                        Resolved::Set(Value::Data(d)) => e.data = Some(stored_payload(info, d)),
                        Resolved::Default(crate::schema::DefaultValue::Text(t)) => {
                            e.data = Some(Payload::plain(t.as_bytes()));
                        }
                        // the platform's value is not known here yet
                        Resolved::Default(_) => e.a = enums::query_status::UNSUPPORTED,
                    },
                    _ => e.a = enums::query_status::NOT_FOUND,
                }
            }
            query_kind::CAPABILITIES => {
                e.data = Some(platform_info::capabilities(self.info, self.renderer));
            }
            query_kind::SYSTEM_SETTINGS => e.data = Some(platform_info::system_settings()),
            query_kind::CLIPBOARD_READ => self.clipboard_read_query(batch, r, &mut e),
            query_kind::CLIPBOARD_FORMATS => self.clipboard_formats_query(&mut e),
            // spec 09.1: platform queries may take frames; this one waits for the first report
            query_kind::MONITORS => {
                if !self.monitors_query(&mut e) {
                    return;
                }
            }
            query_kind::WINDOW_GEOMETRY => self.window_geometry_query(r.node, &mut e),
            // spec 09.3: f32[0] maximum width, u32[2..3] DataRef to the UTF-8 text
            query_kind::TEXT_MEASURE => {
                let text = batch
                    .data(DataRef {
                        offset: r.v_u32(2),
                        length: r.v_u32(3),
                    })
                    .ok()
                    .and_then(|bytes| utf8(bytes).ok());
                match text.and_then(|t| self.measure_query(r.node, t, r.v_f32(0))) {
                    Some(m) => {
                        e.v = [
                            m.width.to_bits(),
                            m.height.to_bits(),
                            m.baseline.to_bits(),
                            m.lines,
                        ];
                    }
                    None if text.is_none() => e.a = enums::query_status::FAILED,
                    None => e.a = enums::query_status::NOT_FOUND,
                }
            }
            // spec 09.3: the ParamList of a registered template
            query_kind::TEMPLATE_INFO => match self.template_file(r.node) {
                Some(file) => e.data = resources::template_info(r.node, &file),
                None => e.a = enums::query_status::NOT_FOUND,
            },
            // spec 09.3: the families the text engine finds, as a StringList
            query_kind::FONT_FAMILIES => {
                let list = formats::encode_string_list(&self.font_families());
                e.data = Some(Payload::plain(&list));
            }
            _ => e.a = enums::query_status::UNSUPPORTED,
        }
        self.events.push(e);
    }
}

mod a11y_pass;
mod agent;
pub(crate) use agent::{AgentInfo, tree_changed};
mod animation;
mod behavior;
mod clipboard;
mod datagrid;
mod datagrid_input;
mod debug_pass;
mod displays;
mod dnd;
mod edit;
mod embed;
mod focus;
mod input;
mod inspector;
mod inspector_view;
mod instance;
mod layout_pass;
mod lint_pass;
mod menu;
mod overlay;
mod render_pass;
pub(super) mod resources;
mod scroll;
mod scroll_input;
mod services;
mod shell;
mod text_pass;
mod theme;
mod titlebar;
mod windows;

#[cfg(test)]
mod tests;
