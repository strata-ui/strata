"""TypeScript layer 1 beyond writer and reader for strata-gen (spec 23.3, 24.2, 25.4).

Typed events (one interface per event type, named fields from `strata_gen_events`), ID
allocation, queries as promises, diagnostics with schema names and the schema version check.
Imported by tools/strata_gen_ts.py; kept apart so each backend file stays reviewable.
"""

from __future__ import annotations

from typing import TYPE_CHECKING

import strata_gen_events as events

if TYPE_CHECKING:
    import schema_tool


def _pascal(name: str) -> str:
    return "".join(part[:1].upper() + part[1:] for part in name.lower().split("_") if part)


def _camel(name: str) -> str:
    p = _pascal(name)
    return p[:1].lower() + p[1:]


def _doc(text: str) -> str:
    text = events.sentence(text.replace("*/", "* /")) or "Generated."
    return text[:1].upper() + text[1:]


def _field(f: events.Field) -> tuple[str, str]:
    """TypeScript type and expression of a named field, over the record `r`."""
    if f.kind == "int":
        return "number", f"r.v[{f.index}]" if f.source == "v" else f"r.{f.source}"
    if f.kind == "bits":
        return "number", f"(r.{f.source} >>> {f.shift}) & 0x{f.mask:x}"
    if f.kind == "u64":
        # microseconds stay exact in a number for 285 years
        return "number", "r.a + r.b * 0x100000000"
    if f.kind == "float":
        return "number", f"f32(r.v[{f.index}])"
    if f.kind == "floats":
        hint = "readonly [" + ", ".join(["number"] * f.count) + "]"
        words = ", ".join(f"f32(r.v[{f.index + i}])" for i in range(f.count))
        return hint, f"[{words}]"
    if f.kind == "text":
        return "string", "dataText(r)"
    # wrapped in a getter by ts_events: the list is decoded on access, so a malformed one costs
    # only this field and not the whole buffer (as in the Python binding)
    return "readonly string[]", "strings(r.data)"


def ts_events(schema: schema_tool.Schema) -> str:
    """One interface per event type, the union `Event` and `typed`, which builds them."""
    out: list[str] = []
    names: list[str] = []
    cases: list[str] = []
    for e in schema.entries("events"):
        name = _pascal(e.name)
        names.append(f"{name}Event")
        out.append(f"\n/** `{e.name}`: {_doc(e.fields.get('doc', ''))} */")
        out.append(f"export interface {name}Event extends EventRecord {{")
        out.append(f'  readonly type: "{name}";')
        values = [f'type: "{name}"', "...r"]
        for f in events.fields(e):
            hint, expr = _field(f)
            if f.kind == "strings":
                out.append(f"  /** {_doc(f.doc)} Decoded on access; malformed throws ReadError. */")
                values.append(f"get {_camel(f.name)}(): {hint} {{ return {expr}; }}")
            else:
                out.append(f"  /** {_doc(f.doc)} */")
                values.append(f"{_camel(f.name)}: {expr}")
            out.append(f"  readonly {_camel(f.name)}: {hint};")
        out.append("}")
        cases.append(f"    case 0x{e.id:04x}:\n      return {{ {', '.join(values)} }};")
    out.append("\n/** An event of a type this binding does not know (a newer core). */")
    out.append(
        'export interface UnknownEvent extends EventRecord {\n  readonly type: "Unknown";\n}'
    )
    out.append("\n/** A typed event: narrow it on `type` (spec 23.5). */")
    out.append("export type Event =\n  | " + "\n  | ".join([*names, "UnknownEvent"]) + ";")
    out.append(
        "\n/**\n * The typed event of a record.\n * @param r - The record.\n"
        " * @returns The event with its named fields.\n */\nfunction typed(r: EventRecord): Event {\n  switch (r.code) {"
    )
    out += cases
    out.append('    default:\n      return { type: "Unknown", ...r };\n  }\n}')
    return "\n".join(out) + "\n"


ALLOCATOR = """
/**
 * Layer 1 ID allocation (spec 05.2, 23.3): IDs count up through the app range of the schema.
 * An ID is used again only after the whole range has been handed out once (D-004), so a late
 * event never meets a new node; after that wrap `inUse` (when given) skips the IDs still
 * alive. A JavaScript realm runs one thread, so no lock is needed; share one allocator per
 * context, not one per worker.
 */

import { APP_ID_FIRST, APP_ID_LAST } from "./ids.js";

/** Hands out node or resource IDs in increasing order. */
export class IdAllocator {
  private readonly first: number;
  private readonly last: number;
  private readonly inUse: ((id: number) => boolean) | undefined;
  private next: number;
  private wrappedOnce = false;

  /**
   * @param first - The first ID of the range.
   * @param last - The last ID of the range.
   * @param inUse - Tells which IDs are still alive, consulted after the wrap.
   * @throws {RangeError} For an empty range or one outside u32.
   */
  constructor(first = APP_ID_FIRST, last = APP_ID_LAST, inUse?: (id: number) => boolean) {
    if (!Number.isInteger(first) || !Number.isInteger(last) || first <= 0 || first > last || last > 0xffffffff) {
      throw new RangeError(`invalid ID range ${String(first)}..${String(last)}`);
    }
    this.first = first;
    this.last = last;
    this.next = first;
    this.inUse = inUse;
  }

  /**
   * Whether the whole range was handed out once and IDs are used again.
   * @returns The flag.
   */
  get wrapped(): boolean {
    return this.wrappedOnce;
  }

  /**
   * The next ID.
   * @returns The ID.
   * @throws {RangeError} When every ID of the range is in use.
   */
  allocate(): number {
    for (let tries = this.last - this.first + 1; tries > 0; tries--) {
      const id = this.next;
      const reuse = this.wrappedOnce;
      if (id === this.last) {
        this.next = this.first;
        this.wrappedOnce = true;
      } else {
        this.next = id + 1;
      }
      if (!reuse || !this.inUse?.(id)) {
        return id;
      }
    }
    throw new RangeError("every ID of the range is in use");
  }
}
"""

