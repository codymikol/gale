/**
 * The client side of the state stream (R-API-1, R-WEB-8, ADR 0007).
 *
 * One `Store` EventTarget owns the app's only EventSource on `/api/events`
 * and a normalised cache of the latest snapshot of every resource. Each
 * snapshot is dispatched as a CustomEvent named after its kind (`run`,
 * `consumer`, `queue`, `forge`, `secrets`, `notices`, `status`) with the snapshot as
 * `detail`. A `reset` from the server empties the cache and is re-dispatched
 * as `reset`; fresh snapshots of everything follow it.
 *
 * The browser resumes the stream with `Last-Event-ID` by itself.
 *
 * Elements do not use this directly: GaleElement's `listen()` subscribes in
 * connectedCallback and unsubscribes in disconnectedCallback.
 */

/** The field that keys each kind's snapshots; other kinds are singletons. */
const KEYS = { run: 'id', consumer: 'name', queue: 'consumer', forge: 'name', secrets: 'scope' };

export const KINDS = ['run', 'consumer', 'queue', 'forge', 'secrets', 'notices', 'status'];

const keyOf = (kind, snapshot) => (KEYS[kind] ? String(snapshot[KEYS[kind]]) : '');

export class Store extends EventTarget {
  /** @type {Map<string, Map<string, object>>} kind -> key -> snapshot */
  #cache = new Map();
  #url;

  /** The EventSource, once something has subscribed. */
  source = null;

  constructor({ url = '/api/events' } = {}) {
    super();
    this.#url = url;
  }

  /** The latest snapshot of `kind` (with `key`, for keyed kinds). */
  get(kind, key = '') {
    return this.#cache.get(kind)?.get(String(key));
  }

  /** Every cached snapshot of `kind`. */
  all(kind) {
    return [...(this.#cache.get(kind)?.values() ?? [])];
  }

  /**
   * Calls `fn(snapshot)` for each cached snapshot of `kind` now and for each
   * one that arrives later. Returns the function that unsubscribes.
   */
  subscribe(kind, fn) {
    this.connect();
    const handler = (e) => fn(e.detail);
    this.addEventListener(kind, handler);
    for (const snapshot of this.all(kind)) fn(snapshot);
    return () => this.removeEventListener(kind, handler);
  }

  /** Opens the EventSource if it is not open yet. */
  connect() {
    if (this.source) return;
    const source = new EventSource(this.#url);
    for (const kind of KINDS) {
      source.addEventListener(kind, (m) => this.#apply(kind, JSON.parse(m.data)));
    }
    source.addEventListener('reset', () => {
      this.#cache.clear();
      this.dispatchEvent(new Event('reset'));
    });
    this.source = source;
  }

  #apply(kind, snapshot) {
    let byKey = this.#cache.get(kind);
    if (!byKey) this.#cache.set(kind, (byKey = new Map()));
    // A removed resource arrives as a tombstone: its key and `removed: true`.
    if (snapshot.removed) byKey.delete(keyOf(kind, snapshot));
    else byKey.set(keyOf(kind, snapshot), snapshot);
    this.dispatchEvent(new CustomEvent(kind, { detail: snapshot }));
  }
}

/** The app's one store. */
export const store = new Store();
