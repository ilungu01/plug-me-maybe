// Main window: device list, status, settings form.
import {
  LIMITS,
  api,
  detailLine,
  formatPercent,
  levelClass,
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
  if (s.error) text = 'Couldn’t read battery levels';
  else if (!s.hasRead) text = 'Checking devices…';
  else text = s.devices.length === 1 ? '1 device' : `${s.devices.length} devices`;
  if (s.paused) text += ' · alerts paused';
  if (s.demo) text += ' · demo mode';
  els.status.textContent = text;

  els.error.hidden = !s.error;
  els.error.textContent = s.error ?? '';
}

/** @param {import('./shared.js').Snapshot} s */
function renderDevices(s) {
  const rows = s.devices.map((device) => {
    const row = /** @type {HTMLLIElement} */ (
      /** @type {DocumentFragment} */ (els.rowTemplate.content.cloneNode(true)).firstElementChild
    );
    row.classList.add(levelClass(device.level));
    /** @type {HTMLElement} */ (row.querySelector('.name')).textContent = device.name;
    /** @type {HTMLElement} */ (row.querySelector('.pct')).textContent = formatPercent(device.effective);

    const bar = /** @type {HTMLElement} */ (row.querySelector('.bar'));
    bar.setAttribute('aria-label', `${device.name} battery`);
    if (device.effective == null) {
      bar.removeAttribute('aria-valuenow');
      bar.setAttribute('aria-valuetext', 'No battery level reported');
    } else {
      bar.setAttribute('aria-valuenow', String(device.effective));
    }
    // CSSOM, not a style attribute: allowed by the strict CSP.
    /** @type {HTMLElement} */ (row.querySelector('.fill')).style.width = `${device.effective ?? 0}%`;

    const detail = /** @type {HTMLElement} */ (row.querySelector('.detail'));
    detail.textContent = device.effective == null ? 'No battery level reported' : detailLine(device);
    detail.hidden = detail.textContent === '';
    return row;
  });
  els.devices.replaceChildren(...rows);
  els.empty.hidden = !s.hasRead || !!s.error || s.devices.length > 0;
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
