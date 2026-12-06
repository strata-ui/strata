use super::*;
use crate::parser::Batch;
use crate::schema::DiagnosticCode as D;
use crate::schema::{DiagnosticCode, enums::node_type as nt};
use crate::testing::{Buf, Ev, decode};

fn kernel() -> Kernel {
    Kernel::new(
        crate::platform::headless().info(),
        enums::renderer::SOFTWARE,
    )
}

fn run(k: &mut Kernel, buf: &Buf) -> Vec<Ev> {
    k.apply(&Batch::new(&buf.bytes()).unwrap());
    let mut out = vec![0u8; 1 << 16];
    let written = k.write_events(&mut out).unwrap();
    decode(&out[..written.bytes]).1
}

fn diag_codes(events: &[Ev]) -> Vec<u32> {
    events
        .iter()
        .filter(|e| e.ty == event_type::DIAGNOSTIC)
        .map(|e| e.b)
        .collect()
}

#[test]
fn hello_applies_without_errors() {
    let mut k = kernel();
    k.apply(&Batch::new(include_bytes!("../../../../conformance/writer/hello.bin")).unwrap());
    let mut out = vec![0u8; 4096];
    let w = k.write_events(&mut out).unwrap();
    let (_, events) = decode(&out[..w.bytes]);
    assert!(diag_codes(&events).is_empty());
    let applied = events.last().unwrap();
    assert_eq!(
        (applied.ty, applied.a, applied.b),
        (event_type::BATCH_APPLIED, 1, 0)
    );
    let text = k.nodes().slot(NodeId(2)).unwrap();
    assert_eq!(k.nodes().parent(text), k.nodes().slot(NodeId(1)));
}

#[test]
fn errors_are_skipped_and_counted() {
    let mut k = kernel();
    let mut b = Buf::new(7);
    b.create(1, nt::BOX)
        .create(1, nt::BOX)
        .append(1, 99)
        .create(0, nt::BOX)
        .create(2, nt::APP);
    b.set_f32(1, 0x7FFF, 1.0).rec(0x7777, 0, 0, 0, 0, [0; 4]);
    let events = run(&mut k, &b);
    let want = [
        D::NodeExists,
        D::UnknownNode,
        D::InvalidValue,
        D::InvalidValue,
        D::UnknownProperty,
        D::UnknownOpcode,
    ];
    assert_eq!(diag_codes(&events), want.map(|d| d as u32));
    let first = &events[0];
    assert_eq!(
        (
            first.sub,
            first.a,
            first.v[0],
            u16::try_from(first.v[1]).unwrap()
        ),
        (2, 1, 7, opcode::CREATE)
    );
    assert_eq!(
        events.last().map(|e| (e.ty, e.b)),
        Some((event_type::BATCH_APPLIED, 4))
    );
    assert!(k.nodes().slot(NodeId(1)).is_some());
}

#[test]
fn strict_rolls_back() {
    let mut k = kernel();
    let mut b = Buf::new(3);
    b.flags = flags::STRICT;
    b.create(1, nt::WINDOW)
        .create(2, nt::BOX)
        .append(1, 2)
        .append(2, 1)
        .rec(opcode::MARK, 0, 0, 5, 0, [0; 4]);
    let events = run(&mut k, &b);
    assert_eq!(
        diag_codes(&events),
        [
            DiagnosticCode::InvalidParent as u32,
            DiagnosticCode::BatchRejected as u32
        ]
    );
    assert!(
        events.iter().all(|e| e.ty != event_type::MARK_REACHED),
        "events of a rejected batch are dropped"
    );
    assert!(k.nodes().slot(NodeId(1)).is_none());
}

#[test]
fn quiet_suppresses_batch_applied() {
    let mut k = kernel();
    let mut b = Buf::new(1);
    b.flags = flags::QUIET;
    b.create(1, nt::BOX);
    assert!(run(&mut k, &b).is_empty());
}

#[test]
fn set_data_validation() {
    let mut k = kernel();
    let mut b = Buf::new(1);
    b.create(1, nt::TEXT).set_text(1, prop::TEXT, "Hello");
    b.rec(opcode::SET_DATA, prop::TEXT, 1, 0, 0, [0, 999, 0, 0]);
    let bad = b.data(&[0xFF, 0xFE]);
    b.rec(
        opcode::SET_DATA,
        prop::TEXT,
        1,
        0,
        0,
        [bad[0], bad[1], 0, 0],
    );
    b.rec(opcode::SET, prop::TEXT, 1, 0, 0, [0; 4]);
    let events = run(&mut k, &b);
    assert_eq!(
        diag_codes(&events),
        [D::DataOutOfRange, D::MalformedData, D::InvalidValue].map(|d| d as u32)
    );
    let slot = k.nodes().slot(NodeId(1)).unwrap();
    let info = PropertyInfo::get(prop::TEXT).unwrap();
    assert!(matches!(k.effective(slot, info), Resolved::Set(Value::Data(d)) if &**d == b"Hello"));
}

#[test]
fn applicability_and_app_node() {
    let mut k = kernel();
    let mut b = Buf::new(1);
    b.create(1, nt::TEXT).set_f32(1, prop::OPACITY, 0.5);
    b.set(1, prop::APP_BADGE_COUNT, 0, [3, 0, 0, 0]);
    b.set(NodeId::APP.0, prop::APP_BADGE_COUNT, 0, [3, 0, 0, 0]);
    b.set_f32(NodeId::APP.0, prop::OPACITY, 0.5);
    b.rec(opcode::DESTROY, 0, NodeId::APP.0, 0, 0, [0; 4]);
    let events = run(&mut k, &b);
    assert_eq!(
        diag_codes(&events),
        [
            D::PropertyNotApplicable,
            D::PropertyNotApplicable,
            D::WrongNodeType
        ]
        .map(|d| d as u32)
    );
}

#[test]
fn set_bulk_per_entry_errors() {
    let mut k = kernel();
    let mut b = Buf::new(1);
    b.create(1, nt::BOX).create(2, nt::BOX);
    let mut entries = Vec::new();
    for (node, value) in [(1u32, 0.25f32), (5, 0.5), (2, f32::NAN)] {
        entries.extend(node.to_le_bytes());
        entries.extend(value.to_bits().to_le_bytes());
        entries.extend([0u8; 12]);
    }
    let r = b.data(&entries);
    b.rec(opcode::SET_BULK, prop::OPACITY, 0, 3, 0, [r[0], r[1], 0, 0]);
    b.rec(opcode::SET_BULK, prop::OPACITY, 0, 4, 0, [r[0], r[1], 0, 0]);
    let events = run(&mut k, &b);
    assert_eq!(
        diag_codes(&events),
        [D::UnknownNode, D::InvalidValue, D::DataOutOfRange].map(|d| d as u32)
    );
    let info = PropertyInfo::get(prop::OPACITY).unwrap();
    let slot = k.nodes().slot(NodeId(1)).unwrap();
    assert_eq!(
        k.effective(slot, info),
        Resolved::Set(&Value::Fixed([0.25f32.to_bits(), 0, 0, 0]))
    );
}

#[test]
fn disabled_is_inherited_as_state() {
    let mut k = kernel();
    let mut b = Buf::new(1);
    b.create(1, nt::WINDOW)
        .create(2, nt::BOX)
        .create(3, nt::BOX)
        .append(1, 2)
        .append(2, 3);
    b.set(2, prop::DISABLED, 0, [1, 0, 0, 0]);
    b.set_f32(3, prop::OPACITY, 1.0).set(
        3,
        prop::OPACITY,
        enums::state_mask::DISABLED,
        [0.5f32.to_bits(), 0, 0, 0],
    );
    b.rec(opcode::QUERY, 0, 3, query_kind::NODE_STATE, 42, [0; 4]);
    let events = run(&mut k, &b);
    let q = events
        .iter()
        .find(|e| e.ty == event_type::QUERY_RESULT)
        .unwrap();
    assert_eq!(
        (q.a, q.b, q.v[0]),
        (enums::query_status::OK, 42, enums::state_mask::DISABLED)
    );
    let slot = k.nodes().slot(NodeId(3)).unwrap();
    let info = PropertyInfo::get(prop::OPACITY).unwrap();
    assert_eq!(
        k.effective(slot, info),
        Resolved::Set(&Value::Fixed([0.5f32.to_bits(), 0, 0, 0]))
    );
}

#[test]
fn diagnostics_are_merged_per_code() {
    let mut k = kernel();
    let mut b = Buf::new(1);
    for _ in 0..40 {
        b.rec(opcode::DESTROY, 0, 12345, 0, 0, [0; 4]);
    }
    let events = run(&mut k, &b);
    assert_eq!(diag_codes(&events).len(), 17);
    assert_eq!(
        events.last().map(|e| e.b),
        Some(40),
        "all errors are counted"
    );
}

#[test]
fn events_of_destroyed_nodes_are_dropped() {
    let mut k = kernel();
    let mut e = Event::new(event_type::LAYOUT);
    e.node = 1;
    e.node_bound = true;
    k.events.push(e);
    let mut out = vec![0u8; 4096];
    let w = k.write_events(&mut out).unwrap();
    assert_eq!(w.count, 0);
}

#[test]
fn events_of_destroyed_nodes_do_not_count_as_waiting() {
    let mut k = kernel();
    let mut e = Event::new(event_type::LAYOUT);
    e.node = 1;
    e.node_bound = true;
    k.events.push(e);
    // strata_frame(-1) must keep blocking instead of returning zero events
    assert!(!k.has_events());
}

#[test]
fn strict_rollback_drops_window_operations() {
    let mut k = kernel();
    let mut b = Buf::new(1);
    b.flags = flags::QUIET;
    b.create(1, nt::WINDOW).rec(
        opcode::WINDOW_ACTION,
        0,
        1,
        enums::window_action::SHOW,
        0,
        [0; 4],
    );
    k.apply(&Batch::new(&b.bytes()).unwrap());
    assert_eq!(k.take_platform_ops().len(), 1);
    let mut b = Buf::new(2);
    b.flags = flags::STRICT;
    b.rec(
        opcode::WINDOW_ACTION,
        0,
        1,
        enums::window_action::MAXIMIZE,
        0,
        [0; 4],
    );
    b.rec(opcode::DESTROY, 0, 999, 0, 0, [0; 4]);
    k.apply(&Batch::new(&b.bytes()).unwrap());
    assert!(
        k.take_platform_ops().is_empty(),
        "the rejected batch had no effect"
    );
}

