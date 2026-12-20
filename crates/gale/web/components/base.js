import { tokens } from '../tokens.js';

/**
 * The base for every gale element: an open shadow root that adopts the
 * shared token sheet plus the element's own `static styles` sheet.
 *
 * Subclasses implement `render()` and, once the store exists, subscribe in
 * connectedCallback and unsubscribe in disconnectedCallback (R-WEB-8).
 */
export class GaleElement extends HTMLElement {
  /** @type {CSSStyleSheet | undefined} */
  static styles;

  constructor() {
    super();
    const root = this.attachShadow({ mode: 'open' });
    const own = this.constructor.styles;
    root.adoptedStyleSheets = own ? [tokens, own] : [tokens];
  }

  connectedCallback() {
    this.render();
  }

  render() {}
}

/** Builds a constructable stylesheet from CSS text. */
export function sheet(cssText) {
  const s = new CSSStyleSheet();
  s.replaceSync(cssText);
  return s;
}
