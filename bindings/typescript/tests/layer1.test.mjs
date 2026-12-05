// Layer 1 beyond writer and reader (spec 23.3, 24.2, 25.4): typed events, IDs, queries as
// promises, diagnostics with schema names and the schema version check.
import assert from "node:assert/strict";
import { test } from "node:test";

import * as strata from "../dist/index.js";

function eventBuffer(...records) {
  const out = new Uint8Array(32 + 32 * records.length);
  const view = new DataView(out.buffer);
  out.set([0x53, 0x54, 0x52, 0x45]);
  view.setUint16(4, strata.FORMAT_VERSION, true);
  view.setUint32(8, records.length, true);
  view.setUint32(12, 32 + 32 * records.length, true);
  records.forEach(([type, sub, node, a, b, v], i) => {
    const at = 32 + 32 * i;
    view.setUint16(at, type, true);
    view.setUint16(at + 2, sub, true);
    view.setUint32(at + 4, node, true);
    view.setUint32(at + 8, a, true);
    view.setUint32(at + 12, b, true);
    v.forEach((word, j) => view.setUint32(at + 16 + 4 * j, word, true));
  });
  return out;
}

const answer = (request, status = strata.QueryStatus.Ok) =>
  strata.readEvents(
    eventBuffer([
      strata.EventType.QueryResult,
      strata.QueryKind.NodeState,
      0,
      status,
      request,
      [0, 0, 0, 0],
    ]),
  ).events[0];

test("events are typed by their type and keep the raw fields", () => {
  const { events } = strata.readEvents(
    eventBuffer(
      [strata.EventType.SelectionChanged, 0, 9, 2, 5, [0, 0, 0, 0]],
      [strata.EventType.Click, 1, 4, 2, 0, [0x3fc00000, 0x40000000, 0, 0]],
      [0x7ffe, 3, 1, 2, 3, [0, 0, 0, 0]],
    ),
  );
  assert.equal(events[0].type, "SelectionChanged");
  assert.deepEqual([events[0].start, events[0].end, events[0].a], [2, 5, 2]);
  assert.equal(events[1].clickCount, 2);
  assert.deepEqual([...events[1].local], [1.5, 2.0]);
  assert.equal(events[2].type, "Unknown");
  assert.equal(events[2].code, 0x7ffe);
});

test("a malformed string list is a read error of its field only", () => {
  // OPEN_URLS with a list that claims two entries but holds none
  const buffer = eventBuffer([strata.EventType.OpenUrls, 0, 0, 0, 0, [0, 0, 0, 4]]);
  const withData = new Uint8Array(buffer.length + 4);
  withData.set(buffer);
  const view = new DataView(withData.buffer);
  view.setUint32(16, 4, true);
  view.setUint32(buffer.length, 2, true);
  const [event] = strata.readEvents(withData).events;
  assert.equal(event.type, "OpenUrls");
  assert.throws(() => event.urls, strata.ReadError);
});

test("IDs are monotonic and reused only after the whole range", () => {
  const ids = new strata.IdAllocator();
  assert.deepEqual(
    [ids.allocate(), ids.allocate()],
    [strata.APP_ID_FIRST, strata.APP_ID_FIRST + 1],
  );
  const alive = new Set([2]);
  const small = new strata.IdAllocator(1, 3, (id) => alive.has(id));
  assert.deepEqual([small.allocate(), small.allocate(), small.allocate()], [1, 2, 3]);
  assert.equal(small.wrapped, true);
  // after the wrap, the ID still alive is skipped
  assert.deepEqual([small.allocate(), small.allocate()], [1, 3]);
  alive.add(1).add(3);
  assert.throws(() => small.allocate(), RangeError);
  assert.throws(() => new strata.IdAllocator(0, 5), RangeError);
});

test("queries resolve with the typed QUERY_RESULT of their request ID", async () => {
  const queries = new strata.Queries();
  const batch = new strata.Batch();
  const first = queries.ask(batch, strata.QueryKind.NodeState, 5);
  const second = queries.ask(batch, strata.QueryKind.NodeState, 6);
  assert.equal(queries.answer(answer(2)), true);
  assert.equal(queries.answer(answer(2)), false);
  assert.equal(queries.answer(answer(9)), false);
  const got = await second;
  assert.deepEqual([got.requestId, got.queryStatus], [2, strata.QueryStatus.Ok]);
  assert.equal(queries.answer(answer(1)), true);
  assert.equal((await first).requestId, 1);
  assert.equal(queries.pending, 0);
});

function diagnostic(severity, commandIndex, batchId, message) {
  const text = strata.encodeUtf8(message);
  const buffer = eventBuffer([
    strata.EventType.Diagnostic,
    severity,
    7,
    commandIndex,
    strata.Diagnostic.InvalidValue,
    [batchId, strata.Op.Set, 0, text.length],
  ]);
  const out = new Uint8Array(buffer.length + text.length);
  out.set(buffer);
  out.set(text, buffer.length);
  new DataView(out.buffer).setUint32(16, text.length, true);
  return strata.readEvents(out).events[0];
}

function recorder() {
  const lines = [];
  const log = (level) => (text) => lines.push([level, text]);
  return { lines, logger: { info: log("info"), warn: log("warn"), error: log("error") } };
}

test("diagnostics name command, node and property in debug mode", () => {
  const { lines, logger } = recorder();
  const diagnostics = new strata.Diagnostics(logger);
  const batch = new strata.Batch(12);
  batch.create(7, strata.NodeType.Box);
  batch.setOpacity(7, 0.5);
  assert.deepEqual(batch.commands(), [
    [strata.Op.Create, 0],
    [strata.Op.Set, strata.Prop.opacity],
  ]);
  diagnostics.sent(batch);
  assert.equal(diagnostics.handle(diagnostic(strata.Severity.Warning, 1, 12, "too big")), true);
  assert.equal(diagnostics.handle(answer(1)), false);
  assert.deepEqual(lines, [
    ["warn", "warning InvalidValue: command 1 Set of batch 12, node 7, property opacity: too big"],
  ]);
});

test("strict debug mode throws and release mode only logs", () => {
  const event = diagnostic(strata.Severity.Error, 0, 3, "");
  const strict = new strata.Diagnostics(recorder().logger, { strict: true });
  assert.throws(() => strict.handle(event), strata.DiagnosticError);
  const { lines, logger } = recorder();
  const release = new strata.Diagnostics(logger, { debug: false, strict: true });
  const batch = new strata.Batch(3);
  batch.setOpacity(7, 0.5);
  release.sent(batch);
  release.handle(event);
  // release mode remembers no batches, so no property name
  assert.deepEqual(lines, [["error", "error InvalidValue: command 0 Set of batch 3, node 7"]]);
});

test("schema versions must match before 1.0", () => {
  strata.checkSchemaVersion(strata.SCHEMA_VERSION, "strata-host");
  assert.throws(
    () => strata.checkSchemaVersion("1.0.0-draft.1", "strata-host"),
    (error) => error instanceof strata.VersionError && error.message.includes("spec 25.4"),
  );
});

test("a buffer of another format version is refused", () => {
  const buffer = eventBuffer();
  buffer[4] = 2;
  assert.throws(() => strata.readEvents(buffer), /format version 2/);
});
