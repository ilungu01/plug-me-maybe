// Critical alert card: shows one device's alert; snooze or dismiss it.
// The backend closes the card when the device recovers.
import { api, levelClass, onAlertUpdated } from './shared.js';

const $ = (/** @type {string} */ id) => /** @type {HTMLElement} */ (document.getElementById(id));

const card = $('card');
const title = $('card-title');
const message = $('card-message');
const fill = $('glyph-fill');
const buttons = /** @type {HTMLButtonElement[]} */ ([$('snooze'), $('dismiss')]);

/** Width of the glyph's fill at 100 % (body width minus the inset on both sides). */
const FILL_MAX = 21;

/** @type {string | null} */
let deviceId = null;

/** @param {import('./shared.js').AlertCard} alert */
function render(alert) {
  deviceId = alert.deviceId;
  card.className = `card ${levelClass(alert.level)}`;
  title.textContent = alert.title;
  title.title = alert.title; // full name on hover when it's cut off
  message.textContent = alert.message;
  const pct = Math.max(0, Math.min(100, alert.battery));
  fill.setAttribute('width', ((FILL_MAX * pct) / 100).toFixed(2));
}

/** @param {() => Promise<unknown>} action */
async function act(action) {
  buttons.forEach((b) => (b.disabled = true));
  try {
    await action(); // the window closes; nothing to do after this
  } catch {
    buttons.forEach((b) => (b.disabled = false));
  }
}

$('snooze').addEventListener('click', () => act(api.snooze));
$('dismiss').addEventListener('click', () => act(api.dismissAlert));

async function init() {
  await onAlertUpdated((alert) => {
    if (deviceId === null || alert.deviceId === deviceId) render(alert);
  });
  const alert = await api.getAlert();
  if (alert) render(alert);
  else await api.dismissAlert(); // the alert ended before the card loaded
}

init();
