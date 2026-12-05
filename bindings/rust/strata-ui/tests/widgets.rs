//! Template widgets, styles and theme modes against the headless core (spec 21, 22, 23.4).
#![expect(
    clippy::unwrap_used,
    reason = "tests fail loudly on an unexpected error"
)]

use std::sync::Mutex;

use strata_binding::Batch;
use strata_ui::ids::{host_pointer_kind, mouse_button, prop, query_kind, query_status};
use strata_ui::widgets::{
    avatar, badge, button, card, checkbox, collapsible, dialog, divider, link, navigation_list,
    number_field, popover, progress_bar, radio, radio_group, search_field, slider, spinner,
    splitter, status_bar, switch, tab, tabs, tag, text_area, text_field, toast, toggle_button,
    toolbar, tooltip, virtual_list,
};
use strata_ui::{
    App, Application, Element, Error, Key, ParamKind, Style, ThemeMode, column, label,
    standard_widgets, window,
};

/// One context per process (spec 02.2): the tests take turns.
static CORE: Mutex<()> = Mutex::new(());

const QUERY_A11Y_SNAPSHOT: u32 = 17;
/// Spec 04.5: named keys.
const KEY_SPACE: u32 = 0x0011_000A;
const KEY_ARROW_RIGHT: u32 = 0x0011_000D;
const PRESSED: u32 = 1 << 31;

fn lock() -> std::sync::MutexGuard<'static, ()> {
    CORE.lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn settle<A: Application>(app: &mut App<A>) {
    for _ in 0..20 {
        app.step(0).unwrap();
    }
}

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
    settle(app);
}

/// Focuses `node` and presses `key` in `window`.
fn press<A: Application>(app: &mut App<A>, window: u32, node: u32, key: u32) {
    let mut batch = Batch::new(0, 0);
    batch.focus(node, 1);
    batch.host_key(window, key, PRESSED, [0; 4]);
    batch.host_key(window, key, 0, [0; 4]);
    app.context().submit(&batch.finish()).unwrap();
    settle(app);
}

fn snapshot<A: Application>(app: &mut App<A>, node: u32) -> String {
    let query = app.query(QUERY_A11Y_SNAPSHOT, node, [0; 4]).unwrap();
    let answer = app.wait(&query).unwrap();
    assert_eq!(answer.a, query_status::OK);
    String::from_utf8(answer.data.unwrap()).unwrap()
}

#[derive(Clone, Debug, PartialEq)]
enum Msg {
    Save,
    Backup(bool),
    Volume(f32),
    Name(String),
    Size(String),
    Notify(bool),
}

struct Gallery {
    label: &'static str,
    /// The widget under key `swap`.
    swap: &'static str,
    log: Vec<Msg>,
}

impl Application for Gallery {
    type Msg = Msg;

    fn update(&mut self, msg: Msg) {
        self.log.push(msg);
    }

    fn view(&self) -> Vec<Element<Msg>> {
        let all: Vec<Element<Msg>> = vec![
            button(self.label, Msg::Save).key("save"),
            toggle_button("Bold", false),
            checkbox("Backup", false)
                .key("backup")
                .on_toggle(Msg::Backup),
            radio_group("m")
                .key("size")
                .on_value(Msg::Size)
                .child(radio("Small", "s"))
                .child(radio("Medium", "m").key("medium"))
                .child(radio("Large", "l").key("large")),
            switch("Notify", false).key("notify").on_toggle(Msg::Notify),
            slider(0.5, 0.0, 1.0)
                .key("volume")
                .param("step", 0.1)
                .on_value(Msg::Volume),
            progress_bar(0.3),
            spinner(),
            text_field("Name", "").key("name").on_value(Msg::Name),
            text_area("Notes", ""),
            search_field(""),
            number_field(3.0).param("max", 10),
            badge("New"),
            tag("rust"),
            card("Card")
                .child(label("content"))
                .slot("actions", button("OK", Msg::Save)),
            divider(),
            link("Docs", "https://example.org", Msg::Save),
            collapsible("More", true).child(label("inside")),
            tabs("a")
                .child(tab("A", "a"))
                .child(tab("B", "b"))
                .slot("panel", label("panel")),
            tooltip("Hint", label("hover me")),
            popover(false).child(label("pop")),
            dialog("Dialog", false).child(label("body")),
            toast("Saved", false),
            avatar("SL"),
            toolbar().child(button("Cut", Msg::Save)),
            status_bar()
                .child(label("left"))
                .slot("trailing", label("right")),
            navigation_list("x").child(tab("X", "x")),
            splitter(0.5, label("first"), label("second")),
            virtual_list(0),
            Element::widget(self.swap)
                .key("swap")
                .param("label", "swap"),
        ];
        vec![
            window("Widgets")
                .key("window")
                .px(prop::WIDTH, 900.0)
                .px(prop::HEIGHT, 2400.0)
                .child(column().children(all)),
        ]
    }
}

