/**
 * Queries with answer matching (spec 09, 23.3): `query` writes `QUERY` and returns a promise
 * the matching `QUERY_RESULT` fulfills when the app hands its events to {@link Queries.answer}.
 */

import type { Event } from "./generated/reader.js";
import type { Batch, Vec4 } from "./generated/writer.js";

/** Open queries by request ID. */
export class Queries {
  private next = 1;
  private readonly open = new Map<
    number,
    { resolve: (event: Event) => void; reject: (error: Error) => void }
  >();

  /**
   * Writes `QUERY` into `batch`; the app submits the batch.
   * @param batch - The batch the query goes into.
   * @param kind - The `QueryKind`.
   * @param node - The node asked about (0 for app-wide queries).
   * @param value - The arguments.
   * @returns The answer, once its `QUERY_RESULT` is handed to {@link Queries.answer}.
   */
  ask(batch: Batch, kind: number, node = 0, value: Vec4 = [0, 0, 0, 0]): Promise<Event> {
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
    const waiting = this.open.get(event.b);
    if (waiting === undefined) {
      return false;
    }
    this.open.delete(event.b);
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
