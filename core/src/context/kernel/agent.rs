//! The agent endpoint's protocol (spec 18.7): JSON-RPC 2.0 on the semantics tree. The
//! transport is `platform::agent`; this side answers on the UI thread with the kernel's state.
//! Actions produce the same events as assistive technology, with source `agent`.

use std::collections::HashSet;

use serde_json::{Map, Value, json};

use super::Kernel;
use crate::platform::{A11yRequest, KeyReport, PlatformEvent};
use crate::schema::enums::{activate_source, checked, modifiers};
use crate::schema::{EnumInfo, NodeId, prop};

/// Spec 18.7: the protocol version `strata.hello` reports.
const PROTOCOL: u32 = 1;
/// `tree.get` never nests deeper than the semantics tree can (spec 05.7 depth limit).
const MAX_DEPTH: u64 = 256;

// JSON-RPC 2.0 error codes
const PARSE_ERROR: i32 = -32700;
const INVALID_REQUEST: i32 = -32600;
const METHOD_NOT_FOUND: i32 = -32601;
const INVALID_PARAMS: i32 = -32602;
/// An application error: no such node, not allowed, nothing to do.
const REFUSED: i32 = -32000;

/// Questions of `agent_access mixed` open at the same time at most (spec 18.7): each is a
/// native box and a thread, so a client that connects again and again cannot pile them up.
const MAX_QUESTIONS: usize = 2;

/// Bidirectional control characters, which could turn a shown program name around.
fn shown_name(name: &str) -> String {
    name.chars()
        .filter(|c| {
            !c.is_control()
                && !matches!(c, '\u{200E}' | '\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}')
        })
        .collect()
}

/// Per context: which connections listen for `tree.changed`, and the change count they saw.
#[derive(Clone, Debug, Default)]
pub(super) struct AgentState {
    subscribed: HashSet<u64>,
    /// `agent_access mixed`: the questions on screen, by request ID, with their connection
    /// while it is still there.
    asked: Vec<(u32, Option<u64>)>,
    /// The next request ID of a question.
    next_question: u32,
    /// The user's answers since the last look: connection and whether it may stay.
    answers: Vec<(u64, bool)>,
    /// Bumped whenever a window's semantics tree changed.
    pub(super) version: u64,
    notified: u64,
}

/// Facts of the app the kernel does not keep.
#[derive(Clone, Copy, Debug)]
pub(crate) struct AgentInfo<'a> {
    /// The app ID of the configuration.
    pub app_id: &'a str,
    /// The app name of the configuration.
    pub app_name: &'a str,
}

type Answer = Result<Value, (i32, String)>;

fn invalid(what: &str) -> (i32, String) {
    (INVALID_PARAMS, what.to_owned())
}

fn node_param(params: &Value) -> Result<u32, (i32, String)> {
    params
        .get("id")
        .and_then(Value::as_u64)
        .and_then(|id| u32::try_from(id).ok())
        .ok_or_else(|| invalid("`id` (a node ID) is required"))
}

/// The logical key of a key name in a chord (spec 04.5): one character, `F1` to `F24`, or a
/// named key.
fn key_named(name: &str) -> Option<u32> {
    const NAMED: [&str; 36] = [
        "enter",
        "tab",
        "backspace",
        "escape",
        "delete",
        "insert",
        "home",
        "end",
        "pageup",
        "pagedown",
        "space",
        "clear",
        "arrowleft",
        "arrowright",
        "arrowup",
        "arrowdown",
        "capslock",
        "numlock",
        "scrolllock",
        "printscreen",
        "pause",
        "browserback",
        "browserforward",
        "help",
        "contextmenu",
        "shift",
        "control",
        "alt",
        "meta",
        "mediaplaypause",
        "mediastop",
        "mediatracknext",
        "mediatrackprevious",
        "audiovolumeup",
        "audiovolumedown",
        "audiovolumemute",
    ];
    let lower = name.to_ascii_lowercase();
    if let Some(i) = NAMED.iter().position(|n| *n == lower) {
        return u32::try_from(i).ok().map(|i| 0x0011_0000 + i);
    }
    if let Some(n) = lower.strip_prefix('f').and_then(|n| n.parse::<u32>().ok())
        && (1..=24).contains(&n)
    {
        return Some(0x0011_0100 + n - 1);
    }
    let mut chars = name.chars();
    match (chars.next(), chars.next()) {
        (Some(c), None) => Some(u32::from(c.to_lowercase().next().unwrap_or(c))),
        _ => None,
    }
}

