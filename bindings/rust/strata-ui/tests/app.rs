//! Layer 2 against the headless core (spec 23.4, 09.2, 27.1).
#![expect(
    clippy::unwrap_used,
    reason = "tests fail loudly on an unexpected error"
)]

use std::future::Future;
use std::pin::pin;
use std::sync::Mutex;
use std::task::{Context as TaskContext, Poll, Waker};

use strata_binding::Batch;
use strata_ui::ids::{
    event_type, host_pointer_kind, mouse_button, node_type, prop, query_kind, query_status,
};
use strata_ui::{App, Application, Element, Event, Key, PropValue, button, label, window};

/// One context per process (spec 02.2): the tests take turns.
static CORE: Mutex<()> = Mutex::new(());

const QUERY_A11Y_SNAPSHOT: u32 = 17;

fn click<A: Application>(app: &mut App<A>, window: u32, node: u32) {
    let rect = app.query(query_kind::NODE_RECT, node, [0; 4]).unwrap();
    let [left, top, width, height] = app.wait(&rect).unwrap().v_f32();
    let mut batch = Batch::new(0, 0);
    for kind in [host_pointer_kind::DOWN, host_pointer_kind::UP] {
        let v = [
            (left + width / 2.0).to_bits(),
            (top + height / 2.0).to_bits(),
            0,
            0,
        ];
        batch.host_pointer(window, kind, mouse_button::PRIMARY, v);
    }
    app.context().submit(&batch.finish()).unwrap();
}

/// The names in the semantics tree below `node`, in tree order.
fn names<A: Application>(app: &mut App<A>, node: u32) -> Vec<String> {
    let query = app.query(QUERY_A11Y_SNAPSHOT, node, [0; 4]).unwrap();
    let answer = app.wait(&query).unwrap();
    assert_eq!(answer.a, query_status::OK);
    let tree: serde_json::Value = serde_json::from_slice(&answer.data.unwrap()).unwrap();
    let mut out = Vec::new();
    let mut stack = vec![&tree];
    while let Some(n) = stack.pop() {
        if let Some(name) = n.get("name").and_then(|v| v.as_str())
            && !name.is_empty()
        {
            out.push(name.to_owned());
        }
        if let Some(children) = n.get("children").and_then(|c| c.as_array()) {
            stack.extend(children.iter().rev());
        }
    }
    out
}

#[derive(Clone, Copy, Debug)]
enum CounterMsg {
    Plus,
    Click,
}

#[derive(Default)]
struct Counter {
    count: u32,
    clicks: u32,
}

impl Application for Counter {
    type Msg = CounterMsg;

    fn update(&mut self, msg: CounterMsg) {
        match msg {
            CounterMsg::Plus => self.count += 1,
            CounterMsg::Click => self.clicks += 1,
        }
    }

    fn view(&self) -> Vec<Element<CounterMsg>> {
        vec![
            window("Counter")
                .key("window")
                .child(label(&self.count.to_string()).key("count"))
                .child(
                    button("+1", CounterMsg::Plus)
                        .key("plus")
                        .px(prop::WIDTH, 80.0)
                        .px(prop::HEIGHT, 30.0)
                        .on(event_type::CLICK, |_| Some(CounterMsg::Click)),
                ),
        ]
    }
}

#[test]
fn messages_from_clicks_update_the_model_and_the_text_in_place() {
    let _core = CORE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let mut app = App::new("dev.strata.tests.ui", "UI test", true, Counter::default()).unwrap();
    let window = app.find(&Key::from("window")).unwrap();
    let plus = app.find(&Key::from("plus")).unwrap();
    let text = app.find(&Key::from("count")).unwrap();
    for _ in 0..3 {
        click(&mut app, window, plus);
        for _ in 0..20 {
            app.step(0).unwrap();
        }
    }
    assert_eq!(app.model().count, 3);
    // CLICK needs the `events` bit, which the handler set by itself
    assert_eq!(app.model().clicks, 3);
    assert_eq!(app.find(&Key::from("count")), Some(text));
    assert!(names(&mut app, window).contains(&"3".to_owned()));
}

