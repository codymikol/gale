import { GaleElement } from './base.js';

/**
 * Capacity as a sentence with a hairline bar (R-WEB-1). Empty until the
 * status snapshot carries Capacity.
 */
class GaleCapacity extends GaleElement {}

customElements.define('gale-capacity', GaleCapacity);
