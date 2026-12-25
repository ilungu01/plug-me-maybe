// The island: the summary, the devices in their USB and Bluetooth sections, and the
// settings form. In window mode (no tray, or Linux under Wayland) the same page fills a
// normal window. Phase 2 of PLAN v2: a plain page, with no shape or animation yet.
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
  onIslandClose,
  sameSettings,
  sections,
  summaryText,
} from './shared.js';

const $ = (/** @type {string} */ id) => /** @type {HTMLElement} */ (document.getElementById(id));

const els = {
  island: $('island'),
  header: $('header'),
  content: $('content'),
  status: $('status'),
  refresh: /** @type {HTMLButtonElement} */ ($('refresh')),
  close: /** @type {HTMLButtonElement} */ ($('close')),
  error: $('error'),
  empty: $('empty'),
  form: /** @type {HTMLFormElement} */ ($('settings')),
  settingsError: $('settings-error'),
  settingsSaved: $('settings-saved'),
  macosOnly: $('macos-only'),
  rowTemplate: /** @type {HTMLTemplateElement} */ ($('device-row')),
};

/** The USB and Bluetooth sections: each has a problem banner and a list. */
const SECTIONS = /** @type {const} */ (['usb', 'bluetooth']).map((transport) => {
  const root = $(transport);
  return {
    transport,
    root,
    banner: /** @type {HTMLElement} */ (root.querySelector('.banner')),
    list: /** @type {HTMLElement} */ (root.querySelector('.devices')),
  };
});

/** From get_state: 'island', or 'window' for a normal window (also the fallback). */
let mode = 'window';
/** Set once the island began closing; its own close triggers then do nothing. */
let closing = false;
/** The settings as last saved, to tell whether the form holds an unsaved edit.
 * @type {import('./shared.js').Settings | null} */
let saved = null;

// ---- devices ----

/** @param {import('./shared.js').Snapshot} snapshot */
function render(snapshot) {
  const text = summaryText(snapshot);
  // A live region: only touch it when the text changes, so it isn't re-announced.
  if (els.status.textContent !== text) els.status.textContent = text;

  // A failing source reports in its own section; the other keeps working.
  const grouped = sections(snapshot.devices);
  for (const section of SECTIONS) {
    const devices = grouped[section.transport];
    const problems = snapshot.problems.filter((p) => p.source === section.transport);
    section.root.hidden = devices.length === 0 && problems.length === 0;
    showProblems(section.banner, problems);
    section.list.replaceChildren(...devices.map(deviceRow));
  }
  // A source that is neither (the demo) reports above the sections.
  showProblems(
    els.error,
    snapshot.problems.filter((p) => p.source !== 'usb' && p.source !== 'bluetooth'),
  );
  els.empty.hidden =
    !snapshot.hasRead || snapshot.devices.length > 0 || snapshot.problems.length > 0;
}

/** @param {HTMLElement} banner @param {import('./shared.js').Problem[]} problems */
function showProblems(banner, problems) {
  banner.hidden = problems.length === 0;
  banner.textContent = problems.map((problem) => problem.message).join('\n');
}

/** @param {import('./shared.js').DeviceView} device */
function deviceRow(device) {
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
    saved = await api.setSettings(settings);
    fillForm(saved);
    els.settingsSaved.textContent = 'Saved';
    clearTimeout(savedTimer);
    savedTimer = setTimeout(() => (els.settingsSaved.textContent = ''), 2000);
  } catch (e) {
    showSettingsError(String(e));
  }
});
els.form.addEventListener('submit', (e) => e.preventDefault());

/** Saves a valid edit the form still holds, e.g. a number typed without leaving the
 * field: WebKit and WebView2 differ on whether losing the focus fires `change`. An
 * invalid edit is dropped. */
async function savePending() {
  const { settings } = readForm();
  if (!settings || !saved || sameSettings(settings, saved)) return;
  try {
    saved = await api.setSettings(settings);
  } catch {
    // Closing anyway: the edit is lost, like an invalid one.
  }
}

// ---- opening, sizing and closing ----

/** The bottom padding of the island window, in px (`--pad` in island.css). */
function padding() {
  return parseFloat(getComputedStyle(document.documentElement).getPropertyValue('--pad')) || 0;
}

let askedHeight = 0;

/** Asks for a window as tall as the content, padding included. Returns whether it asked.
 * The content is measured at its natural height, even when the list scrolls. */
function fitWindow() {
  if (mode !== 'island') return false;
  const height = Math.ceil(
    els.header.getBoundingClientRect().height +
      els.content.getBoundingClientRect().height +
      padding(),
  );
  if (height === askedHeight) return false;
  askedHeight = height;
  api.islandResize(height).catch((e) => console.error('island_resize failed', e));
  return true;
}

/** Resolves on the next window resize, or after `ms`. */
function nextResize(/** @type {number} */ ms) {
  return new Promise((resolve) => {
    const done = () => {
      window.removeEventListener('resize', done);
      clearTimeout(timer);
      resolve(undefined);
    };
    const timer = setTimeout(done, ms);
    window.addEventListener('resize', done);
  });
}

/** @param {import('./shared.js').IslandInfo | null} info */
function setMode(info) {
  mode = info?.mode === 'island' ? 'island' : 'window';
  document.body.classList.toggle('window-mode', mode === 'window');
  if (info && mode === 'island') {
    // CSSOM, allowed by the CSP: the shape the island grows out of.
    document.documentElement.style.setProperty('--notch-w', `${info.notchW}px`);
    document.documentElement.style.setProperty('--notch-h', `${info.notchH}px`);
  }
}

/** The page's own close triggers. The close goes through Rust (CloseRequested), which
 * answers with island-close, so every trigger takes the same path. */
function requestClose() {
  if (!closing) api.closeWindow().catch((e) => console.error('close failed', e));
}

/** Rust's island-close: save a pending edit, then close the window. Phase 3 plays the
 * close animation in between. */
async function onClose() {
  if (closing) return;
  closing = true;
  await savePending();
  await api.closeWindow();
}

els.close.addEventListener('click', requestClose);

// Esc, or Cmd+W / Ctrl+W. As a tray app it has no menu bar to provide Cmd+W on macOS.
document.addEventListener('keydown', (e) => {
  const closeShortcut = (e.metaKey || e.ctrlKey) && !e.altKey && e.key.toLowerCase() === 'w';
  if (e.key === 'Escape' || closeShortcut) {
    e.preventDefault();
    requestClose();
  }
});

// A click on the transparent padding around the island closes it.
document.addEventListener('mousedown', (e) => {
  if (mode === 'island' && (e.target === document.body || e.target === document.documentElement)) {
    requestClose();
  }
});

// ---- start ----

async function init() {
  // Listen first so no update is missed between the calls.
  await onDevicesUpdated(render);
  await onIslandClose(onClose);
  const snapshot = await api.getState();
  setMode(snapshot.island);
  saved = snapshot.settings;
  els.macosOnly.hidden = snapshot.platform !== 'macos';
  fillForm(snapshot.settings);
  render(snapshot);

  // The window starts at the collapsed size: grow it to the content, then show the
  // content once the window has its new size.
  const resized = nextResize(300);
  if (fitWindow()) await resized;
  els.island.classList.add('open');
  // Follow the content as it changes: rows come and go, banners appear.
  const observer = new ResizeObserver(() => fitWindow());
  observer.observe(els.header);
  observer.observe(els.content);
}

init().catch((e) => {
  setMode(null);
  els.island.classList.add('open');
  els.error.hidden = false;
  els.error.textContent = `Couldn’t load the app state: ${e}`;
});
