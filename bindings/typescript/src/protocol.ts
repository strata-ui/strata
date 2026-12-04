/**
 * The message framing of the socket transport (spec 20.3), independent of the runtime: a
 * Node, Deno or browser transport feeds bytes in and writes the frames it gets out.
 */

import { SCHEMA_HASH } from "./generated/ids.js";
import { encodeUtf8 } from "./utf8.js";

/** Message kinds of spec 20.3. */
export const MessageKind = {
  Hello: 1,
  HelloAck: 2,
  Commands: 3,
  Events: 4,
  Ping: 5,
  Pong: 6,
  Close: 7,
} as const;

/** A message kind. */
export type MessageKind = (typeof MessageKind)[keyof typeof MessageKind];

/** One message: its kind and payload. */
export interface Message {
  /** The kind (known kinds in {@link MessageKind}). */
  readonly kind: number;
  /** The payload. */
  readonly payload: Uint8Array;
}

/** The transport broke the framing of spec 20.3. */
export class FramingError extends Error {
  /**
   * @param message - What is wrong.
   */
  constructor(message: string) {
    super(message);
    this.name = "FramingError";
  }
}

/** The largest message the host accepts (strata-host: 256 MiB). */
export const MAX_MESSAGE = 256 * 1024 * 1024;

/**
 * Frames one message: `u32 length`, `u8 kind`, three reserved bytes, the payload.
 * @param kind - The message kind.
 * @param payload - The payload.
 * @returns The bytes to send.
 * @throws {FramingError} For a payload above {@link MAX_MESSAGE}.
 */
export function frame(kind: number, payload: Uint8Array = new Uint8Array(0)): Uint8Array {
  const length = payload.length + 4;
  if (length > MAX_MESSAGE) {
    throw new FramingError(`payload of ${String(payload.length)} bytes is too large`);
  }
  const out = new Uint8Array(4 + length);
  const view = new DataView(out.buffer);
  view.setUint32(0, length, true);
  out[4] = kind;
  out.set(payload, 8);
  return out;
}

/** Collects bytes as they arrive and yields whole messages. */
export class Deframer {
  private buffer = new Uint8Array(0);

  /**
   * Adds bytes and returns the messages they complete.
   * @param chunk - The bytes that arrived.
   * @returns The complete messages, in order.
   * @throws {FramingError} For a length outside 4 to {@link MAX_MESSAGE}.
   */
  push(chunk: Uint8Array): Message[] {
    const joined = new Uint8Array(this.buffer.length + chunk.length);
    joined.set(this.buffer);
    joined.set(chunk, this.buffer.length);
    const out: Message[] = [];
    let at = 0;
    while (joined.length - at >= 8) {
      const length = new DataView(joined.buffer, at, 4).getUint32(0, true);
      if (length < 4 || length > MAX_MESSAGE) {
        throw new FramingError(
          `message length ${String(length)} outside 4..${String(MAX_MESSAGE)}`,
        );
      }
      if (joined.length - at < 4 + length) {
        break;
      }
      out.push({ kind: joined[at + 4] ?? 0, payload: joined.slice(at + 8, at + 4 + length) });
      at += 4 + length;
    }
    this.buffer = joined.slice(at);
    return out;
  }
}

/** The `config` of HELLO (spec 20.3). */
export interface HelloConfig {
  /** Reverse-DNS application ID. */
  readonly app_id: string;
  /** Display name. */
  readonly app_name: string;
  /** `StrataInitFlags` (spec 02.1). */
  readonly flags: number;
}

/**
 * The payload of HELLO (spec 20.3).
 * @param config - The context configuration.
 * @param schemaVersion - The schema version this binding was generated from.
 * @param formatVersion - The buffer format version.
 * @param token - The token (required over TCP and WebSocket).
 * @returns The UTF-8 JSON payload.
 */
export function hello(
  config: HelloConfig,
  schemaVersion: string,
  formatVersion: number,
  token?: string,
): Uint8Array {
  const body = {
    protocol: 1,
    format_version: formatVersion,
    schema_version: schemaVersion,
    schema_hash: `fnv1a64:${SCHEMA_HASH.toString(16).padStart(16, "0")}`,
    token: token ?? null,
    client: "strata-typescript 0.1.0",
    config,
  };
  return encodeUtf8(JSON.stringify(body));
}
