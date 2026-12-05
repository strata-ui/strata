//! The app: renders the model's view, diffs it into one batch per frame, dispatches events.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::fmt;
use std::future::Future;
use std::pin::Pin;
use std::rc::Rc;
use std::task::{Context as TaskContext, Poll, Waker};

use strata::{Config, Context};
use strata_binding::ids::{event_type, node_type};
use strata_binding::{Batch, Event, read_events};

mod resources;

use resources::read_settings;

use crate::diff::{Handlers, Mounted, Reconciler, widgets_of};
use crate::element::{Element, Key};
use crate::error::Error;
use crate::settings::SystemSettings;
use crate::style::{Style, ThemeMode};
use crate::widget::{Templates, WidgetInfo};

/// `StrataInitFlags` (spec 02.1) are not in the schema yet; this mirrors the spec.
const HEADLESS: u32 = 1 << 1;
/// Event buffer flag `MORE` (spec 03.2).
const MORE: u16 = 1;
const EVENT_BUFFER: usize = 1 << 20;
/// The event buffer grows up to this size for events that do not fit.
const MAX_EVENT_BUFFER: usize = 256 << 20;
/// `wait` gives up after this many frames without the answer.
const MAX_WAIT_FRAMES: u32 = 10_000;
/// The diagnostics kept until [`App::take_diagnostics`]; later ones are dropped.
const MAX_DIAGNOSTICS: usize = 1024;

/// A model with messages: the app's state and how it looks.
pub trait Application {
    /// What handlers send to [`Application::update`].
    type Msg: 'static;

    /// Changes the model; the app renders again before the next frame.
    fn update(&mut self, msg: Self::Msg);

    /// The windows as elements (window nodes at the top).
    fn view(&self) -> Vec<Element<Self::Msg>>;

    /// The style the model wants (spec 22.6); `None` keeps what [`App::set_style`] set.
    fn style(&self) -> Option<Style> {
        None
    }

    /// The theme mode the model wants (spec 22.2); `None` keeps what
    /// [`App::set_theme_mode`] set.
    fn theme_mode(&self) -> Option<ThemeMode> {
        None
    }

    /// The system settings changed (`SYSTEM_SETTINGS` on the app node, spec 08: once after
    /// startup and on every change, e.g. light and dark): a message for
    /// [`Application::update`], or `None`. The core follows the system's color scheme by
    /// itself with [`ThemeMode::Auto`]; this is for what the model shows of it.
    fn on_system_settings(&self, settings: &SystemSettings) -> Option<Self::Msg> {
        let _ = settings;
        None
    }
}

#[derive(Debug, Default)]
struct QueryState {
    result: Option<Event>,
    waker: Option<Waker>,
}

/// The answer to a `QUERY` (spec 09): a future fulfilled by the frame that delivers its
/// `QUERY_RESULT`, or waited for with [`App::wait`].
#[derive(Clone, Debug)]
pub struct Query(Rc<RefCell<QueryState>>);

impl Query {
    /// The answer, once it arrived.
    pub fn result(&self) -> Option<Event> {
        self.0.borrow().result.clone()
    }
}

impl Future for Query {
    type Output = Event;

    fn poll(self: Pin<&mut Self>, cx: &mut TaskContext<'_>) -> Poll<Event> {
        let mut state = self.0.borrow_mut();
        if let Some(event) = state.result.clone() {
            return Poll::Ready(event);
        }
        state.waker = Some(cx.waker().clone());
        Poll::Pending
    }
}

/// Runs an [`Application`] in a Strata context (spec 23.4).
pub struct App<A: Application> {
    context: Context,
    model: A,
    mounted: Vec<Mounted>,
    handlers: Handlers<A::Msg>,
    next_id: u32,
    next_batch: u32,
    next_request: u32,
    queries: HashMap<u32, Query>,
    pending: Vec<Event>,
    buffer: Vec<u8>,
    windows: HashSet<u32>,
    closed: HashSet<u32>,
    had_windows: bool,
    dirty: bool,
    /// [`App::quit`] was called or every window is gone; [`App::run`] returns at once.
    stopped: bool,
    templates: Templates,
    /// The widget of every mounted instance.
    instances: HashMap<u32, Rc<WidgetInfo>>,
    next_resource: u32,
    /// What [`App::set_style`] and [`App::set_theme_mode`] chose.
    chosen_style: Style,
    chosen_mode: ThemeMode,
    /// What the core shows.
    style: Style,
    theme_mode: ThemeMode,
    style_resources: HashMap<Style, u32>,
    /// `DIAGNOSTIC` and `RESOURCE_FAILED` events not taken yet.
    diagnostics: Vec<Event>,
    /// The system settings of each `SYSTEM_SETTINGS` read and not dispatched yet, in order
    /// (`None` for an unreadable one).
    settings_due: std::collections::VecDeque<Option<SystemSettings>>,
    /// The last system settings dispatched.
    system_settings: Option<SystemSettings>,
}

