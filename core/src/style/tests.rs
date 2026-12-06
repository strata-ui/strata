use super::*;
use crate::nodes::NodeTable;
use crate::schema::enums::{state_mask as s, unit};
use crate::schema::{NodeId, NodeType, prop};

fn v(x: u32) -> Value {
    Value::Fixed([x, 0, 0, 0])
}

const HOVER: StateMask = StateMask(s::HOVER);
const PRESSED: StateMask = StateMask(s::PRESSED);

fn one_node() -> Slot {
    NodeTable::default()
        .create(NodeId(1), NodeType::Box)
        .unwrap()
}

#[test]
fn variant_selection_rule() {
    // spec 07.2: most bits win, ties go to the variant set last
    let mut st = Store::default();
    let n = one_node();
    let p = PropertyId(prop::OPACITY);
    st.set(n, p, StateMask::BASE, v(1));
    st.set(n, p, PRESSED, v(3));
    st.set(n, p, HOVER, v(2));
    assert_eq!(st.own(n, p, StateMask::BASE), Some(&v(1)));
    assert_eq!(st.own(n, p, HOVER), Some(&v(2)));
    assert_eq!(
        st.own(n, p, StateMask(s::HOVER | s::PRESSED)),
        Some(&v(2)),
        "tie: set last"
    );
    st.set(n, p, StateMask(s::HOVER | s::PRESSED), v(4));
    assert_eq!(
        st.own(n, p, StateMask(s::HOVER | s::PRESSED | s::FOCUS)),
        Some(&v(4))
    );
    st.set(n, p, PRESSED, v(5));
    assert_eq!(
        st.own(n, p, StateMask(s::HOVER | s::PRESSED)),
        Some(&v(4)),
        "more bits beat later"
    );
}

#[test]
fn inheritance_and_default() {
    let mut nodes = NodeTable::default();
    let parent = nodes.create(NodeId(1), NodeType::Window).unwrap();
    let child = nodes.create(NodeId(2), NodeType::Text).unwrap();
    nodes.append(parent, child, 0).unwrap();
    let mut st = Store::default();
    let font = PropertyInfo::get(prop::FONT_SIZE).unwrap();
    assert!(font.inherit);
    assert_eq!(
        st.resolve(child, font, |_| StateMask::BASE, |n| nodes.parent(n)),
        Resolved::Default(font.default)
    );
    st.set(parent, PropertyId(font.id), StateMask::BASE, v(7));
    assert_eq!(
        st.resolve(child, font, |_| StateMask::BASE, |n| nodes.parent(n)),
        Resolved::Set(&v(7))
    );
    let opacity = PropertyInfo::get(prop::OPACITY).unwrap();
    st.set(parent, PropertyId(opacity.id), StateMask::BASE, v(9));
    assert_eq!(
        st.resolve(child, opacity, |_| StateMask::BASE, |n| nodes.parent(n)),
        Resolved::Default(opacity.default),
        "not inheritable"
    );
}

#[test]
fn reset_scopes() {
    let n = one_node();
    let mut st = Store::default();
    let (a, b) = (PropertyId(prop::OPACITY), PropertyId(prop::Z_INDEX));
    for p in [a, b] {
        st.set(n, p, StateMask::BASE, v(1));
        st.set(n, p, HOVER, v(2));
    }
    st.reset(n, Some(a), Some(HOVER));
    assert_eq!(st.count(n), 3);
    st.reset(n, None, Some(StateMask::BASE));
    assert_eq!(st.count(n), 1);
    st.reset(n, None, None);
    assert_eq!(st.count(n), 0);
}

#[test]
fn value_validation() {
    let get = |id| PropertyInfo::get(id).unwrap();
    let f = f32::to_bits;
    assert_eq!(
        validate_fixed(get(prop::OPACITY), [f(f32::NAN), 0, 0, 0]),
        Err(ValueError::NotFinite)
    );
    let (c, _) = validate_fixed(
        get(prop::BACKGROUND_COLOR),
        [f(2.0), f(-1.0), f(0.5), f(1.0)],
    )
    .unwrap();
    assert_eq!(c, [f(1.0), f(0.0), f(0.5), f(1.0)]);
    assert_eq!(
        validate_fixed(get(prop::DISPLAY), [99, 0, 0, 0]),
        Err(ValueError::UnknownEnumValue)
    );
    assert_eq!(
        validate_fixed(get(prop::DISABLED), [2, 0, 0, 0]),
        Err(ValueError::NotBool)
    );
    assert_eq!(
        validate_fixed(get(prop::PADDING_TOP), [0, unit::AUTO, 0, 0]),
        Err(ValueError::UnitNotAllowed)
    );
    assert_eq!(
        validate_fixed(get(prop::WIDTH), [0, unit::FR, 0, 0]),
        Err(ValueError::UnitNotAllowed)
    );
    assert!(validate_fixed(get(prop::MAX_WIDTH), [0, unit::NONE, 0, 0]).is_ok());
    assert_eq!(
        validate_fixed(get(prop::TEXT), [0; 4]),
        Err(ValueError::WrongCommand)
    );
}