struct List(Vec<&'static str>);

impl Application for List {
    type Msg = ();

    fn update(&mut self, (): ()) {}

    fn view(&self) -> Vec<Element<()>> {
        vec![
            Element::new(node_type::WINDOW).key("window").children(
                self.0
                    .iter()
                    .map(|item| label(&format!("item {item}")).key(*item)),
            ),
        ]
    }
}

#[test]
fn keyed_children_keep_their_nodes_and_move() {
    let _core = CORE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let mut app = App::new(
        "dev.strata.tests.ui",
        "UI test",
        true,
        List(vec!["a", "b", "c"]),
    )
    .unwrap();
    let window = app.find(&Key::from("window")).unwrap();
    let before: Vec<u32> = ["a", "b", "c"]
        .iter()
        .map(|k| app.find(&Key::from(*k)).unwrap())
        .collect();
    app.model_mut().0 = vec!["c", "a"];
    app.render().unwrap();
    assert_eq!(app.find(&Key::from("c")), Some(before[2]));
    assert_eq!(app.find(&Key::from("a")), Some(before[0]));
    assert_eq!(app.find(&Key::from("b")), None);
    assert_eq!(names(&mut app, window), ["item c", "item a"]);
    let state = app
        .query(query_kind::NODE_STATE, before[1], [0; 4])
        .unwrap();
    assert_ne!(app.wait(&state).unwrap().a, query_status::OK);
}

struct Go(Vec<u32>);

impl Application for Go {
    type Msg = u32;

    fn update(&mut self, node: u32) {
        self.0.push(node);
    }

    fn view(&self) -> Vec<Element<u32>> {
        vec![
            window("Go").key("window").child(
                Element::new(node_type::BOX)
                    .key("go")
                    .flag(prop::ACTIVATABLE, true)
                    .px(prop::WIDTH, 60.0)
                    .px(prop::HEIGHT, 30.0)
                    .on(event_type::ACTIVATE, |e: &Event| Some(e.node)),
            ),
        ]
    }
}

#[test]
fn waiting_for_a_query_keeps_other_events_and_queries_are_futures() {
    let _core = CORE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let mut app = App::new("dev.strata.tests.ui", "UI test", true, Go(Vec::new())).unwrap();
    let window = app.find(&Key::from("window")).unwrap();
    let go = app.find(&Key::from("go")).unwrap();
    click(&mut app, window, go);
    let state = app.query(query_kind::NODE_STATE, go, [0; 4]).unwrap();
    let mut future = pin!(state.clone());
    let mut cx = TaskContext::from_waker(Waker::noop());
    assert!(future.as_mut().poll(&mut cx).is_pending());
    app.wait(&state).unwrap();
    let again = app.query(query_kind::NODE_STATE, go, [0; 4]).unwrap();
    app.wait(&again).unwrap();
    assert!(matches!(future.as_mut().poll(&mut cx), Poll::Ready(e) if e.a == query_status::OK));
    // the click arrived while waiting and is delivered now, without waiting for more
    assert!(app.model().0.is_empty());
    app.step(-1).unwrap();
    assert_eq!(app.model().0, [go]);
}

struct Fallible {
    broken: bool,
    labels: usize,
}

impl Application for Fallible {
    type Msg = ();

    fn update(&mut self, (): ()) {}

    fn view(&self) -> Vec<Element<()>> {
        let mut w = window("Fallible").key("window");
        if self.broken {
            // `width` is a length: an f32 is the wrong type
            w = w.set(prop::WIDTH, PropValue::F32(1.0));
        }
        vec![w.children((0..self.labels).map(|i| label(&format!("label {i:05}"))))]
    }
}

#[test]
fn a_failed_render_changes_nothing_and_big_events_grow_the_buffer() {
    let _core = CORE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let model = Fallible {
        broken: false,
        labels: 0,
    };
    let mut app = App::new("dev.strata.tests.ui", "UI test", true, model).unwrap();
    let window = app.find(&Key::from("window")).unwrap();
    app.model_mut().broken = true;
    assert!(matches!(app.render(), Err(strata_ui::Error::WrongType(_))));
    app.model_mut().broken = false;
    app.render().unwrap();
    // still the same window; no second one was created
    assert_eq!(app.find(&Key::from("window")), Some(window));
    // a semantics snapshot larger than the first event buffer of 1 MiB
    app.model_mut().labels = 20_000;
    app.render().unwrap();
    // the labels and the window title
    assert_eq!(names(&mut app, window).len(), 20_001);
    app.quit();
    // quit before run: run returns at once
    app.run().unwrap();
}