impl<A: Application> fmt::Debug for App<A> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("App")
            .field("mounted", &self.mounted)
            .field("windows", &self.windows)
            .finish_non_exhaustive()
    }
}

impl<A: Application> App<A> {
    /// Creates a context (`headless` for tests, spec 27.1) and renders the first view.
    ///
    /// # Errors
    ///
    /// [`Error::Core`] when `strata_init` fails, or what [`App::render`] reports.
    pub fn new(app_id: &str, app_name: &str, headless: bool, model: A) -> Result<Self, Error> {
        let config = Config {
            flags: if headless { HEADLESS } else { 0 },
            app_id: app_id.to_owned(),
            app_name: app_name.to_owned(),
            ..Config::default()
        };
        Self::with_config(&config, model)
    }

    /// Like [`App::new`] with a full configuration (spec 02.1).
    ///
    /// # Errors
    ///
    /// [`Error::Core`] when `strata_init` fails, or what [`App::render`] reports.
    pub fn with_config(config: &Config, model: A) -> Result<Self, Error> {
        let mut app = Self {
            context: Context::new(config)?,
            model,
            mounted: Vec::new(),
            handlers: HashMap::new(),
            next_id: 1,
            next_batch: 1,
            next_request: 1,
            queries: HashMap::new(),
            pending: Vec::new(),
            buffer: vec![0; EVENT_BUFFER],
            windows: HashSet::new(),
            closed: HashSet::new(),
            had_windows: false,
            dirty: false,
            stopped: false,
            templates: Templates::default(),
            instances: HashMap::new(),
            next_resource: 1,
            chosen_style: Style::default(),
            chosen_mode: ThemeMode::default(),
            style: Style::default(),
            theme_mode: ThemeMode::default(),
            style_resources: HashMap::new(),
            diagnostics: Vec::new(),
            settings_due: std::collections::VecDeque::new(),
            system_settings: None,
        };
        app.render()?;
        Ok(app)
    }

    /// The model.
    pub fn model(&self) -> &A {
        &self.model
    }

    /// The model, for changes outside of messages; the app renders again before the next
    /// frame.
    pub fn model_mut(&mut self) -> &mut A {
        self.dirty = true;
        &mut self.model
    }

    /// The context, for commands the description does not cover. Dropping the app shuts it
    /// down: clones and submitters taken from it fail with `ShutDown` afterwards.
    pub fn context(&self) -> &Context {
        &self.context
    }

    /// Sends a message as if a handler had answered with it.
    pub fn send(&mut self, msg: A::Msg) {
        self.model.update(msg);
        self.dirty = true;
    }

    /// The node of the first mounted element (in tree order) with this key.
    pub fn find(&self, key: &Key) -> Option<u32> {
        let mut stack: Vec<&Mounted> = self.mounted.iter().rev().collect();
        while let Some(m) = stack.pop() {
            if m.key.as_ref() == Some(key) {
                return Some(m.node);
            }
            stack.extend(m.children.iter().rev());
        }
        None
    }