/// `primary+shift+s` as modifiers and a logical key.
fn chord(text: &str) -> Option<(u32, u32)> {
    // `ctrl++` is Ctrl and the plus key
    let (rest, key) = match text.strip_suffix("++") {
        Some(rest) => (rest, "+"),
        None => text.rsplit_once('+').unwrap_or(("", text)),
    };
    if key.is_empty() {
        return None;
    }
    let parts: Vec<&str> = if rest.is_empty() {
        Vec::new()
    } else {
        rest.split('+').collect()
    };
    let mut mods = 0;
    for part in parts {
        mods |= match part.to_ascii_lowercase().as_str() {
            "shift" => modifiers::SHIFT,
            "ctrl" | "control" => modifiers::CTRL,
            "alt" => modifiers::ALT,
            "meta" | "cmd" | "super" => modifiers::META,
            // spec 04.5: Ctrl, Command on macOS
            "primary" => {
                modifiers::PRIMARY
                    | if cfg!(target_os = "macos") {
                        modifiers::META
                    } else {
                        modifiers::CTRL
                    }
            }
            _ => return None,
        };
    }
    Some((mods, key_named(key)?))
}

impl Kernel {
    /// `agent_access` of the app node (spec 18.7) as enum `Checked`.
    pub fn agent_access(&self) -> u32 {
        self.nodes
            .slot(NodeId::APP)
            .map_or(checked::FALSE, |s| self.words(s, prop::AGENT_ACCESS)[0])
    }

    /// A connection went away: it no longer listens, and is no longer asked about.
    pub fn agent_closed(&mut self, connection: u64) {
        self.agent.subscribed.remove(&connection);
        // its box stays on screen until answered; the answer then counts for nobody
        for entry in &mut self.agent.asked {
            if entry.1 == Some(connection) {
                entry.1 = None;
            }
        }
    }

    /// The endpoint went away or changed its mode: no connection, subscription or
    /// pending answer of the old one counts for a new one (spec 18.7).
    pub fn agent_reset(&mut self) {
        self.agent.subscribed.clear();
        self.agent.answers.clear();
        for entry in &mut self.agent.asked {
            entry.1 = None;
        }
    }

    /// `agent_access mixed` (spec 18.7): asks the user whether `program` may control the
    /// app, as a native message box owned by the active window. `false` when this platform
    /// cannot ask; the connection is then refused.
    pub fn agent_ask(&mut self, connection: u64, program: Option<&str>, app_name: &str) -> bool {
        if self.info.platform != crate::schema::enums::platform::WINDOWS
            || self.agent.asked.len() >= MAX_QUESTIONS
        {
            return false;
        }
        // the box is marked as the core's, so request IDs do not mix with the app's
        self.agent.next_question = self.agent.next_question.wrapping_add(1);
        let request = self.agent.next_question;
        self.agent.asked.push((request, Some(connection)));
        let program = program.map_or_else(|| "An unknown program".to_owned(), shown_name);
        let spec = crate::platform::services::MessageBoxSpec {
            title: app_name.to_owned(),
            message: format!("{program} wants to control this app."),
            detail: "It can read everything the app shows and operate it until it disconnects."
                .to_owned(),
            buttons: vec!["Allow".to_owned(), "Deny".to_owned()],
            default_button: 1,
            cancel_button: 1,
            core: true,
        };
        // over the app's active window, not the Inspector's
        let owner = self
            .active_window()
            .filter(|w| *w != self.inspector.window)
            .unwrap_or(0);
        self.ops.push(crate::platform::WindowOp::Service(
            crate::platform::services::ServiceOp::MessageBox(
                request,
                owner,
                crate::schema::enums::message_box_kind::QUESTION,
                spec,
            ),
        ));
        true
    }

