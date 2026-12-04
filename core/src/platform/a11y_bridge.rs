//! The semantics tree through AccessKit (spec 18.4): UI Automation, `NSAccessibility` and AT-SPI
//! through `accesskit_winit`. The core's tree arrives as [`SemTree`]; actions go back as
//! [`A11yRequest`]s through a queue the platform pump empties.

use std::sync::{Arc, Mutex, PoisonError};

use accesskit::{
    Action, ActionData, ActionHandler, ActionRequest, ActivationHandler, DeactivationHandler,
    Invalid, Live, Node, NodeId, Rect, Role, Toggled, TreeId, TreeInfo, TreeUpdate,
};

use super::{A11yRequest, Waker};
use crate::a11y::SemTree;
use crate::schema::EnumInfo;
use crate::schema::enums::{checked, expanded, live_region, state_mask};

/// The AccessKit adapter of a window.
pub(super) struct Adapter(pub(super) accesskit_winit::Adapter);

impl std::fmt::Debug for Adapter {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Adapter")
    }
}

impl Adapter {
    /// An adapter for a window that is not shown yet (AccessKit's requirement).
    pub(super) fn new(
        el: &winit::event_loop::ActiveEventLoop,
        window: &winit::window::Window,
        activation: Activation,
        actions: Actions,
        deactivation: Deactivation,
    ) -> Self {
        Self(accesskit_winit::Adapter::with_direct_handlers(
            el,
            window,
            activation,
            actions,
            deactivation,
        ))
    }
}

/// Actions assistive technology requested, per window, until the next pump.
pub(super) type Requests = Arc<Mutex<Vec<(u32, u32, A11yRequest)>>>;

/// The latest full tree of a window, for assistive technology that starts later.
pub(super) type Latest = Arc<Mutex<Option<TreeUpdate>>>;

pub(super) struct Activation(pub(super) Latest);