    /// Renders the view now and submits the difference as one batch (nothing if unchanged).
    /// Templates the view uses for the first time are registered before; the frames that
    /// takes keep their events for the next [`App::step`].
    ///
    /// # Errors
    ///
    /// [`Error::WrongType`] for a property with a value of another type, the widget errors
    /// ([`Error::UnknownWidget`], [`Error::UnknownParam`], [`Error::ParamType`],
    /// [`Error::UnknownSlot`], [`Error::Template`]), [`Error::Core`] when the submit fails,
    /// [`Error::IdsExhausted`]. After an error nothing changed: the core shows what it
    /// showed, and the app still knows it.
    pub fn render(&mut self) -> Result<(), Error> {
        let view = self.model.view();
        let mut names = Vec::new();
        widgets_of(&view, &mut names);
        self.register(&names)?;
        // the diff works on copies; only a submitted batch makes them the app's state
        let mut handlers = self.handlers.clone();
        let mut instances = self.instances.clone();
        let mut next_id = self.next_id;
        let mut reconciler = Reconciler {
            batch: Batch::new(0, 0),
            next_id: &mut next_id,
            handlers: &mut handlers,
            instances: &mut instances,
            templates: &self.templates,
            destroyed: Vec::new(),
        };
        let mounted = reconciler.children(0, None, self.mounted.clone(), view);
        let Reconciler {
            mut batch,
            destroyed,
            ..
        } = reconciler;
        // IDs stay monotonic even when this render fails (spec 05.2)
        self.next_id = next_id;
        let mounted = mounted?;
        let style = self.model.style().unwrap_or(self.chosen_style);
        let mode = self
            .model
            .theme_mode()
            .unwrap_or_else(|| self.chosen_mode.clone());
        let created = self.appearance(&mut batch, style, &mode)?;
        let bytes = batch.finish();
        // header word 2: the record count
        if bytes.get(8..12).is_some_and(|count| count != [0; 4]) {
            batch.batch_id = self.next_batch;
            self.next_batch = self.next_batch.wrapping_add(1);
            self.context.submit(&batch.finish())?;
        }
        self.dirty = false;
        self.mounted = mounted;
        self.handlers = handlers;
        self.instances = instances;
        if let Some((style, id)) = created {
            self.style_resources.insert(style, id);
        }
        self.style = style;
        self.theme_mode = mode;
        for node in destroyed {
            self.windows.remove(&node);
            self.closed.remove(&node);
        }
        for m in &self.mounted {
            if m.kind == node_type::WINDOW {
                self.windows.insert(m.node);
                self.had_windows = true;
            }
        }
        Ok(())
    }

    /// Sends `QUERY` now (spec 09); the answer fulfills the returned [`Query`].
    ///
    /// # Errors
    ///
    /// [`Error::Core`] when the submit fails, or what a due [`App::render`] reports.
    pub fn query(&mut self, kind: u32, node: u32, v: [u32; 4]) -> Result<Query, Error> {
        self.query_data(kind, node, v, None)
    }

    /// [`App::query`] with a data area: `data` goes in, its `DataRef` into `v[2..3]`
    /// (`text_measure`, `clipboard_read` with a MIME type, spec 09.3).
    ///
    /// # Errors
    ///
    /// [`Error::Core`] when the submit fails, or what a due [`App::render`] reports.
    pub fn query_with_data(
        &mut self,
        kind: u32,
        node: u32,
        v: [u32; 2],
        data: &[u8],
    ) -> Result<Query, Error> {
        self.query_data(kind, node, [v[0], v[1], 0, 0], Some(data))
    }

    fn query_data(
        &mut self,
        kind: u32,
        node: u32,
        mut v: [u32; 4],
        data: Option<&[u8]>,
    ) -> Result<Query, Error> {
        // a render still due goes first, so the query sees the nodes the view has now
        if self.dirty {
            self.render()?;
        }
        let request = self.next_request;
        self.next_request = self.next_request.wrapping_add(1);
        let query = Query(Rc::default());
        self.queries.insert(request, query.clone());
        let mut batch = Batch::new(self.next_batch, 0);
        self.next_batch = self.next_batch.wrapping_add(1);
        if let Some(data) = data {
            let [offset, length] = batch.data(data);
            v[2] = offset;
            v[3] = length;
        }
        batch.query(node, kind, request, v);
        self.context.submit(&batch.finish())?;
        Ok(query)
    }

    /// Seemingly synchronous query (spec 09.2): frames with timeout 0 until the answer;
    /// other events are kept and dispatched by the next [`App::step`].
    ///
    /// # Errors
    ///
    /// [`Error::NoAnswer`] after 10,000 frames without it, or a frame error.
    pub fn wait(&mut self, query: &Query) -> Result<Event, Error> {
        for _ in 0..MAX_WAIT_FRAMES {
            if let Some(event) = query.result() {
                return Ok(event);
            }
            for event in self.frame(0)? {
                if !self.answer(&event) {
                    self.pending.push(event);
                }
            }
        }
        query.result().ok_or(Error::NoAnswer)
    }

