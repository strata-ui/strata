//! The app: renders the model's view, diffs it into one batch per frame, dispatches events.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::fmt;
use std::future::Future;
use std::pin::Pin;
use std::rc::Rc;
use std::task::{Context as TaskContext, Poll, Waker};

use strata::{Config, Context};
use strata_binding::ids::{event_type, node_type, window_action};
use strata_binding::{Batch, Event, ReadError, WrongType, read_events};

use crate::element::{Element, HandlerFn, Key, PropValue};

/// `StrataInitFlags` (spec 02.1) are not in the schema yet; this mirrors the spec.
const HEADLESS: u32 = 1 << 1;
/// Event buffer flag `MORE` (spec 03.2).
const MORE: u16 = 1;
const EVENT_BUFFER: usize = 1 << 20;
/// The event buffer grows up to this size for events that do not fit.
const MAX_EVENT_BUFFER: usize = 256 << 20;
/// Spec 05.2: app node IDs.
const LAST_ID: u32 = 0x7FFF_FFFF;
/// `wait` gives up after this many frames without the answer.
const MAX_WAIT_FRAMES: u32 = 10_000;

/// A model with messages: the app's state and how it looks.
pub trait Application {
    /// What handlers send to [`Application::update`].
    type Msg: 'static;

    /// Changes the model; the app renders again before the next frame.
    fn update(&mut self, msg: Self::Msg);

    /// The windows as elements (window nodes at the top).
    fn view(&self) -> Vec<Element<Self::Msg>>;
}

/// What went wrong.
#[derive(Debug)]
pub enum Error {
    /// A core function failed (spec 24.1).
    Core(strata::Error),
    /// The core wrote an event buffer layer 1 cannot read.
    Read(ReadError),
    /// A property got a value of another type.
    WrongType(WrongType),
    /// [`App::wait`] saw no answer within its frame budget.
    NoAnswer,
    /// The node ID range is used up (spec 05.2).
    IdsExhausted,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Core(e) => write!(f, "core error {e:?}"),
            Self::Read(e) => write!(f, "unreadable event buffer: {}", e.0),
            Self::WrongType(e) => write!(f, "wrong value type: {e:?}"),
            Self::NoAnswer => f.write_str("no answer to the query"),
            Self::IdsExhausted => f.write_str("the node ID range is used up"),
        }
    }
}

impl std::error::Error for Error {}

impl From<strata::Error> for Error {
    fn from(e: strata::Error) -> Self {
        Self::Core(e)
    }
}

impl From<ReadError> for Error {
    fn from(e: ReadError) -> Self {
        Self::Read(e)
    }
}

impl From<WrongType> for Error {
    fn from(e: WrongType) -> Self {
        Self::WrongType(e)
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

/// What the core shows for one element.
#[derive(Clone, Debug)]
struct Mounted {
    node: u32,
    kind: u32,
    key: Option<Key>,
    props: Vec<(u16, u32, PropValue)>,
    events: u32,
    children: Vec<Mounted>,
}

#[derive(Clone, PartialEq, Eq, Hash)]
enum MatchKey {
    Key(Key),
    Position(usize, u32),
}

fn match_key(key: Option<&Key>, kind: u32, index: usize) -> MatchKey {
    key.map_or(MatchKey::Position(index, kind), |k| {
        MatchKey::Key(k.clone())
    })
}

type Handlers<M> = HashMap<u32, Vec<(u16, HandlerFn<M>)>>;

/// Writes the difference between the mounted tree and a new view into one batch.
struct Reconciler<'a, M> {
    batch: Batch,
    next_id: &'a mut u32,
    handlers: &'a mut Handlers<M>,
    destroyed: Vec<u32>,
}

impl<M: 'static> Reconciler<'_, M> {
    fn allocate(&mut self) -> Result<u32, Error> {
        let node = *self.next_id;
        if node > LAST_ID {
            return Err(Error::IdsExhausted);
        }
        *self.next_id += 1;
        Ok(node)
    }

    fn mount(&mut self, element: Element<M>) -> Result<Mounted, Error> {
        let node = self.allocate()?;
        self.batch.create(node, element.kind);
        for (id, state, value) in &element.props {
            self.batch
                .set_property(node, *id, value.as_value(), *state)?;
        }
        let events = element.event_mask();
        if events != 0 {
            self.batch.set_events(node, events, 0);
        }
        self.set_handlers(node, element.handlers);
        let mut children = Vec::with_capacity(element.children.len());
        for child in element.children {
            let mounted = self.mount(child)?;
            self.batch.append(node, mounted.node, 0);
            children.push(mounted);
        }
        if element.kind == node_type::WINDOW {
            self.batch.window_action(node, window_action::SHOW);
        }
        Ok(Mounted {
            node,
            kind: element.kind,
            key: element.key,
            props: element.props,
            events,
            children,
        })
    }

    fn set_handlers(&mut self, node: u32, handlers: Vec<(u16, HandlerFn<M>)>) {
        if handlers.is_empty() {
            self.handlers.remove(&node);
        } else {
            self.handlers.insert(node, handlers);
        }
    }

    /// `element` where `mounted` was; the caller made sure the kinds match.
    fn patch(&mut self, mut mounted: Mounted, element: Element<M>) -> Result<Mounted, Error> {
        let node = mounted.node;
        for (id, state, value) in &element.props {
            let before = mounted
                .props
                .iter()
                .find(|(p, s, _)| p == id && s == state)
                .map(|(_, _, v)| v);
            if !before.is_some_and(|b| b.same(value)) {
                self.batch
                    .set_property(node, *id, value.as_value(), *state)?;
            }
        }
        for (id, state, _) in &mounted.props {
            if !element.props.iter().any(|(p, s, _)| p == id && s == state) {
                self.batch.reset(node, *id, *state);
            }
        }
        let events = element.event_mask();
        if events != mounted.events {
            self.batch.set_events(node, events, 0);
        }
        self.set_handlers(node, element.handlers);
        let old = std::mem::take(&mut mounted.children);
        mounted.children = self.children(node, old, element.children)?;
        mounted.props = element.props;
        mounted.events = events;
        mounted.key = element.key;
        Ok(mounted)
    }

