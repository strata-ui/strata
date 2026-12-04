/**
 * Queries with answer matching (spec 09, 23.3): `query` writes `QUERY` and returns a promise
 * the matching `QUERY_RESULT` fulfills when the app hands its events to {@link Queries.answer}.
 */

import type { Event } from "./generated/reader.js";
import type { Batch, Vec4 } from "./generated/writer.js";

/** Open queries by request ID. */
export class Queries {
  private next = 1;
  private readonly open = new Map<number, (event: Event) => void>();

  /**
   * Writes `QUERY` into `batch`; the app submits the batch.
   * @param batch - The batch the query goes into.
   * @param kind - The `QueryKind`.
   * @param node - The node asked about (0 for app-wide queries).
   * @param value - The arguments.
   * @returns The answer, once its `QUERY_RESULT` is handed to {@link Queries.answer}.
   */
  ask(batch: Batch, kind: number, node = 0, value: Vec4 = [0, 0, 0, 0]): Promise<Event> {
    const request = this.next;
    this.next = (this.next + 1) >>> 0;
    batch.query(node, kind, request, value);
    return new Promise((resolve) => {
      this.open.set(request, resolve);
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
    const resolve = this.open.get(event.b);
    if (resolve === undefined) {
      return false;
    }
    this.open.delete(event.b);
    resolve(event);
    return true;
  }

  /**
   * The number of queries without an answer yet.
   * @returns The count.
   */
  get pending(): number {
    return this.open.size;
  }
}
