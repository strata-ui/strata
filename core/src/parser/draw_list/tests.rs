use super::*;

/// Little-endian words; floats are given by their bits.
fn words(ws: &[u32]) -> Vec<u8> {
    ws.iter().flat_map(|w| w.to_le_bytes()).collect()
}

fn f(v: f32) -> u32 {
    v.to_bits()
}

/// A one-entry solid `PaintList` (spec 04.4).
fn solid_paint() -> Vec<u8> {
    words(&[1, 0, 28, f(1.0), f(0.0), f(0.5), f(1.0), f(1.0)])
}

#[test]
fn commands_decode_in_order() {
    let list = words(&[
        op::BEGIN_PATH,
        op::MOVE_TO,
        f(1.0),
        f(2.0),
        op::LINE_TO,
        f(3.0),
        f(4.0),
        op::CLOSE,
        op::FILL,
        f(1.0),
        f(0.0),
        f(0.0),
        f(1.0),
        fill_rule::EVENODD,
    ]);
    let d = decode(&list, &[]);
    assert_eq!(d.problem(), None);
    assert_eq!(
        d.ops,
        [
            DrawOp::BeginPath,
            DrawOp::MoveTo([1.0, 2.0]),
            DrawOp::LineTo([3.0, 4.0]),
            DrawOp::Close,
            DrawOp::Fill {
                color: [1.0, 0.0, 0.0, 1.0],
                even_odd: true
            },
        ]
    );
}

#[test]
fn references_become_self_contained() {
    // area: the paint list at 0, "Hi" after it, then a family list
    let mut area = solid_paint();
    let text_at = u32::try_from(area.len()).unwrap();
    area.extend(b"Hi\0\0");
    let family_at = u32::try_from(area.len()).unwrap();
    let family = super::super::formats::encode_string_list(&["Noto Sans"]);
    let family_len = u32::try_from(family.len()).unwrap();
    area.extend(&family);
    let list = words(&[
        op::RECT,
        f(0.0),
        f(0.0),
        f(4.0),
        f(4.0),
        op::FILL_PAINT,
        0,
        32,
        fill_rule::NONZERO,
        op::TEXT,
        text_at,
        2,
        f(1.0),
        f(10.0),
        f(12.0),
        f(0.0),
        f(0.0),
        f(0.0),
        f(1.0),
        400,
        family_at,
        family_len,
    ]);
    let d = decode(&list, &area);
    assert_eq!(d.problem(), None);
    assert_eq!(d.ops.len(), 3);
    assert_eq!(
        d.ops[2],
        DrawOp::Text {
            text: "Hi".into(),
            origin: [1.0, 10.0],
            size: 12.0,
            color: [0.0, 0.0, 0.0, 1.0],
            weight: 400,
            families: vec!["Noto Sans".into()],
        }
    );
    let stored = encode(&d.ops).unwrap();
    let again = decode_stored(&stored);
    assert_eq!(again.problem(), None);
    assert_eq!(again.ops, d.ops);
    // the stored form encodes to itself
    assert_eq!(encode(&again.ops).unwrap(), stored);
}

#[test]
fn unknown_op_ends_the_list() {
    let list = words(&[op::BEGIN_PATH, 99, op::CLOSE]);
    let d = decode(&list, &[]);
    assert_eq!(d.ops, [DrawOp::BeginPath]);
    assert_eq!(
        d.end,
        Some(Problem {
            index: 1,
            op: 99,
            kind: ProblemKind::End(DataError::Malformed)
        })
    );
    // op 0 is no command either; only a stored list ends with it
    let d = decode(&words(&[op::END]), &[]);
    assert!(matches!(d.end, Some(p) if p.op == op::END));
    assert_eq!(
        decode_stored(&words(&[op::CLOSE, op::END, 7])).ops,
        [DrawOp::Close]
    );
}

#[test]
fn missing_arguments_end_the_list() {
    let d = decode(&words(&[op::CLOSE, op::MOVE_TO, f(1.0)]), &[]);
    assert_eq!(d.ops, [DrawOp::Close]);
    assert_eq!(
        d.end.map(|p| p.kind),
        Some(ProblemKind::End(DataError::Malformed))
    );
    // a length that is no multiple of 4
    let mut bytes = words(&[op::CLOSE]);
    bytes.push(1);
    assert!(decode(&bytes, &[]).end.is_some());
    // a reference outside the area
    let d = decode(&words(&[op::FILL_PAINT, 64, 28, 0]), &[0; 16]);
    assert_eq!(
        d.end.map(|p| p.kind),
        Some(ProblemKind::End(DataError::OutOfRange))
    );
}