QUERIES = """
/**
 * Layer 1 queries (spec 09, 23.3): `ask` writes `QUERY` and returns a promise the matching
 * `QUERY_RESULT` fulfills when the app hands its events to {@link Queries.answer}. Request
 * IDs count up from 1 and wrap after 2^32 - 1, skipping the IDs still waiting for an answer.
 */

import type { Event, QueryResultEvent } from "./reader.js";
import type { Batch, Vec4 } from "./writer.js";

/** Open queries by request ID. */
export class Queries {
  private next = 1;
  private readonly open = new Map<
    number,
    { resolve: (event: QueryResultEvent) => void; reject: (error: Error) => void }
  >();

  /**
   * Writes `QUERY` into `batch`; the app submits the batch.
   * @param batch - The batch the query goes into.
   * @param kind - The `QueryKind`.
   * @param node - The node asked about (0 for app-wide queries).
   * @param value - The arguments.
   * @returns The answer, once its `QUERY_RESULT` is handed to {@link Queries.answer}.
   * @throws {RangeError} When every request ID is waiting for an answer.
   */
  ask(batch: Batch, kind: number, node = 0, value: Vec4 = [0, 0, 0, 0]): Promise<QueryResultEvent> {
    if (this.open.size > 0xffffffff) {
      throw new RangeError("every request ID is waiting for an answer");
    }
    // after a wrap-around, IDs still waiting for their answer are skipped
    while (this.open.has(this.next)) {
      this.next = (this.next + 1) >>> 0;
    }
    const request = this.next;
    this.next = (this.next + 1) >>> 0;
    batch.query(node, kind, request, value);
    return new Promise((resolve, reject) => {
      this.open.set(request, { resolve, reject });
    });
  }

  /**
   * Fulfills the query an event answers.
   * @param event - An event of a frame.
   * @returns Whether the event was the answer to an open query (and is used up).
   */
  answer(event: Event): boolean {
    if (event.type !== "QueryResult") {
      return false;
    }
    const waiting = this.open.get(event.requestId);
    if (waiting === undefined) {
      return false;
    }
    this.open.delete(event.requestId);
    waiting.resolve(event);
    return true;
  }

  /**
   * Rejects every open query, e.g. when the connection ended.
   * @param error - The reason.
   */
  fail(error: Error): void {
    const waiting = [...this.open.values()];
    this.open.clear();
    for (const query of waiting) {
      query.reject(error);
    }
  }

  /**
   * The number of queries without an answer yet.
   * @returns The count.
   */
  get pending(): number {
    return this.open.size;
  }
}
"""

