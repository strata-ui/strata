// Framing (spec 20.3), query matching (spec 09) and UTF-8 of the TypeScript binding.
import assert from "node:assert/strict";
import { Buffer } from "node:buffer";
import { test } from "node:test";

import * as strata from "../dist/index.js";

test("frames survive arbitrary splits and bad lengths are refused", () => {
  const bytes = new Uint8Array([
    ...strata.frame(strata.MessageKind.Ping),
    ...strata.frame(strata.MessageKind.Commands, Uint8Array.of(1, 2, 3)),
  ]);
  for (let split = 0; split <= bytes.length; split++) {
    const deframer = new strata.Deframer();
    const got = [
      ...deframer.push(bytes.subarray(0, split)),
      ...deframer.push(bytes.subarray(split)),
    ];
    assert.deepEqual(
      got.map((m) => [m.kind, [...m.payload]]),
      [
        [strata.MessageKind.Ping, []],
        [strata.MessageKind.Commands, [1, 2, 3]],
      ],
    );
  }
  assert.throws(() => new strata.Deframer().push(Uint8Array.of(3, 0, 0, 0, 1, 0, 0, 0)));
  const hello = JSON.parse(
    strata.decodeUtf8(
      strata.hello({ app_id: "a.b", app_name: "A", flags: 2 }, strata.SCHEMA_VERSION, 1, "t"),
    ),
  );
  assert.equal(hello.protocol, 1);
  assert.equal(hello.config.app_id, "a.b");
});

test("queries are answered by their request ID only", async () => {
  const queries = new strata.Queries();
  const batch = new strata.Batch();
  const first = queries.ask(batch, strata.QueryKind.NodeRect, 5);
  const second = queries.ask(batch, strata.QueryKind.NodeState, 6);
  assert.equal(batch.count, 2);
  const answer = (request) => ({
    type: "QueryResult",
    code: strata.EventType.QueryResult,
    sub: 0,
    node: 0,
    a: 0,
    b: request,
    v: [0, 0, 0, 0],
    data: undefined,
  });
  assert.equal(queries.answer(answer(2)), true);
  assert.equal(queries.answer(answer(2)), false);
  assert.equal((await second).b, 2);
  assert.equal(queries.pending, 1);
  assert.equal(queries.answer({ ...answer(1), type: "BatchApplied" }), false);
  assert.equal(queries.answer(answer(1)), true);
  assert.equal((await first).b, 1);
});

test("UTF-8 round trips and replaces what is malformed", () => {
  for (const text of ["", "abc", "äöü", "日本語", "😀 a \u{10ffff}"]) {
    const bytes = strata.encodeUtf8(text);
    assert.deepEqual([...bytes], [...Buffer.from(text, "utf8")], text);
    assert.equal(strata.decodeUtf8(bytes), text);
  }
  assert.equal(strata.encodeUtf8("\ud800").length, 3);
  assert.equal(strata.decodeUtf8(Uint8Array.of(0xc0, 0x80)), "��");
  assert.equal(strata.decodeUtf8(Uint8Array.of(0xe2, 0x82)), "��");
  assert.equal(strata.decodeUtf8(Uint8Array.of(0xed, 0xa0, 0x80)), "���");
});
