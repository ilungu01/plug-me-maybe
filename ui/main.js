// Main window: device list, status, settings form.
import {
  LIMITS,
  api,
  coarseLabel,
  detailLine,
  formatPercent,
  kindsText,
  levelClass,
  levelLabel,
  onDevicesUpdated,
} from './shared.js';

const $ = (/** @type {string} */ id) => /** @type {HTMLElement} */ (document.getElementById(id));

const els = {
  status: $('status'),
  refresh: /** @type {HTMLButtonElement} */ ($('refresh')),
  error: $('error'),
  devices: $('devices'),
  empty: $('empty'),
  form: /** @type {HTMLFormElement} */ ($('settings')),
  settingsError: $('settings-error'),
  settingsSaved: $('settings-saved'),
  macosOnly: $('macos-only'),
  rowTemplate: /** @type {HTMLTemplateElement} */ ($('device-row')),
};

// ---- devices ----

/** @param {import('./shared.js').Snapshot} snapshot */
function render(snapshot) {
  renderStatus(snapshot);
  renderDevices(snapshot);
}

/** @param {import('./shared.js').Snapshot} s */
function renderStatus(s) {
  let text;
  if (!s.hasRead) text = 'Checking devices…';
  else if (s.problems.length > 0 && s.devices.length === 0) text = 'Couldn’t read devices';
  else text = s.devices.length === 1 ? '1 device' : `${s.devices.length} devices`;
  if (s.paused) text += ' · alerts paused';
  if (s.demo) text += ' · demo mode';
  // A live region: only touch it when the text changes, so it isn't re-announced.
  if (els.status.textContent !== text) els.status.textContent = text;

  // A failing source doesn't hide the devices of the others: its problem is listed here.
  els.error.hidden = s.problems.length === 0;
  els.error.textContent = s.problems.map((problem) => problem.message).join('\n');
}

/** @param {import('./shared.js').Snapshot} s */
function renderDevices(s) {
  const rows = s.devices.map((device) => {
    const row = /** @type {HTMLLIElement} */ (
      /** @type {DocumentFragment} */ (els.rowTemplate.content.cloneNode(true)).firstElementChild
    );
    row.classList.add(levelClass(device.level));
    // Behind a receiver: indented under it.
    row.classList.toggle('child', device.depth > 0);
    const name = /** @type {HTMLElement} */ (row.querySelector('.name'));
    const kinds = kindsText(device);
    name.textContent = kinds ? `${device.name} (${kinds})` : device.name;
    name.title = name.textContent; // the full name on hover when it's cut off

    // A level reported only as a word shows the word, with no % and no bar.
    const label = device.coarse ? coarseLabel(device.coarse) : levelLabel(device.level);
    const tag = /** @type {HTMLElement} */ (row.querySelector('.tag'));
    tag.textContent = label;
    tag.hidden = !label;
    const hasPercent = device.effective != null && !device.coarse;
    const pct = /** @type {HTMLElement} */ (row.querySelector('.pct'));
    pct.textContent = formatPercent(device.effective);
    pct.hidden = !hasPercent;

    const bar = /** @type {HTMLElement} */ (row.querySelector('.bar'));
    bar.hidden = !hasPercent;
    if (hasPercent) {
      bar.setAttribute('aria-label', `${device.name} battery`);
      bar.setAttribute('aria-valuenow', String(device.effective));
      const text = formatPercent(device.effective);
      bar.setAttribute('aria-valuetext', label ? `${text}, ${label.toLowerCase()}` : text);
      // CSSOM, not a style attribute: allowed by the strict CSP.
      /** @type {HTMLElement} */ (row.querySelector('.fill')).style.width = `${device.effective}%`;
    }

    const detail = /** @type {HTMLElement} */ (row.querySelector('.detail'));
    detail.textContent = [device.receiver ? 'Wireless receiver' : '', detailLine(device)]
      .filter(Boolean)
      .join(' · ');
    detail.hidden = detail.textContent === '';
    return row;
  });
  els.devices.replaceChildren(...rows);
  els.empty.hidden = !s.hasRead || s.problems.length > 0 || s.devices.length > 0;
}