#[test]
fn close_requested_respects_prevent_close() {
    use crate::platform::{PlatformEvent, WindowOp};
    let mut k = kernel();
    let mut b = Buf::new(1);
    b.flags = flags::QUIET;
    b.create(1, nt::WINDOW).create(2, nt::WINDOW);
    b.set(2, prop::PREVENT_CLOSE, 0, [1, 0, 0, 0]);
    for id in [1, 2] {
        b.rec(
            opcode::WINDOW_ACTION,
            0,
            id,
            enums::window_action::SHOW,
            0,
            [0; 4],
        );
    }
    k.apply(&Batch::new(&b.bytes()).unwrap());
    assert_eq!(k.take_platform_ops().len(), 2);
    k.platform_event(PlatformEvent::CloseRequested(1));
    k.platform_event(PlatformEvent::CloseRequested(2));
    assert_eq!(k.take_platform_ops(), [WindowOp::Close(1)]);
    let mut out = vec![0u8; 4096];
    let w = k.write_events(&mut out).unwrap();
    let got: Vec<(u16, u32)> = decode(&out[..w.bytes])
        .1
        .iter()
        .map(|e| (e.ty, e.node))
        .collect();
    let want = [
        (event_type::WINDOW_CLOSE_REQUESTED, 1),
        (event_type::WINDOW_CLOSED, 1),
        (event_type::WINDOW_CLOSE_REQUESTED, 2),
    ];
    assert_eq!(got, want);
}

#[test]
fn the_hovered_nodes_cursor_goes_to_the_platform_once() {
    use crate::platform::{WindowOp, WindowRequest};
    use crate::schema::enums::{cursor, host_pointer_kind, pointer_type};
    let mut k = kernel();
    let mut b = Buf::new(1);
    b.flags = flags::QUIET;
    b.create(1, nt::WINDOW)
        .create(2, nt::BOX)
        .create(3, nt::BOX);
    b.rec(opcode::APPEND, 0, 1, 2, 0, [0; 4]);
    b.rec(opcode::APPEND, 0, 2, 3, 0, [0; 4]);
    b.set(
        1,
        prop::WINDOW_SIZE,
        0,
        [100f32.to_bits(), 100f32.to_bits(), 0, 0],
    );
    b.set(
        1,
        prop::ALIGN_ITEMS,
        0,
        [enums::align_items::START, 0, 0, 0],
    );
    for (n, size) in [(2, 50.0f32), (3, 20.0)] {
        b.set(n, prop::WIDTH, 0, [size.to_bits(), 0, 0, 0]);
        b.set(n, prop::HEIGHT, 0, [size.to_bits(), 0, 0, 0]);
    }
    b.set(2, prop::CURSOR, 0, [cursor::POINTER, 0, 0, 0]);
    b.set(3, prop::CURSOR, 0, [cursor::TEXT, 0, 0, 0]);
    k.apply(&Batch::new(&b.bytes()).unwrap());
    k.layout();
    let _ = k.take_platform_ops();
    let mouse = pointer_type::MOUSE << 8;
    let mut moves = Buf::new(2);
    moves.flags = flags::QUIET;
    // the deepest node wins; the same cursor again sends nothing; outside: default
    for (x, y) in [(10.0f32, 10.0f32), (12.0, 12.0), (40.0, 40.0), (90.0, 90.0)] {
        moves.rec(
            opcode::HOST_POINTER,
            0,
            1,
            host_pointer_kind::MOVE,
            mouse,
            [x.to_bits(), y.to_bits(), 0, 0],
        );
    }
    k.apply(&Batch::new(&moves.bytes()).unwrap());
    let cursors: Vec<u32> = k
        .take_platform_ops()
        .into_iter()
        .filter_map(|op| match op {
            WindowOp::Request(1, WindowRequest::SetCursor(c)) => Some(c),
            _ => None,
        })
        .collect();
    assert_eq!(cursors, [cursor::TEXT, cursor::POINTER, cursor::DEFAULT]);
    // the pointer stands still over node 3; its cursor changes: found again after layout
    let mut back = Buf::new(3);
    back.flags = flags::QUIET;
    back.rec(
        opcode::HOST_POINTER,
        0,
        1,
        host_pointer_kind::MOVE,
        mouse,
        [10f32.to_bits(), 10f32.to_bits(), 0, 0],
    );
    k.apply(&Batch::new(&back.bytes()).unwrap());
    let _ = k.take_platform_ops();
    let mut change = Buf::new(4);
    change.flags = flags::QUIET;
    change.set(3, prop::CURSOR, 0, [cursor::MOVE, 0, 0, 0]);
    k.apply(&Batch::new(&change.bytes()).unwrap());
    k.layout();
    assert_eq!(
        k.take_platform_ops(),
        [WindowOp::Request(1, WindowRequest::SetCursor(cursor::MOVE))]
    );
}

#[test]
fn window_roles_and_resize_borders_reach_the_platform() {
    use crate::platform::{ResizeEdge, WindowOp, WindowRequest};
    use crate::schema::enums::{
        cursor, host_pointer_kind, mouse_button, pointer_type, window_role,
    };
    let mut k = kernel();
    let mut b = Buf::new(1);
    b.flags = flags::QUIET;
    b.create(1, nt::WINDOW)
        .create(2, nt::BOX)
        .create(3, nt::BOX);
    b.rec(opcode::APPEND, 0, 1, 2, 0, [0; 4]);
    b.rec(opcode::APPEND, 0, 1, 3, 0, [0; 4]);
    b.set(
        1,
        prop::WINDOW_SIZE,
        0,
        [200f32.to_bits(), 100f32.to_bits(), 0, 0],
    );
    b.set(
        1,
        prop::ALIGN_ITEMS,
        0,
        [enums::align_items::START, 0, 0, 0],
    );
    b.set(1, prop::TITLEBAR, 0, [enums::titlebar::HIDDEN, 0, 0, 0]);
    b.set(
        1,
        prop::CAPTION_BUTTONS,
        0,
        [enums::caption_buttons::CUSTOM, 0, 0, 0],
    );
    for (n, role) in [(2, window_role::DRAG), (3, window_role::CAPTION_MINIMIZE)] {
        b.set(n, prop::WIDTH, 0, [50f32.to_bits(), 0, 0, 0]);
        b.set(n, prop::HEIGHT, 0, [30f32.to_bits(), 0, 0, 0]);
        b.set(n, prop::WINDOW_ROLE, 0, [role, 0, 0, 0]);
    }
    k.apply(&Batch::new(&b.bytes()).unwrap());
    k.layout();
    let _ = k.take_platform_ops();
    let mouse = pointer_type::MOUSE << 8;
    let mut p = Buf::new(2);
    p.flags = flags::QUIET;
    let mut ptr = |kind: u32, button: u32, x: f32, y: f32| {
        p.rec(
            opcode::HOST_POINTER,
            0,
            1,
            kind,
            mouse | button,
            [x.to_bits(), y.to_bits(), 0, 0],
        );
    };
    // drag area: move with the primary button, the window menu with the secondary one
    ptr(host_pointer_kind::DOWN, mouse_button::PRIMARY, 20.0, 15.0);
    ptr(host_pointer_kind::UP, mouse_button::PRIMARY, 20.0, 15.0);
    ptr(host_pointer_kind::DOWN, mouse_button::SECONDARY, 30.0, 15.0);
    ptr(host_pointer_kind::UP, mouse_button::SECONDARY, 30.0, 15.0);
    // a click on the caption_minimize node
    ptr(host_pointer_kind::DOWN, mouse_button::PRIMARY, 70.0, 15.0);
    ptr(host_pointer_kind::UP, mouse_button::PRIMARY, 70.0, 15.0);
    // the right border: a resize cursor, a press resizes
    ptr(host_pointer_kind::MOVE, mouse_button::NONE, 196.0, 60.0);
    ptr(host_pointer_kind::DOWN, mouse_button::PRIMARY, 196.0, 60.0);
    k.apply(&Batch::new(&p.bytes()).unwrap());
    let requests: Vec<WindowRequest> = k
        .take_platform_ops()
        .into_iter()
        .filter_map(|op| match op {
            WindowOp::Request(1, r) => Some(r),
            _ => None,
        })
        .collect();
    assert_eq!(
        requests,
        [
            WindowRequest::BeginMove,
            WindowRequest::ShowMenu([30.0, 15.0]),
            WindowRequest::Minimize,
            WindowRequest::SetCursor(cursor::EW_RESIZE),
            WindowRequest::BeginResize(ResizeEdge::East),
        ]
    );
}

#[test]
fn a_huge_paste_into_a_password_input_keeps_bullets_and_text_in_step() {
    let mut k = kernel();
    let mut b = Buf::new(1);
    b.flags = flags::QUIET;
    b.create(1, nt::WINDOW).create(2, nt::INPUT);
    b.rec(opcode::APPEND, 0, 1, 2, 0, [0; 4]);
    b.set(
        2,
        prop::INPUT_KIND,
        0,
        [enums::input_kind::PASSWORD, 0, 0, 0],
    );
    b.rec(
        opcode::WINDOW_ACTION,
        0,
        1,
        enums::window_action::SHOW,
        0,
        [0; 4],
    );
    b.rec(opcode::FOCUS, 0, 2, 0, 0, [0; 4]);
    k.apply(&Batch::new(&b.bytes()).unwrap());
    k.platform_event(crate::platform::PlatformEvent::FocusChanged(1, true));
    // each bullet takes 3 bytes, so the editor's 1 MiB limit cuts the bullets first
    let text = "a".repeat(400_000);
    for batch in 2..4 {
        let mut paste = Buf::new(batch);
        paste.flags = flags::QUIET;
        let [offset, length] = paste.data(text.as_bytes());
        paste.rec(opcode::HOST_TEXT, 0, 1, 0, 0, [offset, length, 0, 0]);
        k.apply(&Batch::new(&paste.bytes()).unwrap());
    }
    let id = 2;
    let (shown, _) = k.content(id).unwrap();
    let real = k.input_text(id);
    assert_eq!(shown.chars().count(), real.chars().count());
    assert!(shown.len() <= 1 << 20 && real.len() < 400_000);
}

