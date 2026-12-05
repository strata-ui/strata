//! Layer 2 of the Rust binding (spec 23.4, 23.6 `strata-ui`).
//!
//! An app is a model with messages: [`Application::view`] describes the windows as a tree of
//! [`Element`]s, event handlers turn events into messages, [`Application::update`] changes the
//! model. [`App`] diffs every new description against what the core shows and submits the
//! difference as **one** batch per frame; stable keys keep nodes (and with them focus, scroll
//! positions and animations). The core never calls into the app (rule N1): `App` reads the
//! events of a frame and runs the handlers afterwards.
//!
//! Components are functions returning elements; [`Element::map`] lifts a component's
//! messages into its parent's, so components compose without shared state.
//!
//! Widgets are the templates of the style (spec 21): [`Element::widget`] instantiates one by
//! name, [`Element::param`] sets its parameters (typed through what the core reports),
//! [`Element::slot`] fills its slots, and [`Element::on_activate`], [`Element::on_toggle`],
//! [`Element::on_value`] and [`Element::on_param`] turn its events into messages. The
//! Strata Standard templates are compiled into the crate, so an app is one binary; the
//! constructors of [`widgets`] cover the standard widgets of spec 21.4. [`App::set_style`]
//! and [`App::set_theme_mode`] (or [`Application::style`] and
//! [`Application::theme_mode`]) switch the official styles and the theme mode.
//!
//! Text that follows the style and mode is [`text`] (and [`heading`], [`caption`]), a template
//! of `strata-ui` on the style's type scale and text colors; a [`label`] is a plain `text`
//! node with the schema's defaults. Windows show the style's canvas. A model hears the system
//! settings (light or dark, contrast, locale) through [`Application::on_system_settings`].
//!
//! ```no_run
//! use strata_ui::{App, Application, Element, button, checkbox, column, label, window};
//!
//! #[derive(Clone)]
//! enum Msg {
//!     Plus,
//!     Loud(bool),
//! }
//!
//! struct Counter {
//!     count: u32,
//!     loud: bool,
//! }
//!
//! impl Application for Counter {
//!     type Msg = Msg;
//!     fn update(&mut self, msg: Msg) {
//!         match msg {
//!             Msg::Plus => self.count += 1,
//!             Msg::Loud(on) => self.loud = on,
//!         }
//!     }
//!     fn view(&self) -> Vec<Element<Msg>> {
//!         let text = if self.loud {
//!             format!("{}!", self.count)
//!         } else {
//!             self.count.to_string()
//!         };
//!         vec![window("Counter").child(
//!             column()
//!                 .child(label(&text))
//!                 .child(button("+1", Msg::Plus).param("variant", "primary"))
//!                 .child(checkbox("Loud", self.loud).on_toggle(Msg::Loud)),
//!         )]
//!     }
//! }
//!
//! let mut app = App::new(
//!     "dev.example.counter",
//!     "Counter",
//!     false,
//!     Counter { count: 0, loud: false },
//! )?;
//! app.run()?;
//! # Ok::<(), strata_ui::Error>(())
//! ```

mod app;
mod diff;
mod element;
mod error;
mod settings;
mod signal;
mod style;
mod value;
mod widget;
pub mod widgets;

pub use app::{App, Application, Query};
pub use element::{Element, Key, column, input, label, row, window};
pub use error::Error;
pub use settings::SystemSettings;
pub use signal::Signal;
pub use strata_binding::{Event, ids};
pub use style::{Style, ThemeMode};
pub use value::{FromParam, PropValue};
pub use widget::{ParamInfo, ParamKind, WidgetInfo, standard_widgets};
pub use widgets::{
    avatar, badge, button, caption, card, checkbox, collapsible, dialog, divider, heading,
    icon_button, image, link, navigation_list, number_field, popover, progress_bar, radio,
    radio_group, search_field, slider, spinner, splitter, status_bar, switch, tab, tabs, tag, text,
    text_area, text_field, toast, toggle_button, toolbar, tooltip, virtual_list,
};