fn gallery() -> App<Gallery> {
    let model = Gallery {
        label: "Save",
        swap: "Button",
        log: Vec::new(),
    };
    App::new("dev.strata.tests.widgets", "Widgets", true, model).unwrap()
}

#[test]
fn every_standard_widget_registers_and_the_constructors_mount() {
    let _core = lock();
    let mut app = gallery();
    settle(&mut app);
    for name in standard_widgets().filter(|n| *n != "Accordion" && *n != "Sidebar") {
        // a widget no constructor above used registers on its first use
        if app.widget_info(name).is_none() {
            assert!(
                ["IconButton", "Image"].contains(&name),
                "{name} not registered"
            );
        }
    }
    let info = app.widget_info("Checkbox").unwrap();
    assert_eq!(
        info.param("checked").map(|p| (p.id, p.kind)),
        Some((0x8140, ParamKind::Bool))
    );
    assert_eq!(
        app.widget_info("Card").unwrap().slots,
        ["content", "actions"]
    );
    let window = app.find(&Key::from("window")).unwrap();
    let tree = snapshot(&mut app, window);
    for name in ["Save", "Backup", "Notify", "Docs", "Medium"] {
        assert!(tree.contains(name), "{name} missing in {tree}");
    }
    for role in ["\"checkbox\"", "\"switch\"", "\"slider\"", "\"radio\""] {
        assert!(tree.contains(role), "role {role} missing");
    }
}

#[test]
fn parameters_change_in_place_and_another_widget_is_a_new_instance() {
    let _core = lock();
    let mut app = gallery();
    let save = app.find(&Key::from("save")).unwrap();
    let swap = app.find(&Key::from("swap")).unwrap();
    app.model_mut().label = "Store";
    app.render().unwrap();
    assert_eq!(app.find(&Key::from("save")), Some(save));
    let window = app.find(&Key::from("window")).unwrap();
    assert!(snapshot(&mut app, window).contains("Store"));
    app.model_mut().swap = "Link";
    app.render().unwrap();
    let link = app.find(&Key::from("swap")).unwrap();
    assert_ne!(link, swap);
    let state = app.query(query_kind::NODE_STATE, swap, [0; 4]).unwrap();
    assert_ne!(app.wait(&state).unwrap().a, query_status::OK);
}

#[test]
fn pointer_and_keys_send_activate_and_value_changed() {
    let _core = lock();
    let mut app = gallery();
    settle(&mut app);
    let window = app.find(&Key::from("window")).unwrap();
    let save = app.find(&Key::from("save")).unwrap();
    click(&mut app, window, save);
    let backup = app.find(&Key::from("backup")).unwrap();
    click(&mut app, window, backup);
    let large = app.find(&Key::from("large")).unwrap();
    click(&mut app, window, large);
    let notify = app.find(&Key::from("notify")).unwrap();
    press(&mut app, window, notify, KEY_SPACE);
    let volume = app.find(&Key::from("volume")).unwrap();
    press(&mut app, window, volume, KEY_ARROW_RIGHT);
    let log = &app.model().log;
    assert!(log.contains(&Msg::Save), "{log:?}");
    assert!(log.contains(&Msg::Backup(true)), "{log:?}");
    assert!(log.contains(&Msg::Size("l".into())), "{log:?}");
    assert!(log.contains(&Msg::Notify(true)), "{log:?}");
    assert!(
        log.iter()
            .any(|m| matches!(m, Msg::Volume(v) if (*v - 0.6).abs() < 1e-4)),
        "{log:?}"
    );
    // the core keeps the toggled value; the app need not write it back (spec 21.2)
    assert!(snapshot(&mut app, backup).contains("\"checked\":\"true\""));
}

#[test]
fn typing_into_a_text_field_reports_the_text() {
    let _core = lock();
    let mut app = gallery();
    settle(&mut app);
    let window = app.find(&Key::from("window")).unwrap();
    let name = app.find(&Key::from("name")).unwrap();
    click(&mut app, window, name);
    let mut batch = Batch::new(0, 0);
    let [offset, len] = batch.data(b"Ada");
    batch.host_text(window, [offset, len, 0, 0]);
    app.context().submit(&batch.finish()).unwrap();
    settle(&mut app);
    assert!(
        app.model().log.contains(&Msg::Name("Ada".into())),
        "{:?}",
        app.model().log
    );
}

struct Broken(u8);

impl Application for Broken {
    type Msg = ();

    fn update(&mut self, (): ()) {}

