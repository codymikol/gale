// The one shared token stylesheet (R-WEB-7, R-WEB-8). Every shadow root
// adopts it; see GaleElement in components/base.js.
//
// Colours are tokens set on the app root, <gale-app>, and inherited through
// every shadow boundary. Light is palette H ("ledger"), Dark is palette L
// ("dim"). <gale-app data-theme="light|dark"> forces one; without it (System)
// the palette follows prefers-color-scheme live, with no script involved.

const light = `
  --bg: #FCFCFD; --surface: #FFFFFF; --ink: #1C1F24; --muted: #71767E; --line: #E8EAED;
  --live: #2563EB; --attention: #D92D20; --queued: #12B76A; --waiting: #E8A317; --done: #B0B5BC;
  --log-bg: #F6F7F9; --log-ink: #2B2F36; --log-report: #7A4CC2; --log-pass: #2563EB;
  --sel: #F3F5F8; --cond-quiet: #9A6B00; --on-ink: #FFFFFF; --shadow: rgba(20, 30, 50, .18);
  color-scheme: light;
`;

const dark = `
  --bg: #22211F; --surface: #282725; --ink: #D9D6D0; --muted: #9A958C; --line: #383632;
  --live: #7AA2E3; --attention: #E9776B; --queued: #82C08F; --waiting: #D9AE5C; --done: #6B675F;
  --log-bg: #1D1C1A; --log-ink: #CFCBC3; --log-report: #C1A3E0; --log-pass: #8FB3E8;
  --sel: #32302C; --cond-quiet: #D9AE5C; --on-ink: #22211F; --shadow: rgba(0, 0, 0, .45);
  color-scheme: dark;
`;

const css = `
  :host(gale-app) {
    ${light}
    --font: "Geist", system-ui, sans-serif;
    --display: "Bricolage Grotesque", "Geist", sans-serif;
    --mono: ui-monospace, "JetBrains Mono", Menlo, monospace;
    background: var(--bg);
  }
  :host(gale-app[data-theme="dark"]) { ${dark} }
  @media (prefers-color-scheme: dark) {
    :host(gale-app:not([data-theme="light"])) { ${dark} }
  }

  :host {
    color: var(--ink);
    font: 14px/1.45 var(--font);
    font-variant-numeric: tabular-nums;
  }
  * { box-sizing: border-box; }
  [hidden] { display: none !important; }
  .display { font-family: var(--display); letter-spacing: -.03em; }
  .muted { color: var(--muted); }

  button {
    font: inherit; color: var(--ink); background: var(--surface);
    border: 1px solid var(--line); border-radius: 8px; padding: 6px 12px; cursor: pointer;
  }
  button:hover { border-color: var(--ink); }
  button:focus-visible { outline: 2px solid var(--live); outline-offset: 2px; }
  button.primary { background: var(--ink); color: var(--on-ink); border-color: var(--ink); }

  /* Status is the only colour: 8px dots, hollow for Queued and Blocked. */
  .mark { width: 8px; height: 8px; border-radius: 50%; background: var(--c); display: inline-block; }
  .mark.queued, .mark.blocked { background: none; box-shadow: inset 0 0 0 1.5px var(--c); }
  .mark.attention { --c: var(--attention); } .mark.running { --c: var(--live); }
  .mark.queued { --c: var(--queued); } .mark.blocked { --c: var(--waiting); } .mark.done { --c: var(--done); }
`;

export const tokens = new CSSStyleSheet();
tokens.replaceSync(css);
