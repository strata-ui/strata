//! A column of Strata Standard widgets (spec 21.4) with a style and theme mode picker.
//!
//! Run with `cargo run -p strata-ui --example widgets`.

use strata_ui::widgets::{
    badge, button, card, checkbox, collapsible, divider, progress_bar, radio, radio_group, slider,
    tab, tabs, text_field,
};
use strata_ui::{App, Application, Element, Error, Style, ThemeMode, column, ids, label, row};

#[derive(Clone, Debug)]
enum Msg {
    Name(String),
    Subscribe(bool),
    Volume(f32),
    Style(String),
    Mode(String),
    Tab(String),
    Reset,
}

/// The theme modes the picker offers: value, label.
const MODES: [(&str, &str); 3] = [("auto", "Auto"), ("light", "Light"), ("dark", "Dark")];

struct Showcase {
    name: String,
    subscribe: bool,
    volume: f32,
    style: Style,
    /// `auto`, `light` or `dark`.
    mode: String,
    /// The selected tab.
    tab: String,
}

impl Application for Showcase {
    type Msg = Msg;

    fn update(&mut self, msg: Msg) {
        match msg {
            Msg::Name(name) => self.name = name,
            Msg::Subscribe(on) => self.subscribe = on,
            Msg::Volume(v) => self.volume = v,
            Msg::Style(name) => {
                if let Some(style) = Style::ALL.into_iter().find(|s| s.name() == name) {
                    self.style = style;
                }
            }
            Msg::Mode(mode) => self.mode = mode,
            Msg::Tab(tab) => self.tab = tab,
            Msg::Reset => {
                self.name.clear();
                self.volume = 0.5;
            }
        }
    }

    fn view(&self) -> Vec<Element<Msg>> {
        let greeting = if self.name.is_empty() {
            "Hello!".to_owned()
        } else {
            format!("Hello, {}!", self.name)
        };
        let styles = Style::ALL.iter().fold(
            radio_group(self.style.name())
                .param("orientation", "horizontal")
                .on_value(Msg::Style),
            |group, s| group.child(radio(s.name(), s.name())),
        );
        let modes = MODES.iter().fold(
            radio_group(&self.mode)
                .param("orientation", "horizontal")
                .on_value(Msg::Mode),
            |group, (value, name)| group.child(radio(name, value)),
        );
        let panel = if self.tab == "two" {
            label("The second tab.")
        } else {
            label("The first tab.")
        };
        let form = card("Profile")
            .child(text_field("Name", &self.name).on_value(Msg::Name))
            .child(
                checkbox("Subscribe to the newsletter", self.subscribe).on_toggle(Msg::Subscribe),
            )
            .child(slider(self.volume, 0.0, 1.0).on_value(Msg::Volume))
            .child(progress_bar(self.volume))
            .slot(
                "actions",
                button("Reset", Msg::Reset).param("variant", "primary"),
            );
        let content = column()
            .px(ids::prop::PADDING_LEFT, 24.0)
            .px(ids::prop::PADDING_TOP, 24.0)
            .px(ids::prop::GAP_ROW, 12.0)
            .child(row().child(label(&greeting)).child(badge("New")))
            .child(styles)
            .child(modes)
            .child(divider())
            .child(form)
            .child(collapsible("About", false).child(label("Built with strata-ui.")))
            .child(
                tabs(&self.tab)
                    .on_value(Msg::Tab)
                    .child(tab("One", "one"))
                    .child(tab("Two", "two"))
                    .slot("panel", panel),
            );
        vec![strata_ui::window("Widgets").child(content)]
    }

    fn style(&self) -> Option<Style> {
        Some(self.style)
    }

    fn theme_mode(&self) -> Option<ThemeMode> {
        Some(match self.mode.as_str() {
            "light" => ThemeMode::Light,
            "dark" => ThemeMode::Dark,
            _ => ThemeMode::Auto,
        })
    }
}

fn main() -> Result<(), Error> {
    let model = Showcase {
        name: String::new(),
        subscribe: false,
        volume: 0.5,
        style: Style::StrataStandard,
        mode: "auto".to_owned(),
        tab: "one".to_owned(),
    };
    App::new("dev.strata.examples.widgets", "Widgets", false, model)?.run()
}