    /// One of the core's agent questions was answered.
    pub(super) fn agent_answered(&mut self, request: u32, status: u32, button: u32) {
        if let Some(i) = self.agent.asked.iter().position(|(r, _)| *r == request) {
            let (_, connection) = self.agent.asked.remove(i);
            // Allow is the first button; anything else, a failure included, denies
            let allowed = status == crate::schema::enums::query_status::OK && button == 0;
            if let Some(connection) = connection {
                self.agent.answers.push((connection, allowed));
            }
        }
    }

    /// The user's answers since the last call (spec 18.7 `mixed`).
    pub fn take_agent_answers(&mut self) -> Vec<(u64, bool)> {
        std::mem::take(&mut self.agent.answers)
    }

    /// Whether `tree.changed` is due for the listening connections (once per change).
    pub fn agent_changes(&mut self) -> Vec<u64> {
        if self.agent.version == self.agent.notified {
            return Vec::new();
        }
        self.agent.notified = self.agent.version;
        let mut listening: Vec<u64> = self.agent.subscribed.iter().copied().collect();
        listening.sort_unstable();
        listening
    }

    /// Answers one JSON-RPC line of `connection`; `None` for a notification (no `id`).
    pub(crate) fn agent_request(
        &mut self,
        connection: u64,
        line: &str,
        info: AgentInfo<'_>,
    ) -> Option<String> {
        let request: Value = match serde_json::from_str(line) {
            Ok(v) => v,
            Err(e) => return Some(reply(&Value::Null, Err((PARSE_ERROR, e.to_string())))),
        };
        // batches (arrays) and other non-objects are refused as one invalid request
        if !request.is_object() {
            return Some(reply(
                &Value::Null,
                Err((
                    INVALID_REQUEST,
                    "one JSON-RPC request object per line".into(),
                )),
            ));
        }
        let id = request.get("id").cloned();
        let method = request.get("method").and_then(Value::as_str);
        let answer = match (request.get("jsonrpc").and_then(Value::as_str), method) {
            (Some("2.0"), Some(method)) => {
                let params = request.get("params").cloned().unwrap_or(Value::Null);
                self.agent_method(connection, method, &params, info)
            }
            _ => Err((
                INVALID_REQUEST,
                "a JSON-RPC 2.0 request needs `jsonrpc` and `method`".into(),
            )),
        };
        id.map(|id| reply(&id, answer))
    }

    fn agent_method(
        &mut self,
        connection: u64,
        method: &str,
        params: &Value,
        info: AgentInfo<'_>,
    ) -> Answer {
        match method {
            "strata.hello" => Ok(json!({
                "app_name": info.app_name,
                "app_id": info.app_id,
                "protocol": PROTOCOL,
                "windows": self.open_windows(),
            })),
            "tree.get" => self.agent_tree(params),
            "tree.find" => self.agent_find(params),
            "tree.subscribe" => {
                self.agent.subscribed.insert(connection);
                Ok(Value::Bool(true))
            }
            "node.action" => self.agent_action(params),
            "node.set_text" => self.agent_set_text(params),
            "node.set_value" => {
                let node = node_param(params)?;
                #[expect(clippy::cast_possible_truncation, reason = "values are f32 (spec 07)")]
                let value = params
                    .get("value")
                    .and_then(Value::as_f64)
                    .ok_or_else(|| invalid("`value` (a number) is required"))?
                    as f32;
                self.agent_request_on(node, &A11yRequest::Other("set_value", Some(value)))
            }
            "keys.send" => self.agent_keys(params),
            _ => Err((METHOD_NOT_FOUND, format!("unknown method {method}"))),
        }
    }