    fn view(&self) -> Vec<Element<()>> {
        let w = match self.0 {
            1 => checkbox("x", false).param("lable", "y"),
            2 => checkbox("x", false).param("checked", "yes"),
            3 => checkbox("x", false).slot("footer", label("z")),
            4 => Element::widget("Nope"),
            _ => checkbox("x", false),
        };
        vec![window("Broken").key("window").child(w.key("w"))]
    }
}

#[test]
fn wrong_names_and_types_fail_the_render_and_change_nothing() {
    let _core = lock();
    let mut app = App::new("dev.strata.tests.widgets", "Widgets", true, Broken(0)).unwrap();
    let w = app.find(&Key::from("w")).unwrap();
    app.model_mut().0 = 1;
    let e = app.render().unwrap_err();
    assert!(matches!(e, Error::UnknownParam { .. }), "{e}");
    assert_eq!(e.to_string(), "widget `Checkbox` has no parameter `lable`");
    app.model_mut().0 = 2;
    let e = app.render().unwrap_err();
    assert_eq!(
        e.to_string(),
        "parameter `checked` of widget `Checkbox` takes bool, not string"
    );
    app.model_mut().0 = 3;
    assert!(matches!(app.render(), Err(Error::UnknownSlot { .. })));
    app.model_mut().0 = 4;
    assert!(matches!(app.render(), Err(Error::UnknownWidget(n)) if n == "Nope"));
    app.model_mut().0 = 0;
    app.render().unwrap();
    assert_eq!(app.find(&Key::from("w")), Some(w));
}

struct Themed {
    style: Option<Style>,
}

impl Application for Themed {
    type Msg = ();

    fn update(&mut self, (): ()) {}

    fn view(&self) -> Vec<Element<()>> {
        vec![
            window("Themed")
                .key("window")
                .px(prop::WIDTH, 200.0)
                .px(prop::HEIGHT, 120.0)
                .child(button("Primary", ()).param("variant", "primary"))
                .child(checkbox("Check", true)),
        ]
    }

    fn style(&self) -> Option<Style> {
        self.style
    }
}

/// The pixels of `window` once the frames settled.
fn pixels<A: Application>(app: &mut App<A>, window: u32) -> Vec<u8> {
    settle(app);
    app.context().window_frame(window).unwrap().rgba()
}

#[test]
fn styles_and_theme_modes_switch() {
    let _core = lock();
    let mut app = App::new(
        "dev.strata.tests.widgets",
        "Widgets",
        true,
        Themed { style: None },
    )
    .unwrap();
    let window = app.find(&Key::from("window")).unwrap();
    let light = pixels(&mut app, window);
    app.set_theme_mode(ThemeMode::Dark).unwrap();
    assert_eq!(app.theme_mode(), &ThemeMode::Dark);
    let dark = pixels(&mut app, window);
    assert_ne!(light, dark);
    app.set_theme_mode(ThemeMode::HighContrastDark).unwrap();
    let contrast = pixels(&mut app, window);
    assert_ne!(dark, contrast);
    app.set_theme_mode(ThemeMode::Light).unwrap();
    app.set_style(Style::Material3).unwrap();
    assert_eq!(app.style(), Style::Material3);
    let material = pixels(&mut app, window);
    assert_ne!(light, material);
    app.set_style(Style::Fluent2).unwrap();
    app.set_style(Style::Fusion).unwrap();
    app.set_style(Style::System).unwrap();
    // the model's choice wins over the app's
    app.model_mut().style = Some(Style::StrataStandard);
    app.render().unwrap();
    assert_eq!(app.style(), Style::StrataStandard);
    assert_eq!(pixels(&mut app, window), light);
}

struct Order(Vec<&'static str>);

impl Application for Order {
    type Msg = ();

    fn update(&mut self, (): ()) {}

    fn view(&self) -> Vec<Element<()>> {
        let card = card("Order")
            .key("card")
            .children(self.0.iter().map(|v| label(&format!("item {v}")).key(*v)))
            .slot("actions", label("action").key("action"));
        vec![window("Order").key("window").child(card)]
    }
}

#[test]
fn keyed_children_move_within_their_slot() {
    let _core = lock();
    let mut app = App::new(
        "dev.strata.tests.widgets",
        "Widgets",
        true,
        Order(vec!["a", "b", "c"]),
    )
    .unwrap();
    let card = app.find(&Key::from("card")).unwrap();
    let a = app.find(&Key::from("a")).unwrap();
    // `a` moves to the end of slot `content`, not after the actions
    app.model_mut().0 = vec!["b", "c", "a"];
    app.render().unwrap();
    assert_eq!(app.find(&Key::from("a")), Some(a));
    let tree = snapshot(&mut app, card);
    let at = |s: &str| tree.find(&format!("\"name\":\"{s}\"")).unwrap();
    assert!(at("item b") < at("item c"), "{tree}");
    assert!(at("item c") < at("item a"), "{tree}");
    assert!(at("item a") < at("action"), "{tree}");
}
