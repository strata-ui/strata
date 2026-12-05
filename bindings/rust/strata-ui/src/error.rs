//! What can go wrong in layer 2.

use std::fmt;

use strata_binding::{ReadError, WrongType};

use crate::widget::ParamKind;

/// What went wrong.
#[derive(Debug)]
pub enum Error {
    /// A core function failed (spec 24.1).
    Core(strata::Error),
    /// The core wrote an event buffer layer 1 cannot read.
    Read(ReadError),
    /// A property got a value of another type.
    WrongType(WrongType),
    /// [`App::wait`](crate::App::wait) saw no answer within its frame budget, or a template
    /// was not registered in time.
    NoAnswer,
    /// The node ID range is used up (spec 05.2).
    IdsExhausted,
    /// A view uses a widget that is neither a standard widget nor added with
    /// [`App::add_template`](crate::App::add_template).
    UnknownWidget(String),
    /// The core could not compile a template (`RESOURCE_FAILED`, spec 21.1).
    Template {
        /// The widget.
        widget: String,
        /// The core's message, with line and column.
        message: String,
    },
    /// A widget has no parameter of this name.
    UnknownParam {
        /// The widget.
        widget: String,
        /// The parameter as the view named it.
        param: String,
    },
    /// A parameter got a value of another type.
    ParamType {
        /// The widget.
        widget: String,
        /// The parameter.
        param: String,
        /// Its type.
        expected: ParamKind,
        /// The type of the value the view gave.
        got: &'static str,
    },
    /// A widget has no slot of this name; `widget` is empty for an element that is no
    /// widget.
    UnknownSlot {
        /// The widget.
        widget: String,
        /// The slot as the view named it.
        slot: String,
    },
    /// A child for a widget that declares no slot (spec 21.1), e.g. a `Checkbox`.
    NoSlots(String),
    /// Parameters or parameter handlers on an element that is no widget.
    NotAWidget,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Core(e) => write!(f, "core error {e:?}"),
            Self::Read(e) => write!(f, "unreadable event buffer: {}", e.0),
            Self::WrongType(e) => write!(f, "wrong value type: {e:?}"),
            Self::NoAnswer => f.write_str("no answer to the query"),
            Self::IdsExhausted => f.write_str("the node ID range is used up"),
            Self::UnknownWidget(w) => write!(f, "unknown widget `{w}`"),
            Self::Template { widget, message } => {
                write!(f, "template `{widget}` failed: {message}")
            }
            Self::UnknownParam { widget, param } => {
                write!(f, "widget `{widget}` has no parameter `{param}`")
            }
            Self::ParamType {
                widget,
                param,
                expected,
                got,
            } => write!(
                f,
                "parameter `{param}` of widget `{widget}` takes {expected}, not {got}"
            ),
            Self::UnknownSlot { widget, slot } if widget.is_empty() => {
                write!(f, "slot `{slot}` on an element that is no widget")
            }
            Self::UnknownSlot { widget, slot } => {
                write!(f, "widget `{widget}` has no slot `{slot}`")
            }
            Self::NoSlots(w) => write!(f, "widget `{w}` has no slot for children"),
            Self::NotAWidget => f.write_str("parameters on an element that is no widget"),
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

#[cfg(test)]
mod tests {
    use super::Error;
    use crate::widget::ParamKind;

    #[test]
    fn widget_errors_name_the_widget_and_the_parameter() {
        let e = Error::ParamType {
            widget: "Checkbox".into(),
            param: "checked".into(),
            expected: ParamKind::Bool,
            got: "string",
        };
        assert_eq!(
            e.to_string(),
            "parameter `checked` of widget `Checkbox` takes bool, not string"
        );
        let e = Error::UnknownSlot {
            widget: "Card".into(),
            slot: "footer".into(),
        };
        assert_eq!(e.to_string(), "widget `Card` has no slot `footer`");
    }
}