#[test]
fn the_title_bar_leaves_pressed_content_and_fixed_windows_alone() {
    use crate::platform::{PlatformEvent, WindowOp, WindowRequest};
    use crate::schema::enums::{host_pointer_kind, mouse_button, pointer_type, window_role};
    let mut k = kernel();
    let mut b = Buf::new(1);
    b.flags = flags::QUIET;
    b.create(1, nt::WINDOW).create(2, nt::BOX);
    b.rec(opcode::APPEND, 0, 1, 2, 0, [0; 4]);
    b.set(
        1,
        prop::WINDOW_SIZE,
        0,
        [200f32.to_bits(), 100f32.to_bits(), 0, 0],
    );
    b.set(
        1,
        prop::ALIGN_ITEMS,
        0,
        [enums::align_items::START, 0, 0, 0],
    );
    b.set(1, prop::TITLEBAR, 0, [enums::titlebar::EXTENDED, 0, 0, 0]);
    b.set(2, prop::WIDTH, 0, [200f32.to_bits(), 0, 0, 0]);
    b.set(2, prop::HEIGHT, 0, [30f32.to_bits(), 0, 0, 0]);
    b.set(2, prop::WINDOW_ROLE, 0, [window_role::DRAG, 0, 0, 0]);
    b.rec(
        opcode::WINDOW_ACTION,
        0,
        1,
        enums::window_action::SHOW,
        0,
        [0; 4],
    );
    k.apply(&Batch::new(&b.bytes()).unwrap());
    k.layout();
    let _ = k.take_platform_ops();
    let mouse = pointer_type::MOUSE << 8;
    let requests = |k: &mut Kernel, presses: &[(u32, u32, f32, f32)]| {
        let mut p = Buf::new(9);
        p.flags = flags::QUIET;
        for &(kind, button, x, y) in presses {
            p.rec(
                opcode::HOST_POINTER,
                0,
                1,
                kind,
                mouse | button,
                [x.to_bits(), y.to_bits(), 0, 0],
            );
        }
        k.apply(&Batch::new(&p.bytes()).unwrap());
        k.take_platform_ops()
            .into_iter()
            .filter_map(|op| match op {
                WindowOp::Request(1, r) => Some(r),
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    let (down, up, mv) = (
        host_pointer_kind::DOWN,
        host_pointer_kind::UP,
        host_pointer_kind::MOVE,
    );
    let (primary, none) = (mouse_button::PRIMARY, mouse_button::NONE);
    // a press in the content keeps its moves even over the resize border
    let got = requests(
        &mut k,
        &[
            (down, primary, 20.0, 50.0),
            (mv, none, 197.0, 50.0),
            (up, primary, 197.0, 50.0),
        ],
    );
    assert!(got.is_empty(), "{got:?}");
    // a press after the window moved is no double press
    let got = requests(
        &mut k,
        &[(down, primary, 20.0, 10.0), (up, primary, 20.0, 10.0)],
    );
    assert_eq!(got, [WindowRequest::BeginMove]);
    k.platform_event(PlatformEvent::Moved(1, [50.0, 50.0]));
    let got = requests(
        &mut k,
        &[(down, primary, 20.0, 10.0), (up, primary, 20.0, 10.0)],
    );
    assert_eq!(got, [WindowRequest::BeginMove]);
    // a window that cannot be resized has no resize borders
    let mut fixed = Buf::new(10);
    fixed.flags = flags::QUIET;
    fixed.set(1, prop::RESIZABLE, 0, [0, 0, 0, 0]);
    k.apply(&Batch::new(&fixed.bytes()).unwrap());
    let _ = k.take_platform_ops();
    let got = requests(
        &mut k,
        &[(down, primary, 197.0, 50.0), (up, primary, 197.0, 50.0)],
    );
    assert!(
        !got.iter()
            .any(|r| matches!(r, WindowRequest::BeginResize(_))),
        "{got:?}"
    );
}

#[test]
fn a_touch_pan_cancels_the_press_and_bounces_at_the_edge() {
    use crate::schema::enums::{event_mask, host_pointer_kind, overscroll, pointer_type};
    let mut k = kernel();
    let mut b = Buf::new(1);
    b.flags = flags::QUIET;
    b.create(1, nt::WINDOW)
        .create(2, nt::SCROLL)
        .create(3, nt::BOX);
    b.rec(opcode::APPEND, 0, 1, 2, 0, [0; 4]);
    b.rec(opcode::APPEND, 0, 2, 3, 0, [0; 4]);
    b.set(
        1,
        prop::WINDOW_SIZE,
        0,
        [200f32.to_bits(), 200f32.to_bits(), 0, 0],
    );
    b.set(
        1,
        prop::ALIGN_ITEMS,
        0,
        [enums::align_items::START, 0, 0, 0],
    );
    b.set(2, prop::WIDTH, 0, [100f32.to_bits(), 0, 0, 0]);
    b.set(2, prop::HEIGHT, 0, [100f32.to_bits(), 0, 0, 0]);
    b.set(2, prop::OVERSCROLL, 0, [overscroll::BOUNCE, 0, 0, 0]);
    b.set(3, prop::WIDTH, 0, [100f32.to_bits(), 0, 0, 0]);
    b.set(3, prop::HEIGHT, 0, [300f32.to_bits(), 0, 0, 0]);
    b.set(3, prop::EVENTS, 0, [event_mask::POINTER_BUTTONS, 0, 0, 0]);
    b.rec(opcode::DEBUG_SET, 0, 0, 32, 0, [0; 4]);
    k.apply(&Batch::new(&b.bytes()).unwrap());
    k.layout();
    let _ = run(&mut k, &Buf::new(2));
    let touch = pointer_type::TOUCH << 8;
    let mut p = Buf::new(3);
    p.flags = flags::QUIET;
    // pulling down at the top: past the slop the press ends, the content stretches
    for (kind, y) in [
        (host_pointer_kind::DOWN, 20.0f32),
        (host_pointer_kind::MOVE, 60.0),
    ] {
        p.rec(
            opcode::HOST_POINTER,
            0,
            1,
            kind,
            touch,
            [50f32.to_bits(), y.to_bits(), 0, 0],
        );
    }
    let events = run(&mut k, &p);
    let kinds: Vec<u16> = events.iter().map(|e| e.ty).collect();
    assert_eq!(
        kinds,
        [event_type::POINTER_DOWN, event_type::POINTER_CANCEL]
    );
    // 40 px down, half of it as stretch: the position stays at the start
    assert_eq!(
        k.stretch_of(2).map(f32::to_bits),
        [0.0, -20.0f32].map(f32::to_bits)
    );
    // released, the edge springs back
    let mut up = Buf::new(4);
    up.flags = flags::QUIET;
    up.rec(
        opcode::HOST_POINTER,
        0,
        1,
        host_pointer_kind::UP,
        touch,
        [50f32.to_bits(), 60f32.to_bits(), 0, 0],
    );
    let _ = run(&mut k, &up);
    for _ in 0..20 {
        let mut tick = Buf::new(5);
        tick.rec(
            opcode::DEBUG_ADVANCE_TIME,
            0,
            0,
            0,
            0,
            [50f32.to_bits(), 0, 0, 0],
        );
        let _ = run(&mut k, &tick);
        k.tick_scroll();
    }
    assert_eq!(k.stretch_of(2).map(f32::to_bits), [0; 2]);
    // the same pull in steps of 10 px stretches as far as in one move
    let mut steps = Buf::new(6);
    steps.flags = flags::QUIET;
    for (kind, y) in [
        (host_pointer_kind::DOWN, 20.0f32),
        (host_pointer_kind::MOVE, 30.0),
        (host_pointer_kind::MOVE, 40.0),
        (host_pointer_kind::MOVE, 50.0),
        (host_pointer_kind::MOVE, 60.0),
    ] {
        steps.rec(
            opcode::HOST_POINTER,
            0,
            1,
            kind,
            touch,
            [50f32.to_bits(), y.to_bits(), 0, 0],
        );
    }
    let _ = run(&mut k, &steps);
    assert_eq!(
        k.stretch_of(2).map(f32::to_bits),
        [0.0, -20.0f32].map(f32::to_bits)
    );
}

#[test]
fn the_caret_blinks_and_shows_again_after_typing() {
    let mut k = kernel();
    let mut b = Buf::new(1);
    b.flags = flags::QUIET;
    b.rec(opcode::DEBUG_SET, 0, 0, 32, 0, [0; 4]);
    b.create(1, nt::WINDOW).create(2, nt::INPUT);
    b.rec(opcode::APPEND, 0, 1, 2, 0, [0; 4]);
    b.rec(
        opcode::WINDOW_ACTION,
        0,
        1,
        enums::window_action::SHOW,
        0,
        [0; 4],
    );
    b.rec(opcode::FOCUS, 0, 2, 0, 0, [0; 4]);
    k.apply(&Batch::new(&b.bytes()).unwrap());
    k.platform_event(crate::platform::PlatformEvent::FocusChanged(1, true));
    k.layout();
    let caret = |k: &Kernel| k.input_view(2, 200.0).unwrap().view.caret.is_some();
    let advance = |k: &mut Kernel, ms: f32| {
        let mut t = Buf::new(2);
        t.flags = flags::QUIET;
        t.rec(
            opcode::DEBUG_ADVANCE_TIME,
            0,
            0,
            0,
            0,
            [ms.to_bits(), 0, 0, 0],
        );
        k.apply(&Batch::new(&t.bytes()).unwrap());
        k.tick_input();
    };
    assert!(k.caret_blinking());
    assert!(caret(&k));
    // 530 ms on, 530 ms off
    advance(&mut k, 600.0);
    assert!(!caret(&k));
    advance(&mut k, 500.0);
    assert!(caret(&k));
    advance(&mut k, 500.0);
    assert!(!caret(&k));
    // typing shows it at once
    let mut t = Buf::new(3);
    t.flags = flags::QUIET;
    let [offset, length] = t.data(b"x");
    t.rec(opcode::HOST_TEXT, 0, 1, 0, 0, [offset, length, 0, 0]);
    k.apply(&Batch::new(&t.bytes()).unwrap());
    assert!(caret(&k));
}

#[test]
fn a_native_ime_commit_is_no_cancel_and_a_hidden_cursor_keeps_the_ime() {
    use crate::platform::{ImeReport, PlatformEvent, WindowOp, WindowRequest};
    let mut k = kernel();
    let mut b = Buf::new(1);
    b.flags = flags::QUIET;
    b.create(1, nt::WINDOW).create(2, nt::INPUT);
    b.rec(opcode::APPEND, 0, 1, 2, 0, [0; 4]);
    b.rec(
        opcode::WINDOW_ACTION,
        0,
        1,
        enums::window_action::SHOW,
        0,
        [0; 4],
    );
    b.rec(opcode::FOCUS, 0, 2, 0, 0, [0; 4]);
    k.apply(&Batch::new(&b.bytes()).unwrap());
    k.platform_event(PlatformEvent::FocusChanged(1, true));
    k.layout();
    let _ = k.take_platform_ops();
    // a preedit with a hidden cursor (plain kana input): the IME stays allowed
    k.platform_event(PlatformEvent::Ime(1, ImeReport::Preedit("k".into(), None)));
    k.layout();
    let ops = k.take_platform_ops();
    assert!(
        !ops.contains(&WindowOp::Request(1, WindowRequest::ImeAllowed(false))),
        "{ops:?}"
    );
    // winit clears the preedit right before the commit
    k.platform_event(PlatformEvent::Ime(1, ImeReport::PreeditCleared));
    k.platform_event(PlatformEvent::Ime(1, ImeReport::Commit("か".into())));
    k.layout();
    let mut out = vec![0u8; 1 << 16];
    let w = k.write_events(&mut out).unwrap();
    let phases: Vec<u16> = decode(&out[..w.bytes])
        .1
        .iter()
        .filter(|e| e.ty == event_type::COMPOSITION)
        .map(|e| e.sub)
        .collect();
    let (start, commit) = (
        u16::try_from(enums::composition_phase::START).unwrap(),
        u16::try_from(enums::composition_phase::COMMIT).unwrap(),
    );
    assert_eq!(phases, [start, commit]);
}

#[test]
fn semantics_reach_the_platform_and_actions_come_back() {
    use crate::platform::{A11yRequest, PlatformEvent, WindowOp};
    use crate::schema::enums::{activate_source, focusable};
    let mut k = kernel();
    let mut b = Buf::new(1);
    b.flags = flags::QUIET;
    b.create(1, nt::WINDOW).create(2, nt::BOX);
    b.rec(opcode::APPEND, 0, 1, 2, 0, [0; 4]);
    b.set_f32(2, prop::WIDTH, 20.0)
        .set_f32(2, prop::HEIGHT, 20.0);
    b.set(2, prop::ACTIVATABLE, 0, [1, 0, 0, 0]);
    b.set(2, prop::FOCUSABLE, 0, [focusable::TAB, 0, 0, 0]);
    b.set(2, prop::A11Y_ACTIONS, 0, [1 << 2, 0, 0, 0]);
    b.rec(
        opcode::WINDOW_ACTION,
        0,
        1,
        enums::window_action::SHOW,
        0,
        [0; 4],
    );
    k.apply(&Batch::new(&b.bytes()).unwrap());
    k.platform_event(PlatformEvent::FocusChanged(1, true));
    k.layout();
    let _ = k.scenes();
    let sent: Vec<WindowOp> = k
        .take_platform_ops()
        .into_iter()
        .filter(|op| matches!(op, WindowOp::Semantics(..)))
        .collect();
    let [WindowOp::Semantics(1, tree)] = sent.as_slice() else {
        panic!("{sent:?}");
    };
    assert!(tree.nodes.iter().any(|n| n.id == 2));
    // an unchanged tree is not sent again
    k.layout();
    let _ = k.scenes();
    assert!(
        !k.take_platform_ops()
            .iter()
            .any(|op| matches!(op, WindowOp::Semantics(..)))
    );
    // click activates with source a11y, focus focuses, increment becomes A11Y_ACTION
    let _ = run(&mut k, &Buf::new(2));
    k.platform_event(PlatformEvent::A11yAction(1, 2, A11yRequest::Click));
    k.platform_event(PlatformEvent::A11yAction(1, 2, A11yRequest::Focus));
    k.platform_event(PlatformEvent::A11yAction(
        1,
        2,
        A11yRequest::Other("increment", None),
    ));
    let mut out = vec![0u8; 1 << 16];
    let w = k.write_events(&mut out).unwrap();
    let got: Vec<(u16, u32, u32)> = decode(&out[..w.bytes])
        .1
        .iter()
        .map(|e| (e.ty, e.node, e.a))
        .collect();
    assert_eq!(
        got,
        [
            (event_type::ACTIVATE, 2, activate_source::A11Y),
            (event_type::A11Y_ACTION, 2, 2),
        ]
    );
    assert_eq!(k.focused_node(1), Some(2));
}

/// spec 19.1, 19.4: showing a window with `host_surface` attaches it to that surface with the
/// handle words of its `SurfaceHandle`; destroying the window detaches it.
#[test]
fn host_surfaces_are_attached_and_detached() {
    use crate::platform::WindowOp;
    let mut k = kernel();
    let mut b = Buf::new(1);
    b.flags = flags::QUIET;
    b.create(1, nt::WINDOW);
    let mut handle = Vec::new();
    for w in [enums::surface_kind::WIN32_HWND, 0, 0x1234, 0x5, 0, 0] {
        handle.extend(u32::to_le_bytes(w));
    }
    let [o, l] = b.data(&handle);
    b.rec(opcode::SET_DATA, prop::HOST_SURFACE, 1, 0, 0, [o, l, 0, 0]);
    b.rec(
        opcode::WINDOW_ACTION,
        0,
        1,
        enums::window_action::SHOW,
        0,
        [0; 4],
    );
    k.apply(&Batch::new(&b.bytes()).unwrap());
    let ops = k.take_platform_ops();
    assert!(
        ops.contains(&WindowOp::Attach(
            1,
            enums::surface_kind::WIN32_HWND,
            0x5_0000_1234,
            0
        )),
        "{ops:?}"
    );
    let mut b = Buf::new(2);
    b.rec(opcode::DESTROY, 0, 1, 0, 0, [0; 4]);
    k.apply(&Batch::new(&b.bytes()).unwrap());
    assert!(k.take_platform_ops().contains(&WindowOp::Detach(1)));
}

/// spec 19.5: the semantics tree of a window on a Win32 child window goes to the platform
/// (UI Automation connects child windows), with the scale the host reported; other host
/// surfaces have no bridge in the core. Closing the window detaches its surface.
#[test]
fn semantics_of_embedded_windows_go_out_for_win32_surfaces_only() {
    use crate::platform::WindowOp;
    let mut k = kernel();
    let mut b = Buf::new(1);
    b.flags = flags::QUIET;
    for (window, kind) in [
        (1, enums::surface_kind::WIN32_HWND),
        (3, enums::surface_kind::X11_WINDOW),
    ] {
        b.create(window, nt::WINDOW).create(window + 1, nt::BOX);
        b.rec(opcode::APPEND, 0, window, window + 1, 0, [0; 4]);
        b.set(window + 1, prop::ROLE, 0, [enums::role::BUTTON, 0, 0, 0])
            .set_text(window + 1, prop::LABEL, "OK")
            .set_f32(window + 1, prop::WIDTH, 40.0)
            .set_f32(window + 1, prop::HEIGHT, 20.0);
        let mut handle = Vec::new();
        for w in [kind, 0, 0x1234 + window, 0, 0, 0] {
            handle.extend(u32::to_le_bytes(w));
        }
        let [o, l] = b.data(&handle);
        b.rec(
            opcode::SET_DATA,
            prop::HOST_SURFACE,
            window,
            0,
            0,
            [o, l, 0, 0],
        );
        b.rec(
            opcode::WINDOW_ACTION,
            0,
            window,
            enums::window_action::SHOW,
            0,
            [0; 4],
        );
        b.rec(
            opcode::HOST_RESIZE,
            0,
            window,
            0,
            0,
            [200f32.to_bits(), 100f32.to_bits(), 2f32.to_bits(), 0],
        );
    }
    k.apply(&Batch::new(&b.bytes()).unwrap());
    k.layout();
    let _ = k.scenes();
    let sent: Vec<(u32, f32)> = k
        .take_platform_ops()
        .into_iter()
        .filter_map(|op| match op {
            WindowOp::Semantics(id, tree) => {
                assert!(tree.nodes.iter().any(|n| n.id == id + 1), "{tree:?}");
                Some((id, tree.scale))
            }
            _ => None,
        })
        .collect();
    assert_eq!(sent, [(1, 2.0)]);
    // a closed embedded window lets its surface go, so assistive technology no longer sees it
    let mut b = Buf::new(2);
    b.rec(
        opcode::WINDOW_ACTION,
        0,
        1,
        enums::window_action::CLOSE,
        0,
        [0; 4],
    );
    k.apply(&Batch::new(&b.bytes()).unwrap());
    assert!(k.take_platform_ops().contains(&WindowOp::Detach(1)));
}

/// spec 27.4: a recording marks the records that carry password text as they are applied,
/// so the order inside a batch counts; the node stays secret for the session.
#[test]
fn recording_marks_password_records_as_they_are_applied() {
    let mut k = kernel();
    k.start_recording();
    let mut b = Buf::new(1);
    b.flags = flags::QUIET;
    b.create(2, nt::INPUT)
        .set_text(2, prop::VALUE, "before")
        .set(
            2,
            prop::INPUT_KIND,
            0,
            [enums::input_kind::PASSWORD, 0, 0, 0],
        )
        .set_text(2, prop::VALUE, "hunter2");
    k.apply(&Batch::new(&b.bytes()).unwrap());
    assert_eq!(k.secret_records(), [false, false, false, true]);
    assert!(k.secret_node(2));
    assert!(!k.secret_node(3));
}

/// spec 18.7: the agent endpoint's JSON-RPC on a kernel: hello, the tree with `test_id`,
/// find, actions with source `agent`, `set_text` and password fields, keys, errors.
#[test]
fn the_agent_protocol_answers_from_the_semantics_tree() {
    use super::AgentInfo;
    use crate::schema::enums::{activate_source, checked, focusable};
    let info = AgentInfo {
        app_id: "dev.strata.tests",
        app_name: "Tests",
    };
    let mut k = kernel();
    let mut b = Buf::new(1);
    b.flags = flags::QUIET;
    b.create(1, nt::WINDOW)
        .create(2, nt::BOX)
        .create(3, nt::INPUT);
    b.rec(opcode::APPEND, 0, 1, 2, 0, [0; 4]);
    b.rec(opcode::APPEND, 0, 1, 3, 0, [0; 4]);
    b.set(2, prop::ROLE, 0, [enums::role::BUTTON, 0, 0, 0])
        .set_text(2, prop::LABEL, "Save")
        .set_text(2, prop::TEST_ID, "save")
        .set_f32(2, prop::WIDTH, 40.0)
        .set_f32(2, prop::HEIGHT, 20.0);
    b.set(2, prop::ACTIVATABLE, 0, [1, 0, 0, 0]);
    b.set(3, prop::FOCUSABLE, 0, [focusable::TAB, 0, 0, 0]);
    b.set(
        3,
        prop::INPUT_KIND,
        0,
        [enums::input_kind::PASSWORD, 0, 0, 0],
    );
    b.set(
        0xFFFF_FFFF,
        prop::AGENT_ACCESS,
        0,
        [checked::MIXED, 0, 0, 0],
    );
    b.rec(
        opcode::WINDOW_ACTION,
        0,
        1,
        enums::window_action::SHOW,
        0,
        [0; 4],
    );
    let _ = run(&mut k, &b);
    k.layout();
    let _ = k.scenes();
    let ask = |k: &mut Kernel, body: &str| -> serde_json::Value {
        let line = format!("{{\"jsonrpc\":\"2.0\",\"id\":7,{body}}}");
        let answer = k.agent_request(1, &line, info).unwrap_or_default();
        serde_json::from_str(&answer).unwrap_or_default()
    };
    let hello = ask(&mut k, r#""method":"strata.hello","params":{"client":"t"}"#);
    assert_eq!(hello["result"]["app_id"], "dev.strata.tests");
    assert_eq!(hello["result"]["windows"], serde_json::json!([1]));
    let found = ask(
        &mut k,
        r#""method":"tree.find","params":{"test_id":"save"}"#,
    );
    assert_eq!(found["result"][0]["id"], 2);
    assert_eq!(found["result"][0]["name"], "Save");
    let tree = ask(&mut k, r#""method":"tree.get","params":{"depth":0}"#);
    assert_eq!(tree["result"][0]["children"], serde_json::json!([]));
    // click: ACTIVATE with source agent
    let clicked = ask(
        &mut k,
        r#""method":"node.action","params":{"id":2,"action":"click"}"#,
    );
    assert_eq!(clicked["result"], true);
    let mut out = vec![0u8; 1 << 16];
    let written = k.write_events(&mut out).unwrap();
    let events = decode(&out[..written.bytes]).1;
    assert!(
        events
            .iter()
            .any(|e| e.ty == event_type::ACTIVATE && e.node == 2 && e.a == activate_source::AGENT)
    );
    // a password field refuses set_text with agent_access mixed
    let refused = ask(
        &mut k,
        r#""method":"node.set_text","params":{"id":3,"text":"x"}"#,
    );
    assert_eq!(refused["error"]["code"], -32000);
    let unknown = ask(&mut k, r#""method":"nope""#);
    assert_eq!(unknown["error"]["code"], -32601);
    let bad = k.agent_request(1, "{not json", info).unwrap_or_default();
    assert!(bad.contains("-32700"), "{bad}");
    let batch = k.agent_request(1, "[]", info).unwrap_or_default();
    assert!(batch.contains("-32600"), "{batch}");
    // a notification (no id) gets no answer
    assert!(
        k.agent_request(1, r#"{"jsonrpc":"2.0","method":"tree.subscribe"}"#, info)
            .is_none()
    );
}

#[test]
fn the_inspector_shows_the_tree_and_the_selected_node() {
    use crate::schema::enums::{host_pointer_kind, mouse_button, window_action};
    let mut k = kernel();
    // spec 27.4: STRATA_INSPECT=1 sets this
    k.set_inspect(true);
    let mut b = Buf::new(1);
    b.flags = flags::QUIET;
    b.create(1, nt::WINDOW).create(2, nt::BOX);
    b.rec(opcode::APPEND, 0, 1, 2, 0, [0; 4]);
    b.set(2, prop::WIDTH, 0, [30f32.to_bits(), 0, 0, 0]);
    b.set(
        1,
        prop::WINDOW_SIZE,
        0,
        [100f32.to_bits(), 100f32.to_bits(), 0, 0],
    );
    b.rec(opcode::WINDOW_ACTION, 0, 1, window_action::SHOW, 0, [0; 4]);
    let first = run(&mut k, &b);
    k.layout();
    let window = k.inspector.window;
    assert!(
        instance::is_internal(window),
        "the window is the core's own"
    );
    let lines: Vec<String> = k.inspector_tree().into_iter().map(|(_, _, s)| s).collect();
    assert!(lines.iter().any(|l| l == "window #1"), "{lines:?}");
    assert!(lines.iter().any(|l| l == "box #2"), "{lines:?}");
    assert!(
        !lines.iter().any(|l| l.contains("(internal)")),
        "the inspector's own nodes are not listed: {lines:?}"
    );
    // a press on the line of #2 selects it; its width is the app's
    let line = k
        .inspector
        .tree_nodes
        .iter()
        .find(|(_, n)| *n == 2)
        .map(|(l, _)| *l)
        .expect("a line for #2");
    k.inspector_pointer(
        host_pointer_kind::DOWN,
        mouse_button::PRIMARY,
        &[line, window],
    );
    k.layout();
    assert_eq!(k.inspector.selected, Some(2));
    let details = k.inspector_details();
    assert!(
        details.iter().any(|l| l == "  width = 30 px (app)"),
        "{details:?}"
    );
    assert!(
        details.iter().any(|l| l.starts_with("box: ")),
        "{details:?}"
    );
    // the app hears nothing of the inspector's window
    let mut out = vec![0u8; 1 << 16];
    let w = k.write_events(&mut out).unwrap();
    let (_, later) = decode(&out[..w.bytes]);
    for e in first.iter().chain(&later) {
        assert!(matches!(e.node, 0..=2), "event {} on node {}", e.ty, e.node);
        assert!(
            !(e.node == 0 && event_type::name(e.ty).is_some_and(|n| n.starts_with("WINDOW"))),
            "a window event of the inspector reached the app"
        );
    }
}

#[test]
fn the_inspector_opens_logs_once_and_stops_when_closed() {
    use crate::platform::WindowOp;
    use crate::schema::enums::window_action;
    let mut k = kernel();
    k.set_inspect(true);
    let mut b = Buf::new(1);
    b.flags = flags::QUIET;
    b.create(1, nt::WINDOW).create(2, nt::BOX);
    b.rec(opcode::APPEND, 0, 1, 2, 0, [0; 4]);
    b.rec(opcode::WINDOW_ACTION, 0, 1, window_action::SHOW, 0, [0; 4]);
    run(&mut k, &b);
    let _ = k.take_platform_ops();
    k.layout();
    let window = k.inspector.window;
    // the native window comes with the layout that built it, not with the next batch
    assert!(
        k.take_platform_ops()
            .iter()
            .any(|op| matches!(op, WindowOp::Sync(w, ..) if *w == window)),
        "no window op for the inspector"
    );
    // events go to the log once, as they are delivered, however small the buffer
    for i in 0..4u32 {
        let mut e = Event::new(event_type::MARK_REACHED);
        e.a = i;
        k.events.push(e);
    }
    let mut small = vec![0u8; 32 + 32 * 2];
    while k.write_events(&mut small).is_some_and(|w| w.count > 0) {}
    let marks = k
        .inspector
        .log
        .iter()
        .filter(|l| l.starts_with("MARK_REACHED"))
        .count();
    assert_eq!(marks, 4);
    // a destroyed node is no longer selected
    k.inspector.selected = Some(2);
    let mut b = Buf::new(2);
    b.flags = flags::QUIET;
    b.rec(opcode::DESTROY, 0, 2, 0, 0, [0; 4]);
    run(&mut k, &b);
    assert_eq!(k.inspector.selected, None);
    // the user closes it: no more refreshes, no more wake-ups
    k.close_window(window);
    k.layout();
    assert!(!k.inspector.wanted);
    assert!(k.inspector_wake_in().is_none());
    assert!(!k.wants_stage_times());
}

#[test]
fn agent_access_mixed_asks_the_user_per_connection() {
    use crate::platform::services::ServiceOp;
    use crate::platform::{PlatformEvent, PlatformInfo, WindowOp};
    use crate::schema::enums::{platform, query_status};
    // headless contexts cannot ask: the connection is refused
    let mut headless = kernel();
    assert!(!headless.agent_ask(1, Some("tool.exe"), "App"));
    let mut k = Kernel::new(
        PlatformInfo {
            platform: platform::WINDOWS,
            features: 0,
            monitors: false,
        },
        enums::renderer::SOFTWARE,
    );
    assert!(k.agent_ask(7, Some("tool.exe"), "App"));
    assert!(k.agent_ask(8, None, "App"));
    let asked: Vec<(u32, String)> = k
        .take_platform_ops()
        .into_iter()
        .filter_map(|op| match op {
            WindowOp::Service(ServiceOp::MessageBox(request, _, _, spec)) => {
                Some((request, spec.message))
            }
            _ => None,
        })
        .collect();
    assert_eq!(asked.len(), 2);
    assert_eq!(asked[0].1, "tool.exe wants to control this app.");
    assert_eq!(asked[1].1, "An unknown program wants to control this app.");
    // at most two questions at once: a third connection is refused, not asked
    assert!(!k.agent_ask(9, Some("again.exe"), "App"));
    // Allow for the first, Deny (or Escape) for the second
    for ((request, _), button) in asked.iter().zip([0, 1]) {
        k.platform_event(PlatformEvent::DialogResult {
            request: *request,
            status: query_status::OK,
            button,
            paths: Vec::new(),
            core: true,
        });
    }
    assert_eq!(k.take_agent_answers(), [(7, true), (8, false)]);
    // an app dialog with the same request ID approves nothing
    assert!(k.agent_ask(10, Some("tool.exe"), "App"));
    let request = k
        .take_platform_ops()
        .into_iter()
        .find_map(|op| match op {
            WindowOp::Service(ServiceOp::MessageBox(request, ..)) => Some(request),
            _ => None,
        })
        .unwrap_or_default();
    k.platform_event(PlatformEvent::DialogResult {
        request,
        status: query_status::OK,
        button: 0,
        paths: Vec::new(),
        core: false,
    });
    assert!(k.take_agent_answers().is_empty());
    // a connection that went away while asked: its answer counts for nobody
    k.agent_closed(10);
    k.platform_event(PlatformEvent::DialogResult {
        request,
        status: query_status::OK,
        button: 0,
        paths: Vec::new(),
        core: true,
    });
    assert!(k.take_agent_answers().is_empty());
    // the questions are the core's: the app hears nothing of them (the app's own dialog
    // above did reach it)
    let mut out = vec![0u8; 1 << 16];
    let w = k.write_events(&mut out).unwrap();
    let (_, events) = decode(&out[..w.bytes]);
    let results = events
        .iter()
        .filter(|e| e.ty == event_type::DIALOG_RESULT)
        .count();
    assert_eq!(results, 1);
}

#[test]
fn monitors_wait_for_the_first_report_and_changes_are_reported() {
    use crate::platform::{PlatformEvent, monitors};
    let mut k = kernel();
    // the headless backend has not pumped yet: the query waits
    let mut b = Buf::new(1);
    b.rec(opcode::QUERY, 0, 0, query_kind::MONITORS, 7, [0; 4]);
    let waiting = run(&mut k, &b);
    assert!(!waiting.iter().any(|e| e.ty == event_type::QUERY_RESULT));
    k.platform_event(PlatformEvent::Monitors(monitors::headless()));
    let mut out = vec![0u8; 1 << 16];
    let written = k.write_events(&mut out).unwrap();
    let first = decode(&out[..written.bytes]).1;
    let answer: Vec<_> = first
        .iter()
        .filter(|e| e.ty == event_type::QUERY_RESULT)
        .map(|e| (e.a, e.b))
        .collect();
    assert_eq!(answer, [(enums::query_status::OK, 7)]);
    // the first report is no change; a second display is
    assert!(!first.iter().any(|e| e.ty == event_type::MONITORS_CHANGED));
    let mut two = monitors::headless();
    two.push(monitors::Monitor {
        id: 2,
        primary: false,
        ..two[0].clone()
    });
    k.platform_event(PlatformEvent::Monitors(two.clone()));
    k.platform_event(PlatformEvent::Monitors(two));
    let written = k.write_events(&mut out).unwrap();
    let changed = decode(&out[..written.bytes]).1;
    let count = changed
        .iter()
        .filter(|e| e.ty == event_type::MONITORS_CHANGED)
        .count();
    assert_eq!(count, 1);
}

/// Two displays of different scale: the second, 3840 x 2160 physical px at scale 2 right
/// of a full HD primary, covers 960..2880 logical px, so its rectangle overlaps the
/// primary's (spec 16: each display's bounds are its physical rectangle over its own scale).
fn mixed_scale_displays() -> Vec<crate::platform::monitors::Monitor> {
    let mut list = crate::platform::monitors::headless();
    list.push(crate::platform::monitors::Monitor {
        id: 2,
        bounds: [960.0, 0.0, 1920.0, 1080.0],
        work_area: [960.0, 0.0, 1920.0, 1040.0],
        scale: 2.0,
        primary: false,
        name: "Second".to_owned(),
        ..list[0].clone()
    });
    list
}

/// Shows window 1 and returns the geometry blob `window_geometry` gives for it after `report`.
fn geometry_after(k: &mut Kernel, report: &[crate::platform::PlatformEvent]) -> Vec<u8> {
    let mut b = Buf::new(1);
    b.flags = flags::QUIET;
    b.create(1, nt::WINDOW).rec(
        opcode::WINDOW_ACTION,
        0,
        1,
        enums::window_action::SHOW,
        0,
        [0; 4],
    );
    k.apply(&Batch::new(&b.bytes()).unwrap());
    let _ = k.take_platform_ops();
    for ev in report {
        k.platform_event(ev.clone());
    }
    let mut e = Event::new(event_type::QUERY_RESULT);
    k.window_geometry_query(1, &mut e);
    e.data.unwrap().bytes.to_vec()
}

/// The display ID in a geometry blob (spec 16, `SWG1` layout).
fn blob_display(blob: &[u8]) -> u32 {
    u32::from_le_bytes(blob[24..28].try_into().unwrap())
}

#[test]
fn window_geometry_names_the_display_the_platform_reports() {
    use crate::platform::PlatformEvent;
    // a window at 2120, 100 physical px on the second display is at 1060, 50 in its logical
    // px: inside the primary's rectangle too
    let moved = PlatformEvent::Moved(1, [1060.0, 50.0]);
    let mut k = kernel();
    k.platform_event(PlatformEvent::Monitors(mixed_scale_displays()));
    let blob = geometry_after(
        &mut k,
        &[moved.clone(), PlatformEvent::DisplayChanged(1, 2)],
    );
    assert_eq!(blob_display(&blob), 2);
    // without a report the position decides, the first display containing it
    let mut k = kernel();
    k.platform_event(PlatformEvent::Monitors(mixed_scale_displays()));
    assert_eq!(
        blob_display(&geometry_after(&mut k, std::slice::from_ref(&moved))),
        1
    );
    // a reported display that is no longer listed does not count
    let mut k = kernel();
    k.platform_event(PlatformEvent::Monitors(mixed_scale_displays()));
    let blob = geometry_after(&mut k, &[moved, PlatformEvent::DisplayChanged(1, 99)]);
    assert_eq!(blob_display(&blob), 1);
}

#[test]
fn window_geometry_keeps_the_display_of_the_normal_geometry() {
    use crate::platform::PlatformEvent;
    use enums::window_state;
    let mut k = kernel();
    k.platform_event(PlatformEvent::Monitors(mixed_scale_displays()));
    // normal on the first display, then maximized and moved onto the second
    let blob = geometry_after(
        &mut k,
        &[
            PlatformEvent::Moved(1, [100.0, 100.0]),
            PlatformEvent::DisplayChanged(1, 1),
            PlatformEvent::StateChanged(1, window_state::MAXIMIZED),
            PlatformEvent::DisplayChanged(1, 2),
        ],
    );
    assert_eq!(blob_display(&blob), 1);
    // normal again on the second display: no display change, but a normal move
    k.platform_event(PlatformEvent::StateChanged(1, window_state::NORMAL));
    k.platform_event(PlatformEvent::Moved(1, [1060.0, 50.0]));
    let mut e = Event::new(event_type::QUERY_RESULT);
    k.window_geometry_query(1, &mut e);
    assert_eq!(blob_display(&e.data.unwrap().bytes), 2);
}

#[test]
fn restored_geometry_names_its_display_until_the_platform_reports() {
    use crate::platform::PlatformEvent;
    let mut k = kernel();
    k.platform_event(PlatformEvent::Monitors(mixed_scale_displays()));
    // a blob for the first display, taken while the window was there
    let on_first = geometry_after(
        &mut k,
        &[
            PlatformEvent::Moved(1, [100.0, 100.0]),
            PlatformEvent::DisplayChanged(1, 1),
        ],
    );
    assert_eq!(blob_display(&on_first), 1);
    // reported on the second display, then closed
    k.platform_event(PlatformEvent::Moved(1, [1060.0, 50.0]));
    k.platform_event(PlatformEvent::DisplayChanged(1, 2));
    k.close_window(1);
    let mut b = Buf::new(2);
    b.flags = flags::QUIET;
    let [offset, len] = b.data(&on_first);
    b.rec(
        opcode::WINDOW_RESTORE_GEOMETRY,
        0,
        1,
        0,
        0,
        [offset, len, 0, 0],
    );
    k.apply(&Batch::new(&b.bytes()).unwrap());
    let mut query = Event::new(event_type::QUERY_RESULT);
    k.window_geometry_query(1, &mut query);
    assert_eq!(blob_display(&query.data.unwrap().bytes), 1);
}

#[test]
fn a_move_to_the_restored_position_keeps_the_restored_display() {
    use crate::platform::PlatformEvent;
    let mut first = kernel();
    first.platform_event(PlatformEvent::Monitors(mixed_scale_displays()));
    let on_first = geometry_after(
        &mut first,
        &[
            PlatformEvent::Moved(1, [100.0, 100.0]),
            PlatformEvent::DisplayChanged(1, 1),
        ],
    );
    // open on the second display, restored onto the first: the platform moves the
    // window before it reports the display change
    let mut k = kernel();
    k.platform_event(PlatformEvent::Monitors(mixed_scale_displays()));
    let on_second = geometry_after(
        &mut k,
        &[
            PlatformEvent::Moved(1, [1060.0, 50.0]),
            PlatformEvent::DisplayChanged(1, 2),
        ],
    );
    assert_eq!(blob_display(&on_second), 2);
    let mut b = Buf::new(2);
    b.flags = flags::QUIET;
    let [offset, len] = b.data(&on_first);
    b.rec(
        opcode::WINDOW_RESTORE_GEOMETRY,
        0,
        1,
        0,
        0,
        [offset, len, 0, 0],
    );
    k.apply(&Batch::new(&b.bytes()).unwrap());
    k.platform_event(PlatformEvent::Moved(1, [100.0, 100.0]));
    let mut query = Event::new(event_type::QUERY_RESULT);
    k.window_geometry_query(1, &mut query);
    assert_eq!(blob_display(&query.data.unwrap().bytes), 1);
}

#[test]
fn restored_positions_carry_the_target_display_scale() {
    use crate::platform::{PlatformEvent, WindowOp};
    let restore = |k: &mut Kernel, blob: &[u8]| {
        let mut b = Buf::new(2);
        b.flags = flags::QUIET;
        let [o, l] = b.data(blob);
        b.rec(opcode::WINDOW_RESTORE_GEOMETRY, 0, 1, 0, 0, [o, l, 0, 0]);
        k.apply(&Batch::new(&b.bytes()).unwrap());
        k.take_platform_ops()
            .into_iter()
            .find_map(|op| match op {
                WindowOp::Sync(1, spec, _) => Some((spec.position, spec.position_scale)),
                _ => None,
            })
            .unwrap()
    };
    let mut k = kernel();
    k.platform_event(PlatformEvent::Monitors(mixed_scale_displays()));
    let blob = geometry_after(
        &mut k,
        &[
            PlatformEvent::Moved(1, [1060.0, 50.0]),
            PlatformEvent::DisplayChanged(1, 2),
        ],
    );
    // back on the second display: its logical px times its scale 2
    let (position, scale) = restore(&mut k, &blob);
    assert_eq!(
        position.map(f32::to_bits),
        [1060.0f32, 50.0].map(f32::to_bits)
    );
    assert_eq!(scale, Some(2.0));
    // the second display is gone: on the primary at its scale 1, kept inside it
    k.platform_event(PlatformEvent::Monitors(
        crate::platform::monitors::headless(),
    ));
    let (position, scale) = restore(&mut k, &blob);
    assert!(position[0] + 800.0 <= 1920.0, "{position:?}");
    assert_eq!(scale, Some(1.0));
    // a window_position the app sets is in the window's own logical px
    let mut b = Buf::new(3);
    b.flags = flags::QUIET;
    b.set(
        1,
        prop::WINDOW_POSITION,
        0,
        [10.0f32.to_bits(), 20.0f32.to_bits(), 0, 0],
    );
    k.apply(&Batch::new(&b.bytes()).unwrap());
    let scales: Vec<_> = k
        .take_platform_ops()
        .into_iter()
        .filter_map(|op| match op {
            WindowOp::Sync(1, spec, _) => Some(spec.position_scale),
            _ => None,
        })
        .collect();
    assert_eq!(scales, [None]);
}

#[test]
fn monitors_are_unsupported_without_a_report() {
    use crate::platform::PlatformInfo;
    let mut k = Kernel::new(
        PlatformInfo {
            platform: enums::platform::WINDOWS,
            features: 0,
            monitors: false,
        },
        enums::renderer::SOFTWARE,
    );
    let mut b = Buf::new(1);
    b.rec(opcode::QUERY, 0, 0, query_kind::MONITORS, 3, [0; 4]);
    let events = run(&mut k, &b);
    let q = events
        .iter()
        .find(|e| e.ty == event_type::QUERY_RESULT)
        .unwrap();
    assert_eq!((q.a, q.b), (enums::query_status::UNSUPPORTED, 3));
}

/// The shell operations among the platform operations of `k` since the last look.
fn shell_ops(k: &mut Kernel) -> Vec<crate::platform::services::ServiceOp> {
    use crate::platform::services::ServiceOp;
    k.take_platform_ops()
        .into_iter()
        .filter_map(|op| match op {
            WindowOp::Service(
                s @ (ServiceOp::Tray(..)
                | ServiceOp::TrayRemove(_)
                | ServiceOp::Badge(..)
                | ServiceOp::RecentDocuments(_)),
            ) => Some(s),
            _ => None,
        })
        .collect()
}

#[test]
fn trays_reach_the_platform_when_they_change() {
    use crate::platform::services::ServiceOp;
    use enums::menu_item_kind;
    let mut k = kernel();
    let mut b = Buf::new(1);
    b.create(1, nt::TRAY)
        .set_text(1, prop::TRAY_TOOLTIP, "Strata")
        .create(2, nt::MENU)
        .create(3, nt::MENU_ITEM)
        .set_text(3, prop::ITEM_LABEL, "&Open")
        .create(4, nt::MENU_ITEM)
        .set(4, prop::ITEM_KIND, 0, [menu_item_kind::SEPARATOR, 0, 0, 0])
        .create(5, nt::MENU_ITEM)
        .set_text(5, prop::ITEM_LABEL, "Quit")
        .set(5, prop::ITEM_ENABLED, 0, [0, 0, 0, 0])
        .append(2, 3)
        .append(2, 4)
        .append(2, 5)
        .set(1, prop::TRAY_MENU, 0, [2, 0, 0, 0]);
    run(&mut k, &b);
    let ops = shell_ops(&mut k);
    let [ServiceOp::Tray(1, spec)] = ops.as_slice() else {
        panic!("one tray operation, got {ops:?}");
    };
    assert_eq!(spec.tooltip, "Strata");
    assert!(spec.visible && spec.icon.is_none());
    let items: Vec<(u32, &str, bool)> = spec
        .menu
        .iter()
        .map(|e| (e.item, e.label.as_str(), e.enabled))
        .collect();
    assert_eq!(
        items,
        [(3, "&Open", true), (4, "", true), (5, "Quit", false)]
    );
    // nothing changed: nothing goes out
    run(&mut k, &Buf::new(2));
    assert!(shell_ops(&mut k).is_empty());
    // a menu item's label is part of the tray
    let mut b = Buf::new(3);
    b.set_text(3, prop::ITEM_LABEL, "Show");
    run(&mut k, &b);
    assert!(matches!(
        shell_ops(&mut k).as_slice(),
        [ServiceOp::Tray(1, _)]
    ));
    // a click and a menu choice come back as events; a disabled entry stays silent
    k.platform_event(crate::platform::PlatformEvent::Tray {
        tray: 1,
        kind: enums::tray_event_kind::CONTEXT_CLICK,
        position: [10.0, 20.0],
    });
    k.platform_event(crate::platform::PlatformEvent::TrayMenu { tray: 1, item: 3 });
    k.platform_event(crate::platform::PlatformEvent::TrayMenu { tray: 1, item: 5 });
    let events = run(&mut k, &Buf::new(4));
    let seen: Vec<(u16, u32, u32)> = events
        .iter()
        .filter(|e| matches!(e.ty, event_type::TRAY_EVENT | event_type::MENU_ACTIVATED))
        .map(|e| (e.ty, e.node, e.a))
        .collect();
    assert_eq!(
        seen,
        [
            (
                event_type::TRAY_EVENT,
                1,
                enums::tray_event_kind::CONTEXT_CLICK
            ),
            (event_type::MENU_ACTIVATED, 3, 0),
        ]
    );
    // a destroyed tray goes away
    let mut b = Buf::new(5);
    b.rec(opcode::DESTROY, 0, 1, 0, 0, [0; 4]);
    run(&mut k, &b);
    assert!(matches!(
        shell_ops(&mut k).as_slice(),
        [ServiceOp::TrayRemove(1)]
    ));
}

#[test]
fn the_badge_and_recent_documents_reach_the_platform() {
    use crate::platform::services::ServiceOp;
    let mut k = kernel();
    let app = NodeId::APP.0;
    let mut b = Buf::new(1);
    b.set(app, prop::APP_BADGE_COUNT, 0, [5, 0, 0, 0]);
    run(&mut k, &b);
    assert!(matches!(
        shell_ops(&mut k).as_slice(),
        [ServiceOp::Badge(5, text)] if text.is_empty()
    ));
    // a text goes as it is: the platform shortens it
    let mut b = Buf::new(2);
    b.set_text(app, prop::APP_BADGE_TEXT, "new!");
    run(&mut k, &b);
    assert!(matches!(
        shell_ops(&mut k).as_slice(),
        [ServiceOp::Badge(5, text)] if text == "new!"
    ));
    // the same values again: nothing goes out
    let mut b = Buf::new(3);
    b.set_text(app, prop::APP_BADGE_TEXT, "new!");
    run(&mut k, &b);
    assert!(shell_ops(&mut k).is_empty());
    // recent documents: the first is the most recent; only absolute local paths, once each
    let path = |name: &str| {
        if cfg!(target_os = "windows") {
            format!(r"C:\docs\{name}")
        } else {
            format!("/docs/{name}")
        }
    };
    let (first, second, third) = (path("a.txt"), path("b.txt"), path("c.txt"));
    let set_recent = |kernel: &mut Kernel, batch: u32, list: &[&str]| {
        let list = formats::encode_string_list(list);
        let mut buf = Buf::new(batch);
        let [o, l] = buf.data(&list);
        buf.rec(
            opcode::SET_DATA,
            prop::APP_RECENT_DOCUMENTS,
            app,
            0,
            0,
            [o, l, 0, 0],
        );
        run(kernel, &buf);
        shell_ops(kernel)
    };
    let ops = set_recent(&mut k, 4, &[&first, "relative.txt", &second, &first]);
    // the oldest goes first, so the first ends up on top
    assert!(
        matches!(ops.as_slice(), [ServiceOp::RecentDocuments(p)] if *p == [second.clone(), first.clone()]),
        "{ops:?}"
    );
    // b is reopened: it moves to the front and goes out again; a stays where it was
    let ops = set_recent(&mut k, 5, &[&second, &first]);
    assert!(
        matches!(ops.as_slice(), [ServiceOp::RecentDocuments(p)] if *p == [second.clone()]),
        "{ops:?}"
    );
    // a new one in front
    let ops = set_recent(&mut k, 6, &[&third, &second, &first]);
    assert!(
        matches!(ops.as_slice(), [ServiceOp::RecentDocuments(p)] if *p == [third.clone()]),
        "{ops:?}"
    );
}

#[test]
fn tray_menus_carry_only_commands_back() {
    use crate::platform::PlatformEvent;
    use crate::platform::services::ServiceOp;
    use enums::menu_item_kind;
    let mut k = kernel();
    let mut b = Buf::new(1);
    // tray 1: menu 2 with a header 3, a command 4 and a submenu 5 -> menu 6 with command 7;
    // menu 8 belongs to no tray, with command 9
    b.create(1, nt::TRAY)
        .create(2, nt::MENU)
        .create(3, nt::MENU_ITEM)
        .set(3, prop::ITEM_KIND, 0, [menu_item_kind::HEADER, 0, 0, 0])
        .create(4, nt::MENU_ITEM)
        .create(5, nt::MENU_ITEM)
        .set(5, prop::ITEM_KIND, 0, [menu_item_kind::SUBMENU, 0, 0, 0])
        .set(5, prop::SUBMENU, 0, [6, 0, 0, 0])
        .create(6, nt::MENU)
        .create(7, nt::MENU_ITEM)
        .create(8, nt::MENU)
        .create(9, nt::MENU_ITEM)
        .append(2, 3)
        .append(2, 4)
        .append(2, 5)
        .append(6, 7)
        .append(8, 9)
        .set(1, prop::TRAY_MENU, 0, [2, 0, 0, 0]);
    run(&mut k, &b);
    let ops = shell_ops(&mut k);
    let [ServiceOp::Tray(1, spec)] = ops.as_slice() else {
        panic!("{ops:?}");
    };
    let sub: Vec<u32> = spec.menu[2].children.iter().map(|e| e.item).collect();
    assert_eq!(sub, [7]);
    for item in [3, 4, 5, 7, 9] {
        k.platform_event(PlatformEvent::TrayMenu { tray: 1, item });
    }
    // a menu choice for a tray that is gone, a click on a node that is no tray
    k.platform_event(PlatformEvent::TrayMenu { tray: 77, item: 4 });
    k.platform_event(PlatformEvent::Tray {
        tray: 4,
        kind: enums::tray_event_kind::CLICK,
        position: [0.0; 2],
    });
    let events = run(&mut k, &Buf::new(2));
    let chosen: Vec<u32> = events
        .iter()
        .filter(|e| e.ty == event_type::MENU_ACTIVATED)
        .map(|e| e.node)
        .collect();
    assert_eq!(chosen, [4, 7]);
    assert!(!events.iter().any(|e| e.ty == event_type::TRAY_EVENT));
    // tray_visible changes the tray; a rolled-back batch changes nothing
    let mut b = Buf::new(3);
    b.set(1, prop::TRAY_VISIBLE, 0, [0, 0, 0, 0]);
    run(&mut k, &b);
    assert!(matches!(
        shell_ops(&mut k).as_slice(),
        [ServiceOp::Tray(1, spec)] if !spec.visible
    ));
    let mut b = Buf::new(4);
    b.set_text(1, prop::TRAY_TOOLTIP, "rolled back")
        .create(20, nt::TRAY)
        .rec(opcode::DESTROY, 0, 999_999, 0, 0, [0; 4]);
    b.flags = flags::STRICT;
    k.apply(&Batch::new(&b.bytes()).unwrap());
    assert!(shell_ops(&mut k).is_empty());
}

#[test]
fn the_dock_menu_is_reported_as_not_offered() {
    use crate::platform::PlatformInfo;
    let mut k = Kernel::new(
        PlatformInfo {
            platform: enums::platform::WINDOWS,
            features: 0,
            monitors: false,
        },
        enums::renderer::SOFTWARE,
    );
    let mut b = Buf::new(1);
    b.create(5, nt::MENU)
        .set(NodeId::APP.0, prop::APP_DOCK_MENU, 0, [5, 0, 0, 0]);
    let events = run(&mut k, &b);
    assert_eq!(
        diag_codes(&events),
        [DiagnosticCode::UnsupportedOnPlatform as u32]
    );
    // once
    let mut b = Buf::new(2);
    b.set(NodeId::APP.0, prop::APP_DOCK_MENU, 0, [5, 0, 0, 0]);
    let events = run(&mut k, &b);
    assert!(diag_codes(&events).is_empty());
}

/// The `icon` of window 1 in every `Sync` that changes it, as (width, height) or `None`.
fn icon_syncs(k: &mut Kernel) -> Vec<Option<(u32, u32)>> {
    use crate::platform::{WindowOp, field};
    k.take_platform_ops()
        .into_iter()
        .filter_map(|op| match op {
            WindowOp::Sync(1, spec, fields) if fields & field::ICON != 0 => {
                Some(spec.icon.map(|i| (i.width, i.height)))
            }
            _ => None,
        })
        .collect()
}

/// Runs the load jobs of `k` on this thread, as the context's loader would.
fn finish_loads(k: &mut Kernel) {
    for job in k.take_load_jobs() {
        let resources::Source::Bytes(bytes) = &job.source else {
            panic!("bytes only");
        };
        k.finish_load(resources::LoadResult {
            id: job.id,
            generation: job.generation,
            result: crate::resource::decode(job.kind, bytes),
            read: None,
        });
    }
}

#[test]
fn window_icons_follow_their_image_resource() {
    use enums::{resource_kind, window_action};
    let mut k = kernel();
    let mut b = Buf::new(1);
    b.flags = flags::QUIET;
    let png = b.data(&crate::resource::tests_png());
    b.create(1, nt::WINDOW)
        .rec(
            opcode::RESOURCE_CREATE,
            0,
            10,
            resource_kind::IMAGE,
            0,
            [png[0], png[1], 0, 0],
        )
        .set(1, prop::ICON, 0, [10, 0, 0, 0])
        .rec(opcode::WINDOW_ACTION, 0, 1, window_action::SHOW, 0, [0; 4]);
    run(&mut k, &b);
    // the window is created before the image is ready: the default icon
    assert_eq!(icon_syncs(&mut k), [None]);
    // RESOURCE_READY: the icon goes out without a batch
    finish_loads(&mut k);
    assert_eq!(icon_syncs(&mut k), [Some((2, 1))]);
    // RESET: the default icon again
    let mut b = Buf::new(2);
    b.flags = flags::QUIET;
    b.rec(opcode::RESET, prop::ICON, 1, 0, u32::MAX, [0; 4]);
    run(&mut k, &b);
    assert_eq!(icon_syncs(&mut k), [None]);
    // set again: the ready image at once
    let mut b = Buf::new(3);
    b.flags = flags::QUIET;
    b.set(1, prop::ICON, 0, [10, 0, 0, 0]);
    run(&mut k, &b);
    assert_eq!(icon_syncs(&mut k), [Some((2, 1))]);
    // RESOURCE_DESTROY: as with resource 0 (spec 05.6 step 5)
    let mut b = Buf::new(4);
    b.flags = flags::QUIET;
    b.rec(opcode::RESOURCE_DESTROY, 0, 10, 0, 0, [0; 4]);
    run(&mut k, &b);
    assert_eq!(icon_syncs(&mut k), [None]);
    // an image written later shows from its first write
    let mut b = Buf::new(5);
    b.flags = flags::QUIET;
    b.rec(
        opcode::RESOURCE_CREATE,
        0,
        10,
        resource_kind::IMAGE,
        0,
        [0; 4],
    );
    // PixelWrite: image size, rectangle, stride, reserved, then one opaque pixel
    let mut write: Vec<u8> = [1u32, 1, 0, 0, 1, 1, 4, 0]
        .iter()
        .flat_map(|w| w.to_le_bytes())
        .collect();
    write.extend([1, 2, 3, 255]);
    let w = b.data(&write);
    b.rec(
        opcode::RESOURCE_WRITE,
        0,
        10,
        enums::pixel_format::RGBA8_SRGB,
        0,
        [w[0], w[1], 0, 0],
    );
    run(&mut k, &b);
    assert_eq!(icon_syncs(&mut k), [Some((1, 1))]);
}

#[test]
fn window_icons_of_another_kind_warn_and_show_the_default() {
    use enums::{resource_kind, severity, window_action};
    let warnings = |events: &[Ev]| -> Vec<(u32, u32, u32)> {
        events
            .iter()
            .filter(|e| e.ty == event_type::DIAGNOSTIC)
            .map(|e| (e.node, e.b, u32::from(e.sub)))
            .collect()
    };
    let mut k = kernel();
    let mut b = Buf::new(1);
    let font = b.data(b"not a font");
    b.create(1, nt::WINDOW)
        .rec(
            opcode::RESOURCE_CREATE,
            0,
            10,
            resource_kind::FONT,
            0,
            [font[0], font[1], 0, 0],
        )
        .set(1, prop::ICON, 0, [10, 0, 0, 0])
        .rec(opcode::WINDOW_ACTION, 0, 1, window_action::SHOW, 0, [0; 4]);
    let events = run(&mut k, &b);
    assert_eq!(
        warnings(&events),
        [(1, D::InvalidValue as u32, severity::WARNING)]
    );
    // a warning does not count as an error of the batch
    assert_eq!(
        events.last().map(|e| (e.ty, e.b)),
        Some((event_type::BATCH_APPLIED, 0))
    );
    assert_eq!(icon_syncs(&mut k), [None]);
    // a resource created after the icon names it is checked when it is created
    let mut b = Buf::new(2);
    let path = b.data(b"x.wgsl");
    b.set(1, prop::ICON, 0, [11, 0, 0, 0]).rec(
        opcode::RESOURCE_CREATE,
        0,
        11,
        resource_kind::SHADER,
        enums::resource_flags::DATA_IS_PATH,
        [path[0], path[1], 0, 0],
    );
    let events = run(&mut k, &b);
    assert_eq!(
        warnings(&events),
        [(1, D::InvalidValue as u32, severity::WARNING)]
    );
    // an unknown resource is no warning: it may still be created
    let mut b = Buf::new(3);
    b.set(1, prop::ICON, 0, [12, 0, 0, 0]);
    assert!(warnings(&run(&mut k, &b)).is_empty());
    // svg is an image kind (spec 05.6): no warning, on SET or when it is created
    let mut b = Buf::new(4);
    let svg = b.data(b"<svg xmlns='http://www.w3.org/2000/svg'/>");
    b.rec(
        opcode::RESOURCE_CREATE,
        0,
        13,
        resource_kind::SVG,
        0,
        [svg[0], svg[1], 0, 0],
    )
    .set(1, prop::ICON, 0, [13, 0, 0, 0])
    .set(1, prop::ICON, 0, [14, 0, 0, 0])
    .rec(
        opcode::RESOURCE_CREATE,
        0,
        14,
        resource_kind::SVG,
        0,
        [svg[0], svg[1], 0, 0],
    );
    assert!(warnings(&run(&mut k, &b)).is_empty());
}

#[test]
fn a_set_with_a_warning_lets_the_node_be_linted_again() {
    use enums::resource_kind;
    let mut k = kernel();
    let mut b = Buf::new(1);
    b.flags = flags::QUIET;
    let font = b.data(b"not a font");
    b.create(1, nt::WINDOW).rec(
        opcode::RESOURCE_CREATE,
        0,
        10,
        resource_kind::FONT,
        0,
        [font[0], font[1], 0, 0],
    );
    run(&mut k, &b);
    k.lints.mark_reported(1, 1);
    // the icon is stored despite its INVALID_VALUE warning: the window changed (spec 18.6)
    let mut b = Buf::new(2);
    b.set(1, prop::ICON, 0, [10, 0, 0, 0]);
    run(&mut k, &b);
    assert!(!k.lints.is_reported(1));
}
