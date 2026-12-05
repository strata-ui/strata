// Layers 0 and 1 of the TypeScript binding against a real core in strata-host (spec 20.3):
// HELLO, a batch, its BATCH_APPLIED, a query answered by request ID. Runs when STRATA_HOST
// names a built strata-host.
import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import process from "node:process";
import { setTimeout } from "node:timers";
import { test } from "node:test";

import * as strata from "../dist/index.js";

const host = process.env.STRATA_HOST;

test("a batch and a query go through strata-host", { skip: !host }, async () => {
  const child = spawn(host, ["--listen", "stdio"], { stdio: ["pipe", "pipe", "inherit"] });
  const deframer = new strata.Deframer();
  const waiting = [];
  const inbox = [];
  child.stdout.on("data", (chunk) => {
    for (const message of deframer.push(new Uint8Array(chunk))) {
      const next = waiting.shift();
      if (next) {
        next(message);
      } else {
        inbox.push(message);
      }
    }
  });
  const receive = () =>
    inbox.length > 0
      ? Promise.resolve(inbox.shift())
      : new Promise((resolve) => {
          waiting.push(resolve);
        });
  const send = (kind, payload) => child.stdin.write(strata.frame(kind, payload));
  try {
    send(
      strata.MessageKind.Hello,
      strata.hello(
        { app_id: "dev.strata.tests.typescript", app_name: "TS test", flags: 2 },
        strata.SCHEMA_VERSION,
        strata.FORMAT_VERSION,
      ),
    );
    const ack = await receive();
    assert.equal(ack.kind, strata.MessageKind.HelloAck);
    const accepted = JSON.parse(strata.decodeUtf8(ack.payload));
    assert.equal(accepted.ok, true);
    // spec 25.4: before 1.0 host and binding speak exactly the same schema
    strata.checkSchemaVersion(accepted.schema_version, "strata-host");

    const queries = new strata.Queries();
    const batch = new strata.Batch(3);
    batch.create(1, strata.NodeType.Box);
    batch.setOpacity(1, 0.5);
    const state = queries.ask(batch, strata.QueryKind.NodeState, 1);
    send(strata.MessageKind.Commands, batch.finish());

    let applied = false;
    while (!applied || queries.pending > 0) {
      const message = await receive();
      if (message.kind !== strata.MessageKind.Events) {
        continue;
      }
      for (const event of strata.readEvents(message.payload).events) {
        if (queries.answer(event)) {
          continue;
        }
        if (event.type === "BatchApplied" && event.a === 3) {
          applied = true;
        }
      }
    }
    assert.equal((await state).queryStatus, strata.QueryStatus.Ok);
    send(strata.MessageKind.Close, strata.encodeUtf8("done"));
  } finally {
    child.stdin.end();
    await new Promise((resolve) => {
      child.on("exit", resolve);
      setTimeout(() => {
        child.kill();
      }, 5000);
    });
  }
});
