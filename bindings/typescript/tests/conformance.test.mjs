// Conformance runner of the TypeScript binding (spec 27.1): `writer/` and `reader/`, the same
// vectors the Python and Rust bindings check. Runs on the compiled package (`npm run build`).
import assert from "node:assert/strict";
import { readFileSync, readdirSync } from "node:fs";
import { join } from "node:path";
import { Buffer } from "node:buffer";
import { test } from "node:test";
import { URL, fileURLToPath } from "node:url";

import * as strata from "../dist/index.js";

const ROOT = fileURLToPath(new URL("../../../conformance/", import.meta.url));
const BY_NAME = new Map([...strata.PROPERTIES].map(([id, [name, type]]) => [name, { id, type }]));

const pascal = (name) =>
  name
    .split("_")
    .filter((part) => part !== "")
    .map((part) => part[0].toUpperCase() + part.slice(1).toLowerCase())
    .join("");

const cases = (part) =>
  readdirSync(join(ROOT, part))
    .filter((file) => file.endsWith(".json"))
    .sort()
    .map((file) => JSON.parse(readFileSync(join(ROOT, part, file), "utf8")));

const state = (op) => (op.state ? strata.State[pascal(op.state)] : 0);

function set(batch, op) {
  const { type } = BY_NAME.get(op.prop);
  const setter = batch[`set${pascal(op.prop)}`].bind(batch);
  const value = op.value;
  if (type === "length") {
    const length = typeof value === "object" ? value : { value };
    setter(op.node, length.value, strata.Unit[pascal(length.unit ?? "px")], state(op));
  } else if (type.startsWith("enum:")) {
    setter(op.node, strata[type.slice(5)][pascal(value)], state(op));
  } else {
    setter(op.node, value, state(op));
  }
}

function setBulk(batch, op) {
  const { id, type } = BY_NAME.get(op.prop);
  const nodes = Uint32Array.from(op.entries.map((e) => e[0]));
  if (type === "f32") {
    batch.setBulkF32(id, nodes, Float32Array.from(op.entries.map((e) => e[1])), state(op));
  } else {
    batch.setBulkF32x4(id, nodes, Float32Array.from(op.entries.flatMap((e) => e[1])), state(op));
  }
}

function write(c) {
  const batch = new strata.Batch(c.batch_id ?? 0, c.flags ?? 0);
  for (const op of c.ops) {
    switch (op.op) {
      case "CREATE":
        batch.create(op.node, strata.NodeType[pascal(op.type)]);
        break;
      case "APPEND":
        batch.append(op.node, op.child, op.slot ?? 0);
        break;
      case "SET":
      case "SET_DATA":
        set(batch, op);
        break;
      case "SET_BULK":
        setBulk(batch, op);
        break;
      case "WINDOW_ACTION":
        batch.windowAction(op.node, strata.WindowAction[pascal(op.action)]);
        break;
      default:
        throw new Error(`runner does not know ${op.op}`);
    }
  }
  return batch.finish();
}

const hex = (bytes) => Buffer.from(bytes).toString("hex");

test("the writer produces exactly the expected bytes", () => {
  const all = cases("writer");
  assert.ok(all.length > 0);
  for (const c of all) {
    // the TypeScript layer 1 has no sub-format encoders yet (docs/implementation-status.md)
    if (c.requires) {
      continue;
    }
    const name = c.id.replace("writer/", "");
    assert.equal(hex(write(c)), hex(readFileSync(join(ROOT, "writer", `${name}.bin`))), c.id);
  }
});

test("the reader decodes the expected events", () => {
  const all = cases("reader").filter((c) => c.buffer);
  assert.ok(all.length > 0);
  for (const c of all) {
    const { flags, events } = strata.readEvents(
      new Uint8Array(readFileSync(join(ROOT, "reader", c.buffer))),
    );
    assert.equal(flags, c.flags, c.id);
    assert.equal(events.length, c.events.length, c.id);
    events.forEach((got, i) => {
      const want = c.events[i];
      assert.equal(got.type, pascal(want.type), c.id);
      assert.deepEqual([got.sub, got.node, got.a, got.b], [want.sub, want.node, want.a, want.b]);
      assert.deepEqual([...got.v], want.v, c.id);
      assert.equal(got.data === undefined ? null : hex(got.data), want.data, c.id);
      // spec 23.3, 23.5: typed events carry their named fields in camelCase
      for (const [field, value] of Object.entries(want.fields ?? {})) {
        const name = field.replace(/_([a-z0-9])/g, (_, ch) => ch.toUpperCase());
        const found = Array.isArray(got[name]) ? [...got[name]] : got[name];
        assert.deepEqual(found, value, `${c.id}: ${name}`);
      }
      // a malformed payload fails only its own field, never the buffer
      for (const field of want.rejected_fields ?? []) {
        const name = field.replace(/_([a-z0-9])/g, (_, ch) => ch.toUpperCase());
        assert.throws(() => got[name], strata.ReadError, `${c.id}: ${name}`);
      }
    });
  }
});

test("malformed buffers are errors", () => {
  assert.throws(
    () => strata.readEvents(new Uint8Array([0x53, 0x54, 0x52, 0x45])),
    strata.ReadError,
  );
  for (const c of cases("reader")) {
    for (const name of c.rejected ?? []) {
      const bytes = new Uint8Array(readFileSync(join(ROOT, "reader", name)));
      assert.throws(() => strata.readEvents(bytes), strata.ReadError, name);
    }
  }
});

test("bulk helpers check type and lengths", () => {
  const batch = new strata.Batch();
  const opacity = strata.Prop.opacity;
  const color = strata.Prop.backgroundColor;
  assert.throws(() => batch.setBulkF32(opacity, Uint32Array.of(1, 2), Float32Array.of(0.5)));
  assert.throws(() => batch.setBulkF32(color, Uint32Array.of(1), Float32Array.of(0.5)));
  assert.throws(() => batch.setBulkF32x4(opacity, Uint32Array.of(1), new Float32Array(4)));
});
