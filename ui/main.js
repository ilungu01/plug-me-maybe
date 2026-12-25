// The island: the summary, the devices in their USB and Bluetooth sections, and
// Settings behind the gear button. It grows out of the notch or pill when it opens and
// shrinks back into it when it closes (island.css). In window mode (no tray, or Linux
// under Wayland) the same page fills a normal window, with no shape and no motion.
import {
  LIMITS,
  api,
  coarseLabel,
  detailLine,
  formatPercent,
  iconFor,
  kindsText,
  levelClass,
  levelLabel,
  onDevicesUpdated,
  onIslandClose,
  readsSection,
  sameSettings,
  sections,
  summaryText,
} from './shared.js';

const $ = (/** @type {string} */ id) => /** @type {HTMLElement} */ (document.getElementById(id));

const island = $('island');
const els = {
  root: document.documentElement,
  island,
  inner: /** @type {HTMLElement} */ (island.querySelector('.island-inner')),
  scroll: /** @type {HTMLElement} */ (island.querySelector('.island-scroll')),
  header: $('header'),
  content: $('content'),
  status: $('status'),
  refresh: $('refresh'),
  gear: $('gear'),
  close: $('close'),
  back: $('back'),
  devicesView: $('devices-view'),
  settingsView: $('settings-view'),
  error: $('error'),
  form: /** @type {HTMLFormElement} */ ($('settings')),
  settingsError: $('settings-error'),
  settingsSaved: $('settings-saved'),
  macosOnly: $('macos-only'),
  rowTemplate: /** @type {HTMLTemplateElement} */ ($('device-row')),
};

const EMPTY_TEXT = Object.freeze({
  usb: 'No USB devices connected',
  bluetooth: 'No Bluetooth devices connected',
});

/** The USB and Bluetooth sections: each has a problem banner, a list and an empty state. */
const SECTIONS = /** @type {const} */ (['usb', 'bluetooth']).map((transport) => {
  const root = $(transport);
  return {
    transport,
    root,
    banner: /** @type {HTMLElement} */ (root.querySelector('.banner')),
    list: /** @type {HTMLElement} */ (root.querySelector('.devices')),
    empty: /** @type {HTMLElement} */ (root.querySelector('.empty')),
  };
});

const reducedMotion = window.matchMedia('(prefers-reduced-motion: reduce)');

/** From get_state: 'island', or 'window' for a normal window (also the fallback). */
let mode = 'window';
/** The tallest the window may get, padding included (IslandInfo.maxH). */
let maxHeight = 0;
/** How much of the panel's top the camera notch hides, in px. */
let topInset = 0;
/** Set once the island began closing; nothing opens, grows or closes it again. */
let closing = false;
/** The settings as last saved, to tell whether the form holds an unsaved edit.
 * @type {import('./shared.js').Settings | null} */
let saved = null;
/** Each row's device id, to keep the focus on its row when the list is redrawn. Kept
 * out of the DOM. @type {WeakMap<Element, string>} */
const rowIds = new WeakMap();

// ---- devices ----

/** @param {import('./shared.js').Snapshot} snapshot */
function render(snapshot) {
  const text = summaryText(snapshot);
  // A live region: only touch it when the text changes, so it isn't re-announced.
  if (els.status.textContent !== text) {
    els.status.textContent = text;
    els.status.title = text; // the whole line on hover when it's cut off
  }

  const focused = document.activeElement ? rowIds.get(document.activeElement) : undefined;

  // A failing source reports in its own section; the other keeps working.
  const grouped = sections(snapshot.devices);
  for (const section of SECTIONS) {
    const devices = grouped[section.transport];
    const problems = snapshot.problems.filter((p) => p.source === section.transport);
    // A section that no source reads (USB until it has one) can't say "no devices".
    section.root.hidden =
      devices.length === 0 && problems.length === 0 && !readsSection(snapshot, section.transport);
    showProblems(section.banner, problems);
    section.list.hidden = devices.length === 0;
    section.list.replaceChildren(...devices.map((device, i) => deviceRow(device, devices[i + 1])));
    // A source that failed hasn't found "no devices" either.
    section.empty.hidden = devices.length > 0 || problems.length > 0;
    section.empty.textContent = snapshot.hasRead ? EMPTY_TEXT[section.transport] : 'Checking…';
  }
  // A source that is neither (the demo) reports above the sections.
  showProblems(
    els.error,
    snapshot.problems.filter((p) => p.source !== 'usb' && p.source !== 'bluetooth'),
  );

  if (focused !== undefined) {
    const row = [...island.querySelectorAll('.device')].find((r) => rowIds.get(r) === focused);
    /** @type {HTMLElement | undefined} */ (row)?.focus({ preventScroll: true });
  }
}