impl ActivationHandler for Activation {
    fn request_initial_tree(&mut self) -> Option<TreeUpdate> {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
}

pub(super) struct Actions {
    pub(super) window: u32,
    pub(super) queue: Requests,
    pub(super) waker: Waker,
}

impl ActionHandler for Actions {
    fn do_action(&mut self, request: ActionRequest) {
        let Some(req) = translate(&request) else {
            return;
        };
        let Ok(node) = u32::try_from(request.target_node.0) else {
            return;
        };
        self.queue
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push((self.window, node, req));
        (self.waker)();
    }
}

pub(super) struct Deactivation;

impl DeactivationHandler for Deactivation {
    fn deactivate_accessibility(&mut self) {}
}

fn translate(request: &ActionRequest) -> Option<A11yRequest> {
    Some(match request.action {
        Action::Click => A11yRequest::Click,
        Action::Focus => A11yRequest::Focus,
        Action::ScrollIntoView => A11yRequest::ScrollIntoView,
        Action::Increment => A11yRequest::Other("increment", None),
        Action::Decrement => A11yRequest::Other("decrement", None),
        Action::Expand => A11yRequest::Other("expand", None),
        Action::Collapse => A11yRequest::Other("collapse", None),
        Action::ShowContextMenu => A11yRequest::Other("show_context_menu", None),
        Action::SetValue => {
            let value = match &request.data {
                #[expect(clippy::cast_possible_truncation, reason = "values are f32")]
                Some(ActionData::NumericValue(v)) => Some(*v as f32),
                _ => None,
            };
            A11yRequest::Other("set_value", value)
        }
        _ => return None,
    })
}

/// The AccessKit role of an enum `Role` value, by name (spec 18.4: the roles of the same
/// name).
fn role(value: u32) -> Role {
    let name = EnumInfo::by_name("Role")
        .and_then(|e| {
            e.names
                .get(usize::try_from(value.checked_sub(e.start)?).ok()?)
                .copied()
        })
        .unwrap_or("generic");
    match name {
        "group" => Role::Group,
        "region" => Role::Region,
        "button" | "toggle_button" => Role::Button,
        "link" => Role::Link,
        "checkbox" => Role::CheckBox,
        "radio" => Role::RadioButton,
        "radio_group" => Role::RadioGroup,
        "switch" => Role::Switch,
        "slider" => Role::Slider,
        "spin_button" => Role::SpinButton,
        "progress_bar" => Role::ProgressIndicator,
        "meter" => Role::Meter,
        "text_input" => Role::TextInput,
        "search_input" => Role::SearchInput,
        "password_input" => Role::PasswordInput,
        "combo_box" => Role::ComboBox,
        "list_box" => Role::ListBox,
        "option" => Role::ListBoxOption,
        "list" => Role::List,
        "list_item" => Role::ListItem,
        "tree" => Role::Tree,
        "tree_item" => Role::TreeItem,
        "grid" => Role::Grid,
        "table" => Role::Table,
        "row" => Role::Row,
        "cell" => Role::Cell,
        "column_header" => Role::ColumnHeader,
        "row_header" => Role::RowHeader,
        "tab_list" => Role::TabList,
        "tab" => Role::Tab,
        "tab_panel" => Role::TabPanel,
        "menu" => Role::Menu,
        "menu_bar" => Role::MenuBar,
        "menu_item" => Role::MenuItem,
        "menu_item_checkbox" => Role::MenuItemCheckBox,
        "menu_item_radio" => Role::MenuItemRadio,
        "toolbar" => Role::Toolbar,
        "status" => Role::Status,
        "alert" => Role::Alert,
        "log" => Role::Log,
        "timer" => Role::Timer,
        "dialog" => Role::Dialog,
        "alert_dialog" => Role::AlertDialog,
        "tooltip" => Role::Tooltip,
        "heading" => Role::Heading,
        "paragraph" => Role::Paragraph,
        "label" => Role::Label,
        "image" => Role::Image,
        "figure" => Role::Figure,
        "separator" | "splitter" => Role::Splitter,
        "scroll_view" => Role::ScrollView,
        "navigation" => Role::Navigation,
        "main" => Role::Main,
        "banner" => Role::Banner,
        "content_info" => Role::ContentInfo,
        "complementary" => Role::Complementary,
        "search" => Role::Search,
        "form" => Role::Form,
        "title_bar" => Role::TitleBar,
        "window" => Role::Window,
        "document" => Role::Document,
        "application" => Role::Application,
        "canvas" => Role::Canvas,
        _ => Role::GenericContainer,
    }
}

/// A full AccessKit tree of a window; coordinates are physical px.
pub(super) fn update(tree: &SemTree, scale: f64) -> TreeUpdate {
    let action_bit = |name: &str| {
        EnumInfo::by_name("A11yActions")
            .and_then(|e| e.value(name))
            .unwrap_or(0)
    };
    let nodes = tree
        .nodes
        .iter()
        .map(|n| {
            let mut node = Node::new(role(n.role));
            if !n.name.is_empty() {
                node.set_label(n.name.clone());
            }
            if !n.description.is_empty() {
                node.set_description(n.description.clone());
            }
            if !n.value.is_empty() {
                node.set_value(n.value.clone());
            }
            let b = n.bounds;
            node.set_bounds(Rect {
                x0: f64::from(b.x) * scale,
                y0: f64::from(b.y) * scale,
                x1: f64::from(b.x + b.width) * scale,
                y1: f64::from(b.y + b.height) * scale,
            });
            if n.states & state_mask::DISABLED != 0 {
                node.set_disabled();
            }
            if n.states & state_mask::READ_ONLY != 0 {
                node.set_read_only();
            }
            if n.states & state_mask::SELECTED != 0 {
                node.set_selected(true);
            }
            if n.states & state_mask::INVALID != 0 {
                node.set_invalid(Invalid::True);
            }
            match n.checked {
                checked::TRUE => node.set_toggled(Toggled::True),
                checked::MIXED => node.set_toggled(Toggled::Mixed),
                _ => {}
            }
            match n.expanded {
                expanded::EXPANDED => node.set_expanded(true),
                expanded::COLLAPSED => node.set_expanded(false),
                _ => {}
            }
            let [now, min, max] = n.range.map(f64::from);
            if now.is_finite() {
                node.set_numeric_value(now);
            }
            if min.is_finite() {
                node.set_min_numeric_value(min);
            }
            if max.is_finite() {
                node.set_max_numeric_value(max);
            }
            if n.level > 0 {
                node.set_level(usize::try_from(n.level).unwrap_or(usize::MAX));
            }
            match n.live {
                live_region::POLITE => node.set_live(Live::Polite),
                live_region::ASSERTIVE => node.set_live(Live::Assertive),
                _ => {}
            }
            for (name, action) in [
                ("click", Action::Click),
                ("focus", Action::Focus),
                ("scroll_into_view", Action::ScrollIntoView),
                ("increment", Action::Increment),
                ("decrement", Action::Decrement),
                ("expand", Action::Expand),
                ("collapse", Action::Collapse),
                ("show_context_menu", Action::ShowContextMenu),
                ("set_value", Action::SetValue),
            ] {
                if n.actions & action_bit(name) != 0 {
                    node.add_action(action);
                }
            }
            node.set_children(
                n.children
                    .iter()
                    .map(|c| NodeId(u64::from(*c)))
                    .collect::<Vec<_>>(),
            );
            (NodeId(u64::from(n.id)), node)
        })
        .collect();
    TreeUpdate {
        nodes,
        tree: Some(TreeInfo::new(NodeId(u64::from(tree.root)))),
        tree_id: TreeId::ROOT,
        focus: NodeId(u64::from(tree.focus.unwrap_or(tree.root))),
    }
}
