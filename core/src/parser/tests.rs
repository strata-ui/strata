use super::*;

const HELLO: &[u8] = include_bytes!("../../../conformance/writer/hello.bin");

#[test]
fn hello_header_and_records() {
    let batch = Batch::new(HELLO).unwrap();
    let h = batch.header();
    assert_eq!(
        (h.flags, h.record_count, h.data_length, h.batch_id),
        (0, 7, 24, 1)
    );
    let records: Vec<Record> = batch.records().collect();
    assert_eq!(records.len(), 7);
    assert_eq!(records[1].prop, 0x0580);
    assert_eq!(batch.data(records[1].data_ref()).unwrap(), b"Hello, Strata");
    assert!((records[4].v_f32(0) - 24.0).abs() < f32::EPSILON);
}

#[test]
fn bad_magic_and_version() {
    let mut b = HELLO.to_vec();
    b[3] = b'E';
    assert_eq!(parse_header(&b), Err(HeaderError::BadMagic));
    assert_eq!(parse_header(b"ST"), Err(HeaderError::BadMagic));
    let mut b = HELLO.to_vec();
    b[4] = 2;
    assert_eq!(parse_header(&b), Err(HeaderError::UnsupportedVersion));
}

#[test]
fn inconsistent_lengths_are_malformed() {
    // spec 03.1: data_offset, data_length, alignment, reserved fields, reserved flags
    let cases: [(usize, u8); 5] = [(12, 0x20), (16, 0x14), (24, 1), (6, 0x10), (16, 0x19)];
    for (at, byte) in cases {
        let mut b = HELLO.to_vec();
        b[at] = byte;
        assert_eq!(parse_header(&b), Err(HeaderError::Malformed), "byte {at}");
    }
    assert_eq!(
        parse_header(&HELLO[..HELLO.len() - 4]),
        Err(HeaderError::Malformed)
    );
}

#[test]
fn data_refs_are_bounded_and_aligned() {
    let area = [0u8; 16];
    assert_eq!(
        resolve(
            &area,
            DataRef {
                offset: 12,
                length: 8
            }
        ),
        Err(DataError::OutOfRange)
    );
    assert_eq!(
        resolve(
            &area,
            DataRef {
                offset: 2,
                length: 2
            }
        ),
        Err(DataError::Malformed)
    );
    assert_eq!(
        resolve(
            &area,
            DataRef {
                offset: u32::MAX - 3,
                length: u32::MAX
            }
        ),
        Err(DataError::OutOfRange)
    );
    assert_eq!(
        resolve(
            &area,
            DataRef {
                offset: 99,
                length: 0
            }
        ),
        Ok(&[][..])
    );
    assert_eq!(utf8(&[0xFF]), Err(DataError::InvalidUtf8));
}

/// N6: random and mutated buffers never panic.
#[test]
fn random_input_is_total() {
    let mut seed = 0x1234_5678_u64;
    let mut next = move || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        usize::try_from(seed % 1_000_003).unwrap()
    };
    for _ in 0..20_000 {
        let mut b = HELLO.to_vec();
        for _ in 0..next() % 8 {
            let i = next() % b.len();
            b[i] = u8::try_from(next() % 256).unwrap();
        }
        let cut = next() % (b.len() + 1);
        if let Ok(batch) = Batch::new(&b[..cut]) {
            for r in batch.records() {
                let _ = batch.data(r.data_ref());
            }
        }
    }
}

/// Spec 24.1: a copy the allocator cannot give is `STRATA_E_OUT_OF_MEMORY`, never an abort.
#[test]
fn an_impossible_copy_is_out_of_memory() {
    assert_eq!(reserve(usize::MAX), Err(HeaderError::OutOfMemory));
    assert_eq!(reserve(16).map(|v| v.capacity() >= 16), Ok(true));
}