    fn open_windows(&self) -> Vec<u32> {
        let mut open: Vec<u32> = self
            .windows
            .iter()
            // the Inspector (spec 27.4) is the core's, not the app's
            .filter(|(id, m)| m.open && **id != self.inspector.window)
            .map(|(id, _)| *id)
            .collect();
        open.sort_unstable();
        open
    }

    /// The semantics tree of `root` (or of every open window) with `test_id`, cut at `depth`.
    fn agent_tree(&self, params: &Value) -> Answer {
        let depth = params
            .get("depth")
            .and_then(Value::as_u64)
            .unwrap_or(MAX_DEPTH)
            .min(MAX_DEPTH);
        let roots = match params.get("root").and_then(Value::as_u64) {
            Some(root) => {
                let root = u32::try_from(root).map_err(|_| invalid("`root` is no node ID"))?;
                if self.nodes.slot(NodeId(root)).is_none() {
                    return Err((REFUSED, format!("node {root} does not exist")));
                }
                vec![root]
            }
            None => self.open_windows(),
        };
        let trees: Vec<Value> = roots
            .into_iter()
            .filter_map(|root| serde_json::from_str(&self.a11y_snapshot(root)).ok())
            .map(|mut tree| {
                self.with_test_ids(&mut tree, depth);
                tree
            })
            .collect();
        Ok(Value::Array(trees))
    }

    /// Adds `test_id` and cuts the children below `depth`.
    fn with_test_ids(&self, tree: &mut Value, depth: u64) {
        let mut stack = vec![(tree, 0u64)];
        while let Some((node, level)) = stack.pop() {
            let Some(object) = node.as_object_mut() else {
                continue;
            };
            let id = object
                .get("id")
                .and_then(Value::as_u64)
                .and_then(|i| u32::try_from(i).ok());
            let test_id = id
                .and_then(|i| self.nodes.slot(NodeId(i)))
                .map(|s| self.text(s, prop::TEST_ID))
                .unwrap_or_default();
            object.insert("test_id".into(), Value::String(test_id));
            if level >= depth {
                object.insert("children".into(), Value::Array(Vec::new()));
            } else if let Some(Value::Array(children)) = object.get_mut("children") {
                stack.extend(children.iter_mut().map(|c| (c, level + 1)));
            }
        }
    }

    /// Nodes whose role, name and `test_id` match all given filters.
    fn agent_find(&self, params: &Value) -> Answer {
        let wanted: Map<String, Value> = ["role", "name", "test_id"]
            .into_iter()
            .filter_map(|k| params.get(k).map(|v| (k.to_owned(), v.clone())))
            .collect();
        if wanted.is_empty() {
            return Err(invalid("give at least one of `role`, `name`, `test_id`"));
        }
        let Value::Array(trees) = self.agent_tree(&Value::Null)? else {
            return Ok(Value::Array(Vec::new()));
        };
        let mut found = Vec::new();
        let mut stack: Vec<Value> = trees;
        while let Some(mut node) = stack.pop() {
            if let Some(Value::Array(children)) = node.get_mut("children").map(Value::take) {
                stack.extend(children);
            }
            if wanted.iter().all(|(k, v)| node.get(k) == Some(v)) {
                found.push(node);
            }
        }
        found.sort_by_key(|n| n.get("id").and_then(Value::as_u64));
        Ok(Value::Array(found))
    }

    fn agent_action(&mut self, params: &Value) -> Answer {
        let node = node_param(params)?;
        let action = params
            .get("action")
            .and_then(Value::as_str)
            .ok_or_else(|| invalid("`action` is required"))?;
        let request = match action {
            "click" => A11yRequest::Click,
            "focus" => A11yRequest::Focus,
            "scroll_into_view" => A11yRequest::ScrollIntoView,
            other => {
                // the names of enum A11yActions are static
                let name = EnumInfo::by_name("A11yActions")
                    .and_then(|e| e.names.iter().find(|n| **n == other).copied())
                    .ok_or_else(|| invalid(&format!("unknown action {other}")))?;
                A11yRequest::Other(name, None)
            }
        };
        self.agent_request_on(node, &request)
    }

