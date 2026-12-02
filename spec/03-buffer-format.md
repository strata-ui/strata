# 03 Buffer format

Command buffers (app to core) and event buffers (core to app) share the same layout: a 32-byte header, a sequence of records of 32 bytes each, and a variable-length data area.

```
┌──────────────────────┐ offset 0
│ header (32 bytes)    │
├──────────────────────┤ offset 32
│ record 0 (32 B)      │
│ record 1 (32 B)      │
│ ...                  │
├──────────────────────┤ offset data_offset = 32 + 32 × record_count
│ data area            │
└──────────────────────┘ offset data_offset + data_length = total length
```

## 3.1 Header

| Offset | Type | Field | Rule |
| --- | --- | --- | --- |
| 0 | u8[4] | `magic` | `STRA` (53 54 52 41) for commands, `STRE` (53 54 52 45) for events |
| 4 | u16 | `format_version` | 1. Must match the format version of the core ([25](25-versioning.md)) |
| 6 | u16 | `flags` | see 3.2 |
| 8 | u32 | `record_count` | number of records |
| 12 | u32 | `data_offset` | MUST be `32 + 32 × record_count` |
| 16 | u32 | `data_length` | length of the data area in bytes, a multiple of 4 |
| 20 | u32 | `batch_id` | commands: freely chosen by the app, appears in `BATCH_APPLIED`, `DIAGNOSTIC`, `MARK_REACHED`. Events: running number of the event buffer |
| 24 | u32 | `reserved0` | MUST be 0 |
| 28 | u32 | `reserved1` | MUST be 0 |

The total length MUST be `data_offset + data_length`. Otherwise `strata_submit` returns `STRATA_E_MALFORMED_BUFFER`.

## 3.2 Flags

### Command buffers

| Bit | Name | Effect |
| --- | --- | --- |
| 0 | `STRICT` | All or nothing: an error in any command discards the whole batch (diagnostic `BATCH_REJECTED`). Without the flag, faulty commands are skipped. |
| 1 | `QUIET` | No `BATCH_APPLIED` event for this batch, unless there were errors. |
| 2 | `VALIDATE` | Additional checks and lint diagnostics for this batch only. |
| 3 to 15 | reserved | MUST be 0 |

### Event buffers

| Bit | Name | Meaning |
| --- | --- | --- |
| 0 | `MORE` | More events are waiting; the app SHOULD call `strata_frame(…, 0, …)` again immediately. |
| 1 | `DROPPED` | The internal event queue overflowed and events were lost. The app SHOULD re-synchronize its state with queries. |
| 2 to 15 | reserved | 0 |

## 3.3 Command record

| Offset | Type | Field | Meaning |
| --- | --- | --- | --- |
| 0 | u16 | `opcode` | command ([06](06-commands.md)) |
| 2 | u16 | `prop` | property ID if the command uses one, otherwise 0 |
| 4 | u32 | `node` | target node or 0 |
| 8 | u32 | `a` | argument A |
| 12 | u32 | `b` | argument B |
| 16 | u8[16] | `v` | value: read as `f32[4]`, `u32[4]`, `i32[4]` or `u64[2]` depending on command and type |

Unused fields MUST be 0. With `VALIDATE` the core MAY report warnings for non-zero values in unused fields.

## 3.4 Event record

| Offset | Type | Field | Meaning |
| --- | --- | --- | --- |
| 0 | u16 | `type` | event type ([08](08-events.md)) |
| 2 | u16 | `sub` | subtype (e.g. button, phase) |
| 4 | u32 | `node` | affected node or 0 |
| 8 | u32 | `a` | argument A |
| 12 | u32 | `b` | argument B |
| 16 | u8[16] | `v` | value |

Events with variable-length data put it into the data area of the event buffer. Unless the catalog says otherwise, the matching DataRef is in `v.u32[2]` (offset) and `v.u32[3]` (length); `v.u32[0..1]` then stay free for fixed values.

## 3.5 Data area

