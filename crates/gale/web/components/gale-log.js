import { GaleElement, sheet } from './base.js';
import { LogLines, SOURCES, atBottom, logStreams } from '../runs.js';

const esc = (s) => String(s ?? '').replace(/[&<>"']/g, (c) => `&#${c.charCodeAt(0)};`);

/**
 * A Run's live log (R-WEB-6): output, report and agent (Pass log) lines on
 * a quieter surface, each source in its own colour with its own toggle.
 * The view sticks to the bottom unless the Operator has scrolled up. It
 * uses the app's one log stream (NF-2), opened while connected.
 * Attributes: `run` (the Run's id); `pruned` when its logs were pruned.
 */
class GaleLog extends GaleElement {
  static styles = sheet(`
    :host { display: block; }
    .bar { display: flex; gap: 6px; align-items: center; margin-bottom: 8px; flex-wrap: wrap; }
    .bar button { font-size: 12px; padding: 2px 10px; border-radius: 999px; }
    .bar button[aria-pressed="false"] { opacity: .45; }
    .bar .state { margin-left: auto; color: var(--muted); font-size: 12px; }
    .dot { display: inline-block; width: 6px; height: 6px; border-radius: 50%; margin-right: 6px; vertical-align: middle; }
    .output .dot, .line.output { --c: var(--log-ink); }
    .report .dot, .line.report { --c: var(--log-report); }
    .pass .dot, .line.pass { --c: var(--log-pass); }
    .dot { background: var(--c); }
    pre {
      margin: 0; background: var(--log-bg); color: var(--log-ink); border-radius: 8px;
      padding: 10px 12px; height: 420px; overflow: auto;
      font: 12px/1.5 var(--mono); white-space: pre-wrap; word-break: break-word;
    }
    .line { display: block; color: var(--c); }
    .line.output.stderr { opacity: .8; }
    .tag { opacity: .6; margin-right: 8px; }
    .empty { color: var(--muted); }
  `);

  static observedAttributes = ['run', 'pruned'];

  #lines = new LogLines();
  #close = null;
  #stick = true;
  #state = '';

  attributeChangedCallback(_name, before, after) {
    if (!this.isConnected || before === after) return;
    this.#restart();
  }

  connectedCallback() {
    this.#restart();
    super.connectedCallback();
  }

  disconnectedCallback() {
    this.#stop();
    super.disconnectedCallback();
  }

  #stop() {
    this.#close?.();
    this.#close = null;
  }

  #restart() {
    this.#stop();
    this.#lines.clear();
    this.#stick = true;
    const run = this.getAttribute('run');
    if (!run || this.hasAttribute('pruned')) {
      this.#state = this.hasAttribute('pruned') ? 'pruned' : '';
      this.render();
      return;
    }
    this.#state = 'live';
    this.render();
    this.#close = logStreams.open(run, {
      line: (source, data) => {
        this.#lines.add(source, data);
        this.#schedule();
      },
      end: () => {
        this.#close = null;
        this.#state = 'ended';
        this.#paintState();
      },
    });
  }

  render() {
    if (this.#state === 'pruned') {
      this.shadowRoot.innerHTML = '<p class="empty">Logs pruned: this Run is older than the retention age.</p>';
      return;
    }
    const toggles = SOURCES.map(
      ([id, label]) =>
        `<button type="button" class="${id}" data-source="${id}" aria-pressed="${this.#lines.shown(id)}"><span class="dot"></span>${label}</button>`,
    ).join('');
    this.shadowRoot.innerHTML = `
      <div class="bar">${toggles}<span class="state"></span></div>
      <pre role="log" aria-live="off"></pre>`;
    for (const b of this.shadowRoot.querySelectorAll('[data-source]')) {
      b.addEventListener('click', () => {
        this.#lines.toggle(b.dataset.source);
        b.setAttribute('aria-pressed', String(this.#lines.shown(b.dataset.source)));
        this.#paint();
      });
    }
    const pre = this.shadowRoot.querySelector('pre');
    pre.addEventListener('scroll', () => {
      this.#stick = atBottom(pre);
    });
    this.#paint();
    this.#paintState();
  }

  #paintState() {
    const el = this.shadowRoot.querySelector('.state');
    if (el) el.textContent = this.#state === 'ended' ? 'Ended' : this.#state === 'live' ? 'Following' : '';
  }

  #painting = false;

  /** Paints once per frame however many lines arrived. */
  #schedule() {
    if (this.#painting) return;
    this.#painting = true;
    requestAnimationFrame(() => {
      this.#painting = false;
      this.#paint();
    });
  }

  #paint() {
    const pre = this.shadowRoot.querySelector('pre');
    if (!pre) return;
    const lines = this.#lines.visible();
    pre.innerHTML = lines.length
      ? lines
          .map(
            (l) =>
              `<span class="line ${l.source} ${esc(l.stream)}">${l.label ? `<span class="tag">${esc(l.label)}</span>` : ''}${esc(l.text)}</span>`,
          )
          .join('')
      : '<span class="empty">Nothing logged yet.</span>';
    if (this.#stick) pre.scrollTop = pre.scrollHeight;
  }
}

customElements.define('gale-log', GaleLog);