els.refresh.addEventListener('click', async () => {
  els.refresh.disabled = true;
  try {
    await api.refreshNow();
  } finally {
    // Results arrive through devices-updated; just debounce the button.
    setTimeout(() => (els.refresh.disabled = false), 800);
  }
});

// ---- settings ----

const NUMBER_FIELDS = /** @type {const} */ (['lowThreshold', 'criticalThreshold', 'intervalSecs']);
const FLAG_FIELDS = /** @type {const} */ (['notifications', 'popup', 'macosSystemProfiler']);

/** @param {string} name */
const field = (name) => /** @type {HTMLInputElement} */ (els.form.elements.namedItem(name));

/** @param {import('./shared.js').Settings} settings */
function fillForm(settings) {
  for (const name of NUMBER_FIELDS) field(name).value = String(settings[name]);
  for (const name of FLAG_FIELDS) field(name).checked = settings[name];
}

/** @returns {{ settings?: import('./shared.js').Settings, error?: string, invalid?: string }} */
function readForm() {
  /** @type {Record<string, number>} */
  const numbers = {};
  for (const name of NUMBER_FIELDS) {
    const value = Number(field(name).value);
    const [min, max] = LIMITS[name];
    if (field(name).value.trim() === '' || !Number.isInteger(value) || value < min || value > max) {
      return { error: `Enter a whole number from ${min} to ${max}.`, invalid: name };
    }
    numbers[name] = value;
  }
  if (numbers.criticalThreshold >= numbers.lowThreshold) {
    return {
      error: 'The critical warning must be lower than the low battery warning.',
      invalid: 'criticalThreshold',
    };
  }
  /** @type {Record<string, boolean>} */
  const flags = {};
  for (const name of FLAG_FIELDS) flags[name] = field(name).checked;
  return { settings: /** @type {import('./shared.js').Settings} */ ({ ...numbers, ...flags }) };
}

/** @param {string} [message] @param {string} [invalid] */
function showSettingsError(message, invalid) {
  els.settingsError.hidden = !message;
  els.settingsError.textContent = message ?? '';
  for (const name of NUMBER_FIELDS) {
    field(name).setAttribute('aria-invalid', String(name === invalid));
  }
}

let savedTimer = 0;
els.form.addEventListener('change', async () => {
  els.settingsSaved.textContent = '';
  const { settings, error, invalid } = readForm();
  if (!settings) {
    showSettingsError(error, invalid);
    return;
  }
  showSettingsError();
  try {
    fillForm(await api.setSettings(settings));
    els.settingsSaved.textContent = 'Saved';
    clearTimeout(savedTimer);
    savedTimer = setTimeout(() => (els.settingsSaved.textContent = ''), 2000);
  } catch (e) {
    showSettingsError(String(e));
  }
});
els.form.addEventListener('submit', (e) => e.preventDefault());

// ---- keyboard ----

// Esc, or Cmd+W / Ctrl+W, closes the window. As a tray-only app it has no menu bar
// that would provide Cmd+W on macOS.
document.addEventListener('keydown', (e) => {
  const closeShortcut = (e.metaKey || e.ctrlKey) && !e.altKey && e.key.toLowerCase() === 'w';
  if (e.key === 'Escape' || closeShortcut) {
    e.preventDefault();
    api.closeWindow();
  }
});

// ---- start ----

async function init() {
  // Listen first so no update is missed between the two calls.
  await onDevicesUpdated(render);
  const snapshot = await api.getState();
  els.macosOnly.hidden = snapshot.platform !== 'macos';
  fillForm(snapshot.settings);
  render(snapshot);
}

init().catch((e) => {
  els.error.hidden = false;
  els.error.textContent = `Couldn’t load the app state: ${e}`;
});