/** @param {HTMLElement} banner @param {import('./shared.js').Problem[]} problems */
function showProblems(banner, problems) {
  const text = problems.map((problem) => problem.message).join('\n');
  banner.hidden = problems.length === 0;
  // An alert region: only rewritten when the text changes.
  if (banner.textContent !== text) banner.textContent = text;
}

/**
 * @param {import('./shared.js').DeviceView} device
 * @param {import('./shared.js').DeviceView | undefined} next the device listed after it
 */
function deviceRow(device, next) {
  const row = /** @type {HTMLLIElement} */ (
    /** @type {DocumentFragment} */ (els.rowTemplate.content.cloneNode(true)).firstElementChild
  );
  rowIds.set(row, device.id);
  row.classList.add(levelClass(device.level));
  // Devices behind a receiver are listed right after it, indented, with a line from
  // the receiver's icon to theirs.
  const nextDepth = next?.depth ?? 0;
  row.classList.toggle('parent', nextDepth > device.depth);
  row.classList.toggle('child', device.depth > 0);
  row.classList.toggle('more', device.depth > 0 && nextDepth >= device.depth);

  /** @type {SVGUseElement} */ (row.querySelector('.kind-icon use')).setAttribute(
    'href',
    `#${iconFor(device)}`,
  );
  const kinds = kindsText(device);
  /** @type {HTMLElement} */ (row.querySelector('.name')).textContent = device.name;
  /** @type {HTMLElement} */ (row.querySelector('.kinds')).textContent = kinds ? ` (${kinds})` : '';
  // The full name on hover when it's cut off.
  /** @type {HTMLElement} */ (row.querySelector('.label')).title = kinds
    ? `${device.name} (${kinds})`
    : device.name;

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

let refreshing = false;
els.refresh.addEventListener('click', async () => {
  if (refreshing) return;
  // Not `disabled`: that would take the focus away from a keyboard user.
  refreshing = true;
  els.refresh.setAttribute('aria-disabled', 'true');
  els.refresh.classList.add('spinning');
  try {
    await api.refreshNow();
  } finally {
    // Results arrive through devices-updated; just debounce the button.
    setTimeout(() => {
      refreshing = false;
      els.refresh.removeAttribute('aria-disabled');
      els.refresh.classList.remove('spinning');
    }, 800);
  }
});

// ---- the device list or Settings ----

/** Shows Settings or the device list in place, like a tab. */
function showSettings(/** @type {boolean} */ show) {
  els.devicesView.hidden = show;
  els.settingsView.hidden = !show;
  els.gear.setAttribute('aria-pressed', String(show));
  els.settingsSaved.textContent = '';
  els.scroll.scrollTop = 0;
}

els.gear.addEventListener('click', () => showSettings(els.settingsView.hidden));
els.back.addEventListener('click', () => {
  showSettings(false);
  // Back disappears with Settings: keep the focus nearby.
  els.gear.focus();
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

// ---- the shape and the window's size (island mode) ----

/** The transparent room below the shape, in px (`--pad` in island.css). */
function padding() {
  return parseFloat(getComputedStyle(els.root).getPropertyValue('--pad')) || 0;
}

/** The shape's height for the content: as tall as the content, up to the screen's limit. */
function contentHeight() {
  const natural =
    topInset +
    els.header.getBoundingClientRect().height +
    els.content.getBoundingClientRect().height;
  const limit = maxHeight > 0 ? maxHeight - padding() : Infinity;
  return Math.ceil(Math.min(natural, limit));
}

/** The open shape's height, 0 until the island opens (`--open-h`). */
let shapeHeight = 0;
/** The window height last asked for, padding included. */
let windowHeight = 0;

function setShapeHeight(/** @type {number} */ height) {
  shapeHeight = height;
  // CSSOM, allowed by the CSP.
  els.root.style.setProperty('--open-h', `${height}px`);
}

/** Asks Rust for a window `height` px tall, and resolves once it has that size. */
async function resizeWindow(/** @type {number} */ height) {
  if (height === windowHeight) return;
  windowHeight = height;
  const resized = nextResize(300);
  try {
    await api.islandResize(height);
  } catch (e) {
    console.error('island_resize failed', e);
    return;
  }
  // Rust may have resized it before answering; Windows rounds to whole pixels.
  if (Math.abs(window.innerHeight - height) >= 1) await resized;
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

/** Resolves when a transition of one of `properties` ends on `element` itself (not
 * its ears), or after `ms`. */
function transitionEnd(
  /** @type {HTMLElement} */ element,
  /** @type {string[]} */ properties,
  /** @type {number} */ ms,
) {
  return new Promise((resolve) => {
    /** @param {TransitionEvent} e */
    const onEnd = (e) => {
      if (e.target === element && !e.pseudoElement && properties.includes(e.propertyName)) done();
    };
    const done = () => {
      element.removeEventListener('transitionend', onEnd);
      clearTimeout(timer);
      resolve(undefined);
    };
    const timer = setTimeout(done, ms);
    element.addEventListener('transitionend', onEnd);
  });
}

/** Resolves once the shape has reached its new height. */
function shapeSettled() {
  // With reduced motion the size changes at once.
  return reducedMotion.matches ? Promise.resolve() : transitionEnd(els.island, ['height'], 600);
}

/** Grows the window, then opens the shape out of the notch or pill. */
async function open() {
  // A close that came before the open (a quick Esc) wins.
  if (closing) return;
  if (mode !== 'island') {
    els.island.classList.add('open');
    return;
  }
  const target = contentHeight();
  await resizeWindow(target + padding());
  if (closing) return;
  setShapeHeight(target);
  // The transition starts from the collapsed shape, even if it was never drawn.
  void els.island.offsetWidth;
  els.island.classList.add('open');
  await shapeSettled();
}

let fitting = false;
let fitAgain = false;

/** Follows the content while the island is open. It grows the window before the shape
 * grows, and shrinks it after the shape has shrunk, so the window never changes size
 * during an animation and the shape never reaches past its edge. */
async function fit() {
  if (mode !== 'island' || closing || shapeHeight === 0) return;
  if (fitting) {
    fitAgain = true;
    return;
  }
  fitting = true;
  try {
    do {
      fitAgain = false;
      const target = contentHeight();
      if (target > shapeHeight) {
        await resizeWindow(target + padding());
        if (closing) return;
        setShapeHeight(target);
        await shapeSettled();
      } else if (target < shapeHeight) {
        setShapeHeight(target);
        await shapeSettled();
        if (closing) return;
        await resizeWindow(target + padding());
      }
    } while (fitAgain && !closing);
  } finally {
    fitting = false;
  }
}

/** @param {import('./shared.js').IslandInfo | null} info */
function setMode(info) {
  mode = info?.mode === 'island' ? 'island' : 'window';
  document.body.classList.toggle('window-mode', mode === 'window');
  // The shape may show from here on (island.css hides it until then).
  document.body.classList.add('ready');
  if (!info || mode !== 'island') return;
  maxHeight = info.maxH;
  // The panel's content starts below the camera notch, which has no pixels.
  topInset = info.hasNotch ? info.notchH : 0;
  // CSSOM, allowed by the CSP: the shape the island grows out of. A pill has round
  // ends; the hardware notch has tighter corners.
  const style = els.root.style;
  style.setProperty('--notch-w', `${info.notchW}px`);
  style.setProperty('--notch-h', `${info.notchH}px`);
  style.setProperty('--notch-r', `${info.hasNotch ? Math.min(9, info.notchH / 2) : info.notchH / 2}px`);
  style.setProperty('--top-inset', `${topInset}px`);
}

// ---- closing ----

/** The page's own close triggers. The close goes through Rust (CloseRequested), which
 * answers with island-close, so every trigger takes the same path. */
function requestClose() {
  if (!closing) api.closeWindow().catch((e) => console.error('close failed', e));
}

/** Rust's island-close: save a pending edit, shrink back into the notch or pill, then
 * close the window. Rust destroys it anyway if this takes longer than 800 ms. */
async function onClose() {
  if (closing) return;
  closing = true;
  await savePending();
  if (mode === 'island' && els.island.classList.contains('open')) {
    // Height when it morphs; opacity when it only fades (reduced motion).
    const ended = transitionEnd(els.island, ['height', 'opacity'], 450);
    els.island.classList.remove('open');
    await ended;
  }
  await api.closeWindow();
}

els.close.addEventListener('click', requestClose);

// Esc, or Cmd+W / Ctrl+W, close the island, in Settings too. As a tray app it has no
// menu bar to provide Cmd+W on macOS.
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
  // Into the island, so Tab starts at its header and screen readers land in it.
  els.island.focus({ preventScroll: true });

  await open();
  // Follow the content as it changes: rows come and go, banners appear, Settings.
  const observer = new ResizeObserver(() => void fit());
  observer.observe(els.header);
  observer.observe(els.content);
}

init().catch((e) => {
  setMode(null);
  els.island.classList.add('open');
  els.error.hidden = false;
  els.error.textContent = `Couldn’t load the app state: ${e}`;
  // In island mode the window is still collapsed: make room for the message. Rust
  // ignores this in window mode.
  api.islandResize(200).catch(() => {});
});
