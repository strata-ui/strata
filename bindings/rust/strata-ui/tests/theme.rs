//! Themed text, the window canvas, choice groups from the first frame and the system settings
//! against the headless core (spec 21.3, 22, 23.4).
#![expect(
    clippy::unwrap_used,
    reason = "tests fail loudly on an unexpected error"
)]

use std::sync::Mutex;

use strata_ui::ids::{event_type, prop, query_kind, severity};
use strata_ui::widgets::{caption, heading, radio, radio_group, tab, tabs, text};
use strata_ui::{
    App, Application, Element, Key, Style, SystemSettings, ThemeMode, column, label, window,
};

/// One context per process (spec 02.2): the tests take turns.
static CORE: Mutex<()> = Mutex::new(());

/// `StateMask` bits (spec 07.2).
const SELECTED: u32 = 1 << 5;
const CHECKED: u32 = 1 << 6;

fn lock() -> std::sync::MutexGuard<'static, ()> {
    CORE.lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn settle<A: Application>(app: &mut App<A>) {
    for _ in 0..20 {
        app.step(0).unwrap();
    }
}

/// Asserts that the core rejected no command and failed no resource since the last check.
fn no_errors<A: Application>(app: &mut App<A>) {
    app.step(0).unwrap();
    let errors: Vec<String> = app
        .take_diagnostics()
        .into_iter()
        .filter(|e| e.ty == event_type::RESOURCE_FAILED || u32::from(e.sub) == severity::ERROR)
        .map(|e| String::from_utf8_lossy(e.data.as_deref().unwrap_or_default()).into_owned())
        .collect();
    assert!(errors.is_empty(), "{errors:?}");
}

/// The border box of the node under `key`: left, top, width, height.
fn rect<A: Application>(app: &mut App<A>, key: &str) -> [f32; 4] {
    let node = app.find(&Key::from(key)).unwrap();
    let query = app.query(query_kind::NODE_RECT, node, [0; 4]).unwrap();
    app.wait(&query).unwrap().v_f32()
}

/// The pixels of `window` inside `area` once the frames settled, as RGB.
fn pixels_in<A: Application>(app: &mut App<A>, area: [f32; 4]) -> Vec<[u8; 3]> {
    settle(app);
    let window = app.find(&Key::from("window")).unwrap();
    let frame = app.context().window_frame(window).unwrap();
    let rgba = frame.rgba();
    let width = usize::from(frame.width);
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "clamped to the window first"
    )]
    let [left, top, w, h] = area.map(|v| v.clamp(0.0, 1000.0).round() as usize);
    let mut out = Vec::new();
    for y in top..top + h {
        for x in left..left + w {
            let at = (y * width + x) * 4;
            out.push([rgba[at], rgba[at + 1], rgba[at + 2]]);
        }
    }
    out
}

/// The lightest channel value of `pixels`.
fn lightest(pixels: &[[u8; 3]]) -> u8 {
    pixels.iter().flatten().copied().max().unwrap_or(0)
}

/// The darkest channel value of `pixels`.
fn darkest(pixels: &[[u8; 3]]) -> u8 {
    pixels.iter().flatten().copied().min().unwrap_or(255)
}

struct Page {
    red: bool,
}

impl Application for Page {
    type Msg = ();

    fn update(&mut self, (): ()) {}

    fn view(&self) -> Vec<Element<()>> {
        let body = if self.red {
            text("Body").color(prop::COLOR, [1.0, 0.0, 0.0, 1.0])
        } else {
            text("Body")
        };
        vec![
            window("Page")
                .key("window")
                .px(prop::WIDTH, 240.0)
                .px(prop::HEIGHT, 200.0)
                .child(
                    column()
                        .child(heading(1, "Display").key("h1"))
                        .child(heading(2, "Title").key("h2"))
                        .child(heading(3, "Heading").key("h3"))
                        .child(body.key("body"))
                        .child(caption("Caption").key("caption"))
                        .child(label("Plain").key("plain")),
                ),
        ]
    }
}

#[test]
fn themed_text_follows_the_type_scale_the_style_and_the_mode() {
    let _core = lock();
    let mut app = App::new("dev.strata.tests.theme", "Theme", true, Page { red: false }).unwrap();
    app.set_theme_mode(ThemeMode::Light).unwrap();
    settle(&mut app);
    no_errors(&mut app);
    // the line heights of spec 22.5: display 40, title 28, heading 24, body 20, caption 16
    let heights: Vec<f32> = ["h1", "h2", "h3", "body", "caption"]
        .iter()
        .map(|k| rect(&mut app, k)[3])
        .collect();
    assert_eq!(heights, [40.0, 28.0, 24.0, 20.0, 16.0]);
    let body = rect(&mut app, "body");
    let plain = rect(&mut app, "plain");
    // light: dark ink on the light canvas #F7F7F8
    let corner = [230.0, 190.0, 4.0, 4.0];
    assert_eq!(pixels_in(&mut app, corner)[0], [247, 247, 248]);
    assert!(darkest(&pixels_in(&mut app, body)) < 80);
    // dark: the canvas #111113 and light ink; the plain label keeps the schema's black
    app.set_theme_mode(ThemeMode::Dark).unwrap();
    assert_eq!(pixels_in(&mut app, corner)[0], [17, 17, 19]);
    assert!(lightest(&pixels_in(&mut app, body)) > 200);
    assert!(lightest(&pixels_in(&mut app, plain)) < 40);
    // another style changes the canvas, and the text follows it
    let standard = pixels_in(&mut app, [0.0, 0.0, 240.0, 200.0]);
    app.set_style(Style::Material3).unwrap();
    assert_ne!(pixels_in(&mut app, [0.0, 0.0, 240.0, 200.0]), standard);
    let body = rect(&mut app, "body");
    assert!(lightest(&pixels_in(&mut app, body)) > 200);
    no_errors(&mut app);
    // a color the app sets on the instance wins over the style's
    app.model_mut().red = true;
    app.render().unwrap();
    let body = rect(&mut app, "body");
    let red = pixels_in(&mut app, body);
    assert!(red.iter().any(|p| p[0] > 200 && p[1] < 60 && p[2] < 60));
    no_errors(&mut app);
}