#[test]
fn shared_pool_keeps_values_apart_through_moves_and_compaction() {
    // nodes outgrow their room in turn, so values move and the pool compacts
    let mut nodes = NodeTable::default();
    let slots: Vec<Slot> = (1..=200)
        .map(|i| nodes.create(NodeId(i), NodeType::Box).unwrap())
        .collect();
    let props = [
        prop::OPACITY,
        prop::Z_INDEX,
        prop::WIDTH,
        prop::HEIGHT,
        prop::PADDING_TOP,
    ];
    let mut st = Store::default();
    for (k, p) in props.iter().enumerate() {
        for (n, slot) in slots.iter().enumerate() {
            let x = u32::try_from(n * 10 + k).unwrap();
            st.set(*slot, PropertyId(*p), StateMask::BASE, v(x));
            st.set(*slot, PropertyId(*p), HOVER, v(x + 1));
        }
    }
    // half of the nodes go away, the others get more values and move again
    for slot in slots.iter().step_by(2) {
        st.clear(*slot);
    }
    for slot in slots.iter().skip(1).step_by(2) {
        st.set(*slot, PropertyId(prop::MARGIN_TOP), StateMask::BASE, v(7));
        st.reset(*slot, Some(PropertyId(prop::WIDTH)), None);
    }
    assert!(
        st.holes < MIN_HOLES || st.holes * 2 <= st.pool.len(),
        "the pool is compacted"
    );
    for (n, slot) in slots.iter().enumerate() {
        if n % 2 == 0 {
            assert_eq!(st.count(*slot), 0);
            continue;
        }
        assert_eq!(st.count(*slot), 9);
        for (k, p) in props.iter().enumerate() {
            let x = u32::try_from(n * 10 + k).unwrap();
            let want = (*p != prop::WIDTH).then(|| v(x + 1));
            assert_eq!(st.own(*slot, PropertyId(*p), HOVER), want.as_ref());
        }
        assert_eq!(
            st.own(*slot, PropertyId(prop::MARGIN_TOP), StateMask::BASE),
            Some(&v(7))
        );
    }
}

#[test]
fn compaction_before_a_move_keeps_the_room_of_the_moving_node() {
    // review finding on !90: compacting after the move left the moving node without room
    for tail in [false, true] {
        let mut nodes = NodeTable::default();
        let mut st = Store::default();
        let props = [
            prop::OPACITY,
            prop::Z_INDEX,
            prop::WIDTH,
            prop::HEIGHT,
            prop::PADDING_TOP,
        ];
        let c = nodes.create(NodeId(1), NodeType::Box).unwrap();
        for (k, p) in props[..4].iter().enumerate() {
            st.set(
                c,
                PropertyId(*p),
                StateMask::BASE,
                v(u32::try_from(k).unwrap()),
            );
        }
        let gone: Vec<Slot> = (2..32)
            .map(|i| nodes.create(NodeId(i), NodeType::Box).unwrap())
            .collect();
        for slot in &gone {
            st.set(*slot, PropertyId(prop::OPACITY), StateMask::BASE, v(90));
            st.set(*slot, PropertyId(prop::Z_INDEX), StateMask::BASE, v(91));
        }
        let d = nodes.create(NodeId(40), NodeType::Box).unwrap();
        if tail {
            st.set(d, PropertyId(prop::OPACITY), StateMask::BASE, v(50));
            st.set(d, PropertyId(prop::Z_INDEX), StateMask::BASE, v(51));
        }
        for slot in &gone {
            st.clear(*slot);
        }
        assert!(st.holes < MIN_HOLES, "no compaction before the fifth SET");
        st.set(c, PropertyId(props[4]), StateMask::BASE, v(4));
        assert_eq!(st.count(c), 5);
        for (k, p) in props.iter().enumerate() {
            let want = v(u32::try_from(k).unwrap());
            assert_eq!(st.exact(c, PropertyId(*p), StateMask::BASE), Some(&want));
        }
        if tail {
            assert_eq!(st.count(d), 2);
            assert_eq!(
                st.exact(d, PropertyId(prop::OPACITY), StateMask::BASE),
                Some(&v(50))
            );
            assert_eq!(
                st.exact(d, PropertyId(prop::Z_INDEX), StateMask::BASE),
                Some(&v(51))
            );
            st.clear(c);
            assert_eq!(st.count(d), 2, "clearing one node leaves the other intact");
        }
        for slot in &gone {
            assert_eq!(st.count(*slot), 0);
        }
    }
}