    /// Keyed diffing of a child list (spec 23.4); `parent` 0 for the top-level windows.
    fn children(
        &mut self,
        parent: u32,
        old: Vec<Mounted>,
        new: Vec<Element<M>>,
    ) -> Result<Vec<Mounted>, Error> {
        let by_key: HashMap<MatchKey, usize> = old
            .iter()
            .enumerate()
            .map(|(i, m)| (match_key(m.key.as_ref(), m.kind, i), i))
            .collect();
        let mut old: Vec<Option<Mounted>> = old.into_iter().map(Some).collect();
        let mut result = Vec::with_capacity(new.len());
        // per new child the index it had, or None for a new node
        let mut previous: Vec<Option<usize>> = Vec::with_capacity(new.len());
        for (i, element) in new.into_iter().enumerate() {
            let found = by_key
                .get(&match_key(element.key.as_ref(), element.kind, i))
                .copied()
                .filter(|&j| old[j].as_ref().is_some_and(|m| m.kind == element.kind));
            if let Some(j) = found
                && let Some(before) = old[j].take()
            {
                result.push(self.patch(before, element)?);
                previous.push(Some(j));
            } else {
                result.push(self.mount(element)?);
                previous.push(None);
            }
        }
        for mounted in old.into_iter().flatten() {
            self.unmount(&mounted);
        }
        if parent != 0 {
            let kept: Vec<usize> = (0..result.len())
                .filter(|&i| previous[i].is_some())
                .collect();
            let order: Vec<usize> = kept.iter().filter_map(|&i| previous[i]).collect();
            let stay: HashSet<usize> = longest_increasing(&order)
                .into_iter()
                .map(|k| kept[k])
                .collect();
            // from the end: each child that is new or moved goes before the one after it
            let mut following = 0;
            for i in (0..result.len()).rev() {
                if !stay.contains(&i) {
                    // reference 0 appends at the end (spec 06: INSERT_BEFORE)
                    self.batch.insert_before(parent, result[i].node, following);
                }
                following = result[i].node;
            }
        }
        Ok(result)
    }

    /// One `DESTROY` for the subtree; its handlers go too.
    fn unmount(&mut self, mounted: &Mounted) {
        self.batch.destroy(mounted.node);
        self.forget(mounted);
    }

    fn forget(&mut self, mounted: &Mounted) {
        self.handlers.remove(&mounted.node);
        self.destroyed.push(mounted.node);
        for child in &mounted.children {
            self.forget(child);
        }
    }
}

/// Positions (into `values`) of one longest strictly increasing subsequence.
fn longest_increasing(values: &[usize]) -> Vec<usize> {
    let mut tails: Vec<usize> = Vec::new();
    let mut previous = vec![usize::MAX; values.len()];
    for (i, &value) in values.iter().enumerate() {
        let at = tails.partition_point(|&t| values[t] < value);
        if at > 0 {
            previous[i] = tails[at - 1];
        }
        if at == tails.len() {
            tails.push(i);
        } else {
            tails[at] = i;
        }
    }
    let mut out = Vec::with_capacity(tails.len());
    let mut i = tails.last().copied().unwrap_or(usize::MAX);
    while i != usize::MAX {
        out.push(i);
        i = previous[i];
    }
    out.reverse();
    out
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
    ///
    /// # Errors
    ///
    /// [`Error::WrongType`] for a property with a value of another type, [`Error::Core`]
    /// when the submit fails, [`Error::IdsExhausted`]. After an error nothing changed: the
    /// core shows what it showed, and the app still knows it.
    pub fn render(&mut self) -> Result<(), Error> {
        let view = self.model.view();
        // the diff works on copies; only a submitted batch makes them the app's state
        let mut handlers = self.handlers.clone();
        let mut next_id = self.next_id;
        let mut reconciler = Reconciler {
            batch: Batch::new(0, 0),
            next_id: &mut next_id,
            handlers: &mut handlers,
            destroyed: Vec::new(),
        };
        let mounted = reconciler.children(0, self.mounted.clone(), view);
        let Reconciler {
            mut batch,
            destroyed,
            ..
        } = reconciler;
        // IDs stay monotonic even when this render fails (spec 05.2)
        self.next_id = next_id;
        let mounted = mounted?;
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

    fn frame(&mut self, timeout_ms: i32) -> Result<Vec<Event>, Error> {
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
            let (flags, events) = read_events(self.buffer.get(..written).unwrap_or(&[]))?;
            out.extend(events);
            if flags & MORE == 0 {
                return Ok(out);
            }
            timeout = 0;
        }
    }

    fn answer(&mut self, event: &Event) -> bool {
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

#[cfg(test)]
mod tests {
    use super::longest_increasing;

    #[test]
    fn the_longest_increasing_subsequence_keeps_the_most_nodes_in_place() {
        assert_eq!(longest_increasing(&[]), Vec::<usize>::new());
        assert_eq!(longest_increasing(&[2, 0, 1]), [1, 2]);
        assert_eq!(longest_increasing(&[0, 1, 2]), [0, 1, 2]);
        assert_eq!(longest_increasing(&[3, 2, 1, 0]).len(), 1);
    }
}