#[test]
fn invalid_arguments_skip_the_command() {
    let list = words(&[
        // fill rule 7
        op::FILL,
        f(0.0),
        f(0.0),
        f(0.0),
        f(1.0),
        7,
        // NaN coordinate
        op::MOVE_TO,
        f(f32::NAN),
        f(0.0),
        // too large
        op::LINE_TO,
        f(2.0e6),
        f(0.0),
        // RESTORE without SAVE
        op::RESTORE,
        // a stroke cap that does not exist
        op::STROKE,
        f(0.0),
        f(0.0),
        f(0.0),
        f(1.0),
        f(1.0),
        9,
        0,
        f(4.0),
        // still drawn
        op::CLOSE,
    ]);
    let d = decode(&list, &[]);
    assert_eq!(d.ops, [DrawOp::Close]);
    assert_eq!(d.end, None);
    assert_eq!(
        d.skipped,
        Some(Problem {
            index: 0,
            op: op::FILL,
            kind: ProblemKind::Invalid
        })
    );
}

#[test]
fn fill_paint_needs_one_entry() {
    let mut two = solid_paint();
    two[0] = 2;
    two.extend_from_slice(&solid_paint()[4..]);
    let len = u32::try_from(two.len()).unwrap();
    let d = decode(&words(&[op::FILL_PAINT, 0, len, 0]), &two);
    assert!(d.ops.is_empty());
    assert_eq!(d.skipped.map(|p| p.kind), Some(ProblemKind::Invalid));
}

#[test]
fn tiny_numbers_become_zero_and_colors_clamp() {
    let d = decode(
        &words(&[
            op::MOVE_TO,
            f(1.0e-9),
            f(-3.0),
            op::FILL,
            f(2.0),
            f(-1.0),
            f(0.5),
            f(1.0),
            0,
        ]),
        &[],
    );
    assert_eq!(
        d.ops,
        [
            DrawOp::MoveTo([0.0, -3.0]),
            DrawOp::Fill {
                color: [1.0, 0.0, 0.5, 1.0],
                even_odd: false
            }
        ]
    );
}

#[test]
fn save_depth_and_clips_are_limited() {
    let deep = words(&vec![op::SAVE; MAX_SAVE_DEPTH + 1]);
    let d = decode(&deep, &[]);
    assert_eq!(d.ops.len(), MAX_SAVE_DEPTH);
    assert_eq!(
        d.end.map(|p| p.kind),
        Some(ProblemKind::End(DataError::Limit))
    );
    let mut clips = Vec::new();
    for _ in 0..=MAX_CLIPS {
        clips.extend([op::SAVE, op::CLIP, 0, op::RESTORE]);
    }
    // clips that end with their RESTORE do not add up
    assert_eq!(decode(&words(&clips), &[]).problem(), None);
    let many: Vec<u32> = (0..=MAX_CLIPS).flat_map(|_| [op::CLIP, 0]).collect();
    let d = decode(&words(&many), &[]);
    assert_eq!(d.ops.len(), MAX_CLIPS);
    assert_eq!(
        d.end.map(|p| p.kind),
        Some(ProblemKind::End(DataError::Limit))
    );
}

#[test]
fn painting_a_large_path_often_is_limited() {
    let mut list = Vec::new();
    for _ in 0..1000 {
        list.extend([op::RECT, f(0.0), f(0.0), f(1.0), f(1.0)]);
    }
    for _ in 0..1000 {
        list.extend([op::FILL, f(0.0), f(0.0), f(0.0), f(1.0), 0]);
    }
    let d = decode(&words(&list), &[]);
    assert_eq!(
        d.end.map(|p| p.kind),
        Some(ProblemKind::End(DataError::Limit))
    );
    assert!(d.ops.len() < 2000);
}

#[test]
fn validate_reports_the_end_only() {
    use crate::schema::DataFormat;
    let skipped = words(&[op::RESTORE]);
    assert_eq!(validate(DataFormat::DrawList, &skipped, &[]), Ok(()));
    let ended = words(&[42]);
    assert_eq!(
        validate(DataFormat::DrawList, &ended, &[]),
        Err(DataError::Malformed)
    );
}

#[test]
fn shared_paints_and_family_lists_count_their_bytes() {
    // rule N6: many commands that point at one large paint or family list would otherwise
    // copy it again and again
    let area = vec![0u8; 1 << 20];
    let len = u32::try_from(area.len()).unwrap();
    let paints: Vec<u32> = (0..8)
        .flat_map(|_| [op::FILL_PAINT, 0, len, fill_rule::NONZERO])
        .collect();
    let d = decode(&words(&paints), &area);
    assert_eq!(
        d.end.map(|p| (p.index, p.kind)),
        Some((3, ProblemKind::End(DataError::Limit)))
    );
    let name = "a".repeat(1 << 20);
    let area = super::super::formats::encode_string_list(&[name.as_str()]);
    let len = u32::try_from(area.len()).unwrap();
    let texts: Vec<u32> = (0..8)
        .flat_map(|_| {
            [
                op::TEXT,
                0,
                0,
                f(0.0),
                f(10.0),
                f(12.0),
                f(0.0),
                f(0.0),
                f(0.0),
                f(1.0),
                400,
                0,
                len,
            ]
        })
        .collect();
    let d = decode(&words(&texts), &area);
    assert_eq!(d.ops.len(), 3);
    assert_eq!(
        d.end.map(|p| (p.index, p.kind)),
        Some((3, ProblemKind::End(DataError::Limit)))
    );
}
