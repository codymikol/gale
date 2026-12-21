import { GaleElement, sheet } from './base.js';
import { getTheme, setTheme } from '../theme.js';
import { loadPrefs, savePrefs, permissionText, browserChanged } from '../notices.js';

const THEMES = [['light', 'Light'], ['dark', 'Dark'], ['system', 'System']];

/**
 * Settings → This browser (R-WEB-5): Light / Dark / System, the
 * notification permission button, and the Problems and Run endings
 * toggles. Only this browser stores them; Save changes is disabled until
 * something changes.
 */
class GaleBrowserSettings extends GaleElement {
  static styles = sheet(`
    :host { display: block; }
    form { display: grid; gap: 18px; }
    fieldset { border: 0; padding: 0; margin: 0; display: grid; gap: 6px; }
    legend { font-weight: 500; padding: 0; margin-bottom: 4px; }
    .row { display: flex; gap: 12px; align-items: center; flex-wrap: wrap; }
    label { display: inline-flex; gap: 6px; align-items: center; }
    .hint, .saved { color: var(--muted); font-size: 13px; }
    button[disabled] { opacity: .45; cursor: default; }
  `);

  #note = '';

  saved() {
    return { theme: getTheme(), ...loadPrefs() };
  }

  render() {
    const now = this.saved();
    const permission = globalThis.Notification?.permission ?? 'unsupported';
    this.shadowRoot.innerHTML = `<form>
      <fieldset><legend>Theme</legend><div class="row">${THEMES.map(([id, label]) =>
        `<label><input type="radio" name="theme" value="${id}"${now.theme === id ? ' checked' : ''}>${label}</label>`).join('')}
      </div></fieldset>
      <fieldset><legend>Notifications</legend>
        <div class="row"><button type="button" data-permission${permission === 'default' ? '' : ' disabled'}>Allow notifications</button>
          <span class="hint" data-permission-text>${permissionText(permission)}</span></div>
        <label><input type="checkbox" name="problems"${now.problems ? ' checked' : ''}>Problems: something needs you</label>
        <label><input type="checkbox" name="endings"${now.endings ? ' checked' : ''}>Run endings</label>
        <span class="hint">gale notifies only while one of its tabs is open.</span>
      </fieldset>
      <div class="row"><button class="primary" type="submit" disabled>Save changes</button>
        <span class="saved" role="status">${this.#note}</span></div>
    </form>`;
    const form = this.shadowRoot.querySelector('form');
    const save = form.querySelector('button[type=submit]');
    const typed = () => ({
      theme: form.querySelector('input[name=theme]:checked')?.value ?? now.theme,
      problems: form.elements.problems.checked,
      endings: form.elements.endings.checked,
    });
    form.addEventListener('change', () => {
      save.disabled = !browserChanged(this.saved(), typed());
      this.shadowRoot.querySelector('.saved').textContent = '';
    });
    form.addEventListener('submit', (e) => {
      e.preventDefault();
      const t = typed();
      setTheme(t.theme);
      savePrefs(t);
      this.#note = 'Saved in this browser.';
      this.render();
    });
    form.querySelector('[data-permission]').addEventListener('click', async () => {
      try {
        await globalThis.Notification?.requestPermission();
      } catch { /* the browser said no */ }
      this.#note = '';
      this.render();
    });
  }
}

customElements.define('gale-browser-settings', GaleBrowserSettings);
