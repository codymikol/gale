import { tokens } from '../tokens.js';
import { store } from '../store.js';

/**
 * The base for every gale element: an open shadow root that adopts the
 * shared token sheet plus the element's own `static styles` sheet.
 *
 * Subclasses implement `render()` and, to follow the state stream, a
 * `subscribe()` that calls `this.listen(kind, fn)`. Subscriptions are made
 * in connectedCallback and dropped in disconnectedCallback (R-WEB-8);
 * subclasses that override either must call `super`.
 */
export class GaleElement extends HTMLElement {
  /** @type {CSSStyleSheet | undefined} */
  static styles;

  #unsubscribe = [];

  constructor() {
    super();
    const root = this.attachShadow({ mode: 'open' });
    const own = this.constructor.styles;
    root.adoptedStyleSheets = own ? [tokens, own] : [tokens];
  }

  connectedCallback() {
    this.render();
    this.subscribe();
  }

  disconnectedCallback() {
    for (const off of this.#unsubscribe.splice(0)) off();
  }

  render() {}

  /** Override to call `listen()` for the kinds this element shows. */
  subscribe() {}

  /** Follows `kind` on the store until this element is disconnected. */
  listen(kind, fn) {
    this.#unsubscribe.push(store.subscribe(kind, fn));
  }
}

/** Builds a constructable stylesheet from CSS text. */
export function sheet(cssText) {
  const s = new CSSStyleSheet();
  s.replaceSync(cssText);
  return s;
}