DIAGNOSTICS = """
/**
 * Layer 1 diagnostics (spec 24.2): `DIAGNOSTIC` events surfaced with schema names.
 *
 * In debug mode (the default) the batches sent are remembered ({@link Diagnostics.sent}, the
 * last `keep` of them), so a diagnostic names the command, the node and the property; `strict`
 * turns error diagnostics into {@link DiagnosticError}. In release mode (`debug: false`)
 * diagnostics are only logged, with what the event itself carries.
 */

import { Diagnostic, Op, PROPERTIES, Severity } from "./ids.js";
import type { DiagnosticEvent, Event } from "./reader.js";
import type { Batch } from "./writer.js";

/** Where diagnostics go, e.g. `console` on Node.js. */
export interface Logger {
  /** Logs an info diagnostic. */
  info(text: string): void;
  /** Logs a warning diagnostic. */
  warn(text: string): void;
  /** Logs an error diagnostic. */
  error(text: string): void;
}

/** Options of {@link Diagnostics}. */
export interface DiagnosticsOptions {
  /** Debug mode: remember batches to name command and property (default true). */
  readonly debug?: boolean;
  /** In debug mode, throw {@link DiagnosticError} for error diagnostics (default false). */
  readonly strict?: boolean;
  /** How many batches debug mode remembers (default 16). */
  readonly keep?: number;
}

/** An error diagnostic in strict debug mode. */
export class DiagnosticError extends Error {
  /** The `DIAGNOSTIC` event. */
  readonly event: DiagnosticEvent;

  /**
   * @param message - The diagnostic in words.
   * @param event - The event.
   */
  constructor(message: string, event: DiagnosticEvent) {
    super(message);
    this.name = "DiagnosticError";
    this.event = event;
  }
}

/**
 * The name of a value in a schema table.
 * @param table - The table, name to value.
 * @param value - The value.
 * @returns The name, or the value in hex.
 */
function nameOf(table: Readonly<Record<string, number>>, value: number): string {
  for (const [name, found] of Object.entries(table)) {
    if (found === value) {
      return name;
    }
  }
  return `0x${value.toString(16)}`;
}

/** Turns `DIAGNOSTIC` events into log lines (or exceptions). */
export class Diagnostics {
  /** Debug mode. */
  readonly debug: boolean;
  /** Strict debug mode. */
  readonly strict: boolean;
  private readonly logger: Logger;
  private readonly keep: number;
  private readonly batches = new Map<number, (readonly [number, number])[]>();

  /**
   * @param logger - Where diagnostics go (the binding logs nothing on its own).
   * @param options - Debug, strict and how many batches to remember.
   */
  constructor(logger: Logger, options: DiagnosticsOptions = {}) {
    this.logger = logger;
    this.debug = options.debug ?? true;
    this.strict = options.strict ?? false;
    this.keep = options.keep ?? 16;
  }

  /**
   * Remembers the commands of a batch before it is submitted (debug mode only).
   * @param batch - The batch.
   */
  sent(batch: Batch): void {
    if (!this.debug || this.keep <= 0) {
      return;
    }
    this.batches.delete(batch.batchId);
    this.batches.set(batch.batchId, batch.commands());
    for (const oldest of this.batches.keys()) {
      if (this.batches.size <= this.keep) {
        break;
      }
      this.batches.delete(oldest);
    }
  }

  /**
   * The diagnostic in words: severity, code, command, node, property and message.
   * @param event - The diagnostic.
   * @returns The text.
   */
  describe(event: DiagnosticEvent): string {
    const parts = [
      `${nameOf(Severity, event.severity).toLowerCase()} ${nameOf(Diagnostic, event.diagnosticCode)}: ` +
        `command ${String(event.commandIndex)} ${nameOf(Op, event.opcode)} of batch ${String(event.batchId)}`,
    ];
    if (event.node !== 0) {
      parts.push(`node ${String(event.node)}`);
    }
    const prop = this.batches.get(event.batchId)?.[event.commandIndex]?.[1] ?? 0;
    if (prop !== 0) {
      parts.push(`property ${PROPERTIES.get(prop)?.[0] ?? `0x${prop.toString(16)}`}`);
    }
    const text = parts.join(", ");
    return event.message === "" ? text : `${text}: ${event.message}`;
  }

  /**
   * Logs a diagnostic (or throws in strict debug mode).
   * @param event - Any event.
   * @returns Whether the event was a diagnostic.
   * @throws {DiagnosticError} For an error diagnostic in strict debug mode.
   */
  handle(event: Event): boolean {
    if (event.type !== "Diagnostic") {
      return false;
    }
    const text = this.describe(event);
    if (event.severity === Severity.Info) {
      this.logger.info(text);
    } else if (event.severity === Severity.Warning) {
      this.logger.warn(text);
    } else if (this.debug && this.strict) {
      throw new DiagnosticError(text, event);
    } else {
      this.logger.error(text);
    }
    return true;
  }
}
"""

VERSION = """
/** Version checks (spec 25.2, 25.4): core, host and binding must fit together. */

import { SCHEMA_VERSION } from "./ids.js";

/** Core or host and binding do not fit together. */
export class VersionError extends Error {
  /**
   * @param message - What does not fit.
   */
  constructor(message: string) {
    super(message);
    this.name = "VersionError";
  }
}

/**
 * Whether a version is a pre-release (before 1.0 or with a suffix).
 * @param version - The version.
 * @returns The flag.
 */
function prerelease(version: string): boolean {
  return version.includes("-") || version.startsWith("0.");
}

/**
 * Checks the schema version a core or `strata-host` reports (spec 25.4): before 1.0 both
 * sides need exactly the same schema version, from 1.0 on the same major version.
 * @param found - The version the other side reports.
 * @param where - Who reported it, for the message (e.g. `strata-host`).
 * @throws {VersionError} When the versions do not fit.
 */
export function checkSchemaVersion(found: string, where: string): void {
  if (found === SCHEMA_VERSION) {
    return;
  }
  const major = (version: string): string => version.split(".", 1)[0] ?? "";
  if (prerelease(SCHEMA_VERSION) || prerelease(found) || major(found) !== major(SCHEMA_VERSION)) {
    throw new VersionError(
      `${where} uses schema ${found}, this binding schema ${SCHEMA_VERSION}; before 1.0 core ` +
        "and binding need exactly the same schema version (spec 25.4)",
    );
  }
}
"""


def files(header: str) -> dict[str, str]:
    """The layer 1 files beyond writer and reader; `header` is the generated header."""
    return {
        "allocator.ts": header + ALLOCATOR,
        "queries.ts": header + QUERIES,
        "diagnostics.ts": header + DIAGNOSTICS,
        "version.ts": header + VERSION,
    }
