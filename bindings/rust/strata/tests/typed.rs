//! The typed parts of layer 1 (spec 23.3, 23.5): enums, flag sets, events and queries.

use std::future::Future;
use std::pin::pin;
use std::task::{Context, Poll, Waker};

use strata_binding::enums::{FlexDirection, NodeType, QueryKind, State};
use strata_binding::{Batch, Event, Queries, events, ids};

fn raw(ty: u16) -> Event {
    Event {
        ty,
        sub: 0,
        node: 0,
        a: 0,
        b: 0,
        v: [0; 4],
        data: None,
    }
}

#[test]
fn enums_carry_the_schema_numbers() {
    assert_eq!(
        FlexDirection::RowReverse.value(),
        ids::flex_direction::ROW_REVERSE
    );
    assert_eq!(u32::from(NodeType::Window), ids::node_type::WINDOW);
    for value in NodeType::ALL {
        assert_eq!(NodeType::from_value(value.value()), Some(value));
    }
    assert_eq!(NodeType::from_value(0), None);
    assert_eq!(FlexDirection::RowReverse.name(), "row_reverse");
}

#[test]
fn flag_sets_combine_and_read_back_totally() {
    let set = State::HOVER | State::FOCUS_VISIBLE;
    assert_eq!(set.bits(), ids::state::HOVER | ids::state::FOCUS_VISIBLE);
    assert!(set.contains(State::HOVER) && !set.contains(State::PRESSED));
    assert!(set.intersects(State::HOVER | State::PRESSED));
    let mut changed = set;
    changed.remove(State::HOVER);
    changed.insert(State::PRESSED);
    assert_eq!(changed, State::FOCUS_VISIBLE | State::PRESSED);
    assert_eq!(!State::ALL, State::empty());
    assert_eq!(State::from_bits(set.bits()), Some(set));
    assert_eq!(State::from_bits(1 << 31), None);
    assert!(State::from_bits_truncate(1 << 31).is_empty());
}

#[test]
fn events_are_typed_with_their_fields() {
    let mut text = raw(ids::event_type::TEXT_CHANGED);
    text.node = 4;
    text.data = Some(b"hi".to_vec());
    assert_eq!(
        events::Event::from_raw(&text),
        events::Event::TextChanged {
            node: 4,
            data: b"hi".to_vec()
        }
    );
    let unknown = raw(0x7FFF);
    assert_eq!(
        events::Event::from_raw(&unknown),
        events::Event::Unknown(unknown.clone())
    );
    assert_eq!(
        events::Event::from(&raw(ids::event_type::BLUR)).name(),
        Some("BLUR")
    );
}

#[test]
fn a_query_is_answered_by_its_result_only() {
    let queries = Queries::new();
    let mut batch = Batch::new(1, 0);
    let first = queries.query(&mut batch, QueryKind::NodeRect.value(), 5, [0; 4]);
    let second = queries.query(&mut batch, QueryKind::NodeRect.value(), 6, [0; 4]);
    assert_ne!(first.request(), second.request());
    assert_eq!(queries.pending(), 2);
    // the QUERY records carry kind and request ID
    let bytes = batch.finish();
    let record = &bytes[32..64];
    assert_eq!(u16::from_le_bytes([record[0], record[1]]), ids::op::QUERY);
    assert_eq!(record[8..12], QueryKind::NodeRect.value().to_le_bytes());
    assert_eq!(record[12..16], first.request().to_le_bytes());

    let mut future = pin!(second.clone());
    let mut cx = Context::from_waker(Waker::noop());
    assert!(future.as_mut().poll(&mut cx).is_pending());
    assert!(!queries.answer(&raw(ids::event_type::BATCH_APPLIED)));
    let mut answer = raw(ids::event_type::QUERY_RESULT);
    answer.b = second.request();
    answer.node = 6;
    assert!(queries.answer(&answer));
    // a second answer for the same request finds nothing open
    assert!(!queries.answer(&answer));
    assert_eq!(future.as_mut().poll(&mut cx), Poll::Ready(answer.clone()));
    assert_eq!(second.result(), Some(answer));
    assert_eq!(first.result(), None);
    assert_eq!(queries.pending(), 1);
    // a query whose batch was never submitted is given up
    assert!(queries.cancel(first.request()));
    assert!(!queries.cancel(first.request()));
    assert_eq!(queries.pending(), 0);
}