#[test]
fn headings_have_the_heading_role() {
    let _core = lock();
    let mut app = App::new("dev.strata.tests.theme", "Theme", true, Page { red: false }).unwrap();
    for (key, name, level) in [
        ("h1", "Display", 1),
        ("h2", "Title", 2),
        ("h3", "Heading", 3),
    ] {
        let node = app.find(&Key::from(key)).unwrap();
        let query = app.query(17, node, [0; 4]).unwrap();
        let tree = String::from_utf8(app.wait(&query).unwrap().data.unwrap()).unwrap();
        assert!(
            tree.contains(&format!(r#""role":"heading","name":"{name}""#)),
            "{tree}"
        );
        assert!(tree.contains(&format!(r#""level":{level},"#)), "{tree}");
    }
    let node = app.find(&Key::from("body")).unwrap();
    let query = app.query(17, node, [0; 4]).unwrap();
    let tree = String::from_utf8(app.wait(&query).unwrap().data.unwrap()).unwrap();
    assert!(tree.contains(r#""role":"label","name":"Body""#), "{tree}");
}

struct Choices;

impl Application for Choices {
    type Msg = ();

    fn update(&mut self, (): ()) {}

    fn view(&self) -> Vec<Element<()>> {
        vec![
            window("Choices")
                .key("window")
                .px(prop::WIDTH, 300.0)
                .px(prop::HEIGHT, 200.0)
                .child(
                    radio_group("m")
                        .child(radio("Small", "s").key("small"))
                        .child(radio("Medium", "m").key("medium")),
                )
                .child(
                    tabs("b")
                        .child(tab("A", "a").key("a"))
                        .child(tab("B", "b").key("b")),
                ),
        ]
    }
}

fn state<A: Application>(app: &mut App<A>, key: &str) -> u32 {
    let node = app.find(&Key::from(key)).unwrap();
    let query = app.query(query_kind::NODE_STATE, node, [0; 4]).unwrap();
    app.wait(&query).unwrap().v[0]
}

#[test]
fn choice_groups_show_their_initial_value_at_once() {
    let _core = lock();
    let mut app = App::new("dev.strata.tests.theme", "Theme", true, Choices).unwrap();
    // one frame: a query is answered when its batch is applied, before stage 3 of that frame
    app.step(0).unwrap();
    assert_eq!(state(&mut app, "medium") & CHECKED, CHECKED);
    assert_eq!(state(&mut app, "small") & CHECKED, 0);
    assert_eq!(state(&mut app, "b") & SELECTED, SELECTED);
    assert_eq!(state(&mut app, "a") & SELECTED, 0);
    no_errors(&mut app);
}

#[derive(Default)]
struct Follower {
    heard: Vec<(bool, String)>,
}

impl Application for Follower {
    type Msg = (bool, String);

    fn update(&mut self, msg: (bool, String)) {
        self.heard.push(msg);
    }

    fn view(&self) -> Vec<Element<(bool, String)>> {
        vec![window("Follower").key("window").child(label("x"))]
    }

    fn on_system_settings(&self, settings: &SystemSettings) -> Option<(bool, String)> {
        Some((settings.dark, settings.locale.clone()))
    }
}

#[test]
fn system_settings_reach_the_model() {
    let _core = lock();
    let mut app = App::new("dev.strata.tests.theme", "Theme", true, Follower::default()).unwrap();
    settle(&mut app);
    // the headless core reports light and en-US once after startup (spec 08)
    assert_eq!(app.model().heard, [(false, "en-US".to_owned())]);
    let settings = app.system_settings().unwrap();
    assert!(!settings.more_contrast());
    assert_eq!(settings.ui_font_family, "Inter");
    assert!((settings.ui_font_size - 14.0).abs() < f32::EPSILON);
}

/// A `SYSTEM_SETTINGS` the caller passes to `dispatch` itself carries its settings: dark,
/// locale `de-DE` behind the 100-byte structure.
#[test]
fn a_dispatched_system_settings_event_carries_its_settings() {
    let _core = lock();
    let mut app = App::new("dev.strata.tests.theme", "Theme", true, Follower::default()).unwrap();
    settle(&mut app);
    let mut data = vec![0u8; 100];
    data[0..4].copy_from_slice(&1u32.to_le_bytes());
    data[68..72].copy_from_slice(&100u32.to_le_bytes());
    data[72..76].copy_from_slice(&5u32.to_le_bytes());
    data.extend(b"de-DE");
    let event = strata_ui::Event {
        ty: event_type::SYSTEM_SETTINGS,
        sub: 0,
        node: 0xFFFF_FFFF,
        a: 0,
        b: 0,
        v: [0; 4],
        data: Some(data),
    };
    app.dispatch(vec![event.clone(), event]).unwrap();
    assert_eq!(
        app.model().heard,
        [
            (false, "en-US".to_owned()),
            (true, "de-DE".to_owned()),
            (true, "de-DE".to_owned())
        ]
    );
    assert!(app.system_settings().unwrap().dark);
}