- Offsets in DataRefs are **relative to the start of the data area**, not to the start of the buffer.
- Every entry MUST start on a 4-byte boundary. Padding bytes SHOULD be 0.
- A DataRef with length 0 means "empty"; the offset is then ignored.
- Several records MAY refer to the same entry.
- References MUST NOT reach beyond `data_length` (diagnostic `DATA_OUT_OF_RANGE`).
- Texts are UTF-8 without a terminating zero byte. Invalid UTF-8 produces `INVALID_UTF8`.
- Nested structures (e.g. rich-text spans with font lists) also use offsets relative to the data area.

## 3.6 Processing by the core

1. Check the header (synchronously in `strata_submit`).
2. Copy the buffer and queue it.
3. In the frame: apply the records **in order**. Every command sees the effect of all previous commands of the same and earlier batches.
4. Faulty commands: without `STRICT`, skip them and produce `DIAGNOSTIC`; with `STRICT`, roll back all changes of the batch.
5. After the last command: `BATCH_APPLIED` (except with `QUIET` and no errors).

The parser MUST be total: no input buffer may lead to a crash, an endless loop or unbounded memory use ([26](26-security.md)).

## 3.7 Example

A window titled "Hello, Strata" with a text "Hello" at 24 px, then shown. Seven commands, 24 bytes of data, total length 280 bytes.

| No. | Command | Fields |
| --- | --- | --- |
| 0 | `CREATE` | node 1, a 1 (`window`) |
| 1 | `SET_DATA` | node 1, prop `0x0580` (`title`), v = DataRef(0, 13) |
| 2 | `CREATE` | node 2, a 3 (`text`) |
| 3 | `SET_DATA` | node 2, prop `0x0280` (`text`), v = DataRef(16, 5) |
| 4 | `SET` | node 2, prop `0x0283` (`font_size`), v.f32[0] = 24.0 |
| 5 | `APPEND` | node 1, a 2, b 0 |
| 6 | `WINDOW_ACTION` | node 1, a 0 (`show`) |

```
0000  53 54 52 41 01 00 00 00 07 00 00 00 00 01 00 00   header: "STRA", version 1, flags 0, 7 records, data_offset 0x100
0010  18 00 00 00 01 00 00 00 00 00 00 00 00 00 00 00           data_length 24, batch_id 1
0020  01 00 00 00 01 00 00 00 01 00 00 00 00 00 00 00   #0 CREATE node=1 a=1
0030  00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00
0040  11 00 80 05 01 00 00 00 00 00 00 00 00 00 00 00   #1 SET_DATA prop=0x0580 node=1
0050  00 00 00 00 0d 00 00 00 00 00 00 00 00 00 00 00      v = (offset 0, length 13)
0060  01 00 00 00 02 00 00 00 03 00 00 00 00 00 00 00   #2 CREATE node=2 a=3
0070  00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00
0080  11 00 80 02 02 00 00 00 00 00 00 00 00 00 00 00   #3 SET_DATA prop=0x0280 node=2
0090  10 00 00 00 05 00 00 00 00 00 00 00 00 00 00 00      v = (offset 16, length 5)
00a0  10 00 83 02 02 00 00 00 00 00 00 00 00 00 00 00   #4 SET prop=0x0283 node=2
00b0  00 00 c0 41 00 00 00 00 00 00 00 00 00 00 00 00      v.f32[0] = 24.0
00c0  03 00 00 00 01 00 00 00 02 00 00 00 00 00 00 00   #5 APPEND node=1 a=2 b=0
00d0  00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00
00e0  30 00 00 00 01 00 00 00 00 00 00 00 00 00 00 00   #6 WINDOW_ACTION node=1 a=0 (show)
00f0  00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00
0100  48 65 6c 6c 6f 2c 20 53 74 72 61 74 61 00 00 00   data: "Hello, Strata" + 3 padding bytes
0110  48 65 6c 6c 6f 00 00 00                           data: "Hello" + 3 padding bytes
```

This buffer is part of the conformance suite ([27](27-testing-tools.md)) as `conformance/writer/hello.json` (operations) and `conformance/writer/hello.bin` (expected bytes).
