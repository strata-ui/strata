//! A column of Strata Standard widgets (spec 21.4) with a style and theme mode picker.
//!
//! Run with `cargo run -p strata-ui --example widgets`.

use strata_ui::widgets::{
    badge, button, card, checkbox, collapsible, divider, progress_bar, radio, radio_group, slider,
    switch, tab, tabs, text_field,
};
use strata_ui::{App, Application, Element, Error, Style, ThemeMode, column, ids, label, row};

#[derive(Clone, Debug)]
enum Msg {
    Name(String),
    Subscribe(bool),
    Volume(f32),
    Style(String),
    Dark(bool),
    Reset,
}

struct Showcase {
    name: String,
    subscribe: bool,
    volume: f32,
    style: Style,
    dark: bool,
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
            Msg::Dark(on) => self.dark = on,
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
            .child(switch("Dark mode", self.dark).on_toggle(Msg::Dark))
            .child(divider())
            .child(form)
            .child(collapsible("About", false).child(label("Built with strata-ui.")))
            .child(
                tabs("one")
                    .child(tab("One", "one"))
                    .child(tab("Two", "two"))
                    .slot("panel", label("Tab content")),
            );
        vec![strata_ui::window("Widgets").child(content)]
    }

    fn style(&self) -> Option<Style> {
        Some(self.style)
    }

    fn theme_mode(&self) -> Option<ThemeMode> {
        Some(if self.dark {
            ThemeMode::Dark
        } else {
            ThemeMode::Light
        })
    }
}

fn main() -> Result<(), Error> {
    let model = Showcase {
        name: String::new(),
        subscribe: false,
        volume: 0.5,
        style: Style::StrataStandard,
        dark: false,
    };
    App::new("dev.strata.examples.widgets", "Widgets", false, model)?.run()
}