    pub(super) fn frame(&mut self, timeout_ms: i32) -> Result<Vec<Event>, Error> {
        let mut out = Vec::new();
        let mut timeout = timeout_ms;
        loop {
            let written = match self.context.frame(timeout, &mut self.buffer) {
                Ok(frame) => frame.written,
                // spec 02.2: an event larger than the buffer stays queued; a larger buffer
                // takes it
                Err(strata::Error::InvalidArgument) if self.buffer.len() < MAX_EVENT_BUFFER => {
                    self.buffer.resize(self.buffer.len() * 2, 0);
                    timeout = 0;
                    continue;
                }
                Err(error) => {
                    // what earlier rounds read is delivered later
                    self.pending.extend(out);
                    return Err(error.into());
                }
            };
            let buf = self.buffer.get(..written).unwrap_or(&[]);
            let (flags, mut events) = read_events(buf)?;
            self.param_data(buf, &mut events);
            self.settings_due.extend(read_settings(buf, &events));
            out.extend(events);
            if flags & MORE == 0 {
                return Ok(out);
            }
            timeout = 0;
        }
    }

    pub(super) fn answer(&mut self, event: &Event) -> bool {
        if event.ty != event_type::QUERY_RESULT {
            return false;
        }
        let Some(query) = self.queries.remove(&event.b) else {
            return false;
        };
        let waker = {
            let mut state = query.0.borrow_mut();
            state.result = Some(event.clone());
            state.waker.take()
        };
        if let Some(waker) = waker {
            waker.wake();
        }
        true
    }

    /// Runs the handlers of `events` (and of events kept by [`App::wait`]), then renders if
    /// a message changed the model.
    ///
    /// # Errors
    ///
    /// What [`App::render`] reports.
    pub fn dispatch(&mut self, events: Vec<Event>) -> Result<(), Error> {
        let mut all = std::mem::take(&mut self.pending);
        all.extend(events);
        for event in all {
            if self.answer(&event) {
                continue;
            }
            if event.ty == event_type::WINDOW_CLOSED && self.windows.contains(&event.node) {
                self.closed.insert(event.node);
            }
            if event.ty == event_type::SYSTEM_SETTINGS {
                self.settings_changed();
                continue;
            }
            if matches!(
                event.ty,
                event_type::DIAGNOSTIC | event_type::RESOURCE_FAILED
            ) && self.diagnostics.len() < MAX_DIAGNOSTICS
            {
                self.diagnostics.push(event.clone());
            }
            let handler = self
                .handlers
                .get(&event.node)
                .and_then(|list| list.iter().find(|(ty, _)| *ty == event.ty))
                .map(|(_, h)| Rc::clone(h));
            if let Some(msg) = handler.and_then(|h| h(&event)) {
                self.model.update(msg);
                self.dirty = true;
            }
        }
        if self.dirty {
            self.render()?;
        }
        // every window closed, or removed from the view
        if self.had_windows && self.windows.is_subset(&self.closed) {
            self.stopped = true;
        }
        Ok(())
    }

    /// One frame: waits up to `timeout_ms` (-1: until an event; not while events kept by
    /// [`App::wait`] are due), dispatches, renders.
    ///
    /// # Errors
    ///
    /// A frame error or what [`App::render`] reports.
    pub fn step(&mut self, timeout_ms: i32) -> Result<(), Error> {
        // events a `wait` kept are due now, so the frame does not wait then
        let timeout = if self.pending.is_empty() {
            timeout_ms
        } else {
            0
        };
        let events = self.frame(timeout)?;
        self.dispatch(events)
    }

    /// Runs until [`App::quit`] or until every window is closed.
    ///
    /// # Errors
    ///
    /// The first error of a frame.
    pub fn run(&mut self) -> Result<(), Error> {
        while !self.stopped {
            self.step(-1)?;
        }
        Ok(())
    }

    /// The `DIAGNOSTIC` events (spec 24.2: `sub` is the severity, `data` the message) and
    /// `RESOURCE_FAILED` events (a style, spec 22.6) dispatched since the last call; the
    /// first 1,024 are kept. A command the core rejected changes nothing but shows here.
    pub fn take_diagnostics(&mut self) -> Vec<Event> {
        std::mem::take(&mut self.diagnostics)
    }

    /// The system settings of the last `SYSTEM_SETTINGS` dispatched (spec 04.4).
    pub fn system_settings(&self) -> Option<&SystemSettings> {
        self.system_settings.as_ref()
    }

    /// Ends [`App::run`] after the current frame, or makes a later `run` return at once.
    pub fn quit(&mut self) {
        self.stopped = true;
    }
}

impl<A: Application> Drop for App<A> {
    fn drop(&mut self) {
        // a failed shutdown leaves nothing the app could still do
        let _ = self.context.shutdown();
    }
}
