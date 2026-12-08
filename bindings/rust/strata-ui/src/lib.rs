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
//! ```no_run
//! use strata_ui::{App, Application, Element, button, column, label, window};
//!
//! struct Counter(u32);
//!
//! impl Application for Counter {
//!     type Msg = ();
//!     fn update(&mut self, (): ()) {
//!         self.0 += 1;
//!     }
//!     fn view(&self) -> Vec<Element<()>> {
//!         vec![window("Counter").child(
//!             column()
//!                 .child(label(&self.0.to_string()))
//!                 .child(button("+1", ())),
//!         )]
//!     }
//! }
//!
//! let mut app = App::new("dev.example.counter", "Counter", false, Counter(0))?;
//! app.run()?;
//! # Ok::<(), strata_ui::Error>(())
//! ```

mod app;
mod element;
mod signal;

pub use app::{App, Application, Error, Query};
pub use element::{Element, Key, PropValue, button, column, label, row, text_field, window};
pub use signal::Signal;
pub use strata_binding::{Event, ids};