    /// An action on `node` as assistive technology would ask for it, with source `agent`.
    fn agent_request_on(&mut self, node: u32, request: &A11yRequest) -> Answer {
        let slot = self
            .nodes
            .slot(NodeId(node))
            .ok_or_else(|| (REFUSED, format!("node {node} does not exist")))?;
        let window = self
            .window_of_slot(slot)
            .ok_or_else(|| (REFUSED, format!("node {node} is in no window")))?;
        if self.disabled(slot) {
            return Err((REFUSED, format!("node {node} is disabled")));
        }
        if matches!(request, A11yRequest::Click) {
            if self.words(slot, prop::ACTIVATABLE)[0] == 0 {
                return Err((REFUSED, format!("node {node} is not activatable")));
            }
            self.activate_from(node, activate_source::AGENT);
        } else {
            self.platform_event(PlatformEvent::A11yAction(
                window,
                u64::from(node),
                request.clone(),
            ));
        }
        Ok(Value::Bool(true))
    }

    /// `node.set_text`: replaces an input's content like user input (spec 18.7).
    fn agent_set_text(&mut self, params: &Value) -> Answer {
        let node = node_param(params)?;
        let text = params
            .get("text")
            .and_then(Value::as_str)
            .ok_or_else(|| invalid("`text` is required"))?;
        // spec 18.7: password fields only with agent_access true, never with mixed
        if self.is_password(node) && self.agent_access() != checked::TRUE {
            return Err((REFUSED, "password fields need agent_access true".into()));
        }
        if self.agent_replace_text(node, text) {
            Ok(Value::Bool(true))
        } else {
            Err((REFUSED, format!("node {node} is no editable input")))
        }
    }

    /// `keys.send`: a key press and release in the active window.
    fn agent_keys(&mut self, params: &Value) -> Answer {
        let text = params
            .get("chord")
            .and_then(Value::as_str)
            .ok_or_else(|| invalid("`chord` is required"))?;
        let (mods, logical) =
            chord(text).ok_or_else(|| invalid(&format!("cannot read the chord {text}")))?;
        let window = self
            .active_window()
            .ok_or_else(|| (REFUSED, "no window is active".to_owned()))?;
        for pressed in [true, false] {
            self.platform_event(PlatformEvent::Key(
                window,
                KeyReport {
                    logical,
                    physical: 0,
                    location: 0,
                    modifiers: mods,
                    pressed,
                    repeat: false,
                },
            ));
        }
        Ok(Value::Bool(true))
    }
}

fn reply(id: &Value, answer: Answer) -> String {
    let body = match answer {
        Ok(result) => json!({ "jsonrpc": "2.0", "id": id, "result": result }),
        Err((code, message)) => {
            json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message } })
        }
    };
    body.to_string()
}

/// The `tree.changed` notification (spec 18.7).
pub(crate) fn tree_changed() -> String {
    json!({ "jsonrpc": "2.0", "method": "tree.changed" }).to_string()
}

#[cfg(test)]
mod tests {
    use super::{chord, key_named};
    use crate::schema::enums::modifiers;

    #[test]
    fn chords_read_like_shortcuts() {
        assert_eq!(key_named("s"), Some(u32::from('s')));
        assert_eq!(key_named("S"), Some(u32::from('s')));
        assert_eq!(key_named("Enter"), Some(0x0011_0000));
        assert_eq!(key_named("F5"), Some(0x0011_0104));
        assert_eq!(key_named("F25"), None);
        let (mods, key) = chord("shift+Tab").unwrap_or_default();
        assert_eq!((mods, key), (modifiers::SHIFT, 0x0011_0001));
        assert!(chord("primary+s").is_some_and(|(m, _)| m & modifiers::PRIMARY != 0));
        assert!(chord("hyper+s").is_none());
        assert!(chord("ctrl+").is_none());
        assert_eq!(chord("ctrl++"), Some((modifiers::CTRL, u32::from('+'))));
        assert_eq!(chord("Enter"), Some((0, 0x0011_0000)));
    }
}
