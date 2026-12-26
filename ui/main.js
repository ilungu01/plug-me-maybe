// The island: the summary, the devices in their USB and Bluetooth sections, Settings
// behind the gear button, and a page for each device (a click on its row). It grows out of
// the notch or pill when it opens, shrinks back into the pill when the user looks away
// or presses Esc or the close button, and the pill stays on screen until the app quits
// (island.css). The pill shows one device's level, and for a few seconds what just
// happened to a battery.
// In window mode (no tray, or Linux under Wayland) the same page fills a normal window,
// with no shape, no pill and no motion.
import {
  LIMITS,
  api,
  chargeLabel,
  coarseLabel,
  componentLevel,
  componentsInOrder,
  detailLine,
  formatAgo,
  formatPercent,
  formatTimeLeft,
  historyRows,
  historyRuns,
  historySpan,
  iconFor,
  kindsText,
  levelClass,
  levelLabel,
  momentContent,
  onDevicesUpdated,
  onIslandClose,
  onIslandCollapse,
  onIslandExpand,
  onPillMoment,
  parseUsbId,
  pillReading,
  portText,
  readsSection,
  sameSettings,
  sections,
  sourceText,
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
  deviceView: $('device-view'),
  error: $('error'),
  form: /** @type {HTMLFormElement} */ ($('settings')),
  settingsError: $('settings-error'),
  settingsSaved: $('settings-saved'),
  rowTemplate: /** @type {HTMLTemplateElement} */ ($('device-row')),
};

/** The device page's parts. */
const page = {
  back: $('device-back'),
  icon: /** @type {SVGUseElement} */ ($('device-view').querySelector('.hero .kind-icon use')),
  name: $('device-name'),
  sub: $('device-sub'),
  gone: $('device-gone'),
  body: $('device-body'),
  noBattery: $('no-battery'),
  batterySection: $('battery-section'),
  batteryCard: $('battery-card'),
  batteryValue: $('battery-value'),
  batteryState: $('battery-state'),
  batteryBar: $('battery-bar'),
  batteryFill: /** @type {HTMLElement} */ ($('battery-bar').querySelector('.fill')),
  batteryNote: $('battery-note'),
  components: $('components'),
  caseNote: $('case-note'),
  historySection: $('history-section'),
  historyTitle: $('history-title'),
  chart: $('chart'),
  chartTip: $('chart-tip'),
  chartEmpty: $('chart-empty'),
  chartDetails: $('chart-details'),
  readings: $('readings'),
  warningsSection: $('warnings-section'),
  warn: /** @type {HTMLInputElement} */ ($('device-warn')),
  warnError: $('device-warn-error'),
  snoozed: $('device-snoozed'),
  paused: $('device-paused'),
  about: $('about'),
  childrenSection: $('children-section'),
  children: $('children'),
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
/** The window's height when the page couldn't start: room for its error message. */
const FALLBACK_HEIGHT = 200;

/** Set once the island began closing; nothing opens, grows or closes it again. */
let closing = false;
/** What Rust last asked for: the open panel (true), or the pill (false). */
let wantOpen = true;
/** The turn of the last collapse Rust asked for, and of the last one reported done. */
let collapseTurn = 0;
let reportedTurn = 0;
/** The settings as last saved, to tell whether the form holds an unsaved edit.
 * @type {import('./shared.js').Settings | null} */
let saved = null;
/** Each row's device id, to keep the focus on its row when the list is redrawn and to
 * open its page. Kept out of the DOM. @type {WeakMap<Element, string>} */
const rowIds = new WeakMap();
/** The latest snapshot. @type {import('./shared.js').Snapshot | null} */
let current = null;

// ---- devices ----

/** @param {import('./shared.js').Snapshot} snapshot */
function render(snapshot) {
  current = snapshot;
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

  if (focused !== undefined && view === 'devices') focusRow(focused);

  if (view === 'device') {
    renderPage();
    void loadDetails();
  }
  renderPill(snapshot);
}

/** Puts the focus on the device list's row for `id`; false when it has none. */
function focusRow(/** @type {string} */ id) {
  const row = [...els.devicesView.querySelectorAll('.device')].find((r) => rowIds.get(r) === id);
  /** @type {HTMLElement | undefined} */ (row)?.focus({ preventScroll: true });
  return row !== undefined;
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
  // A charging device is green at any level: its level isn't a worry.
  row.classList.add(device.charge ? 'charging' : levelClass(device.level));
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

  // A level reported only as a word shows the word, with no % and no bar. "Charging"
  // takes the place of a warning, and goes before a word.
  const charge = chargeLabel(device.charge);
  const label = device.coarse
    ? [charge, coarseLabel(device.coarse)].filter(Boolean).join(' · ')
    : charge || levelLabel(device.level);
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
  detail.textContent = [
    device.receiver ? 'Wireless receiver' : '',
    detailLine(device),
    device.muted ? 'Warnings off' : '',
  ]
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

// ---- the device list, Settings, or a device's page ----

/** Which view is on show, in place, like tabs.
 * @type {'devices' | 'settings' | 'device'} */
let view = 'devices';

function showView(/** @type {'devices' | 'settings' | 'device'} */ next) {
  view = next;
  els.devicesView.hidden = next !== 'devices';
  els.settingsView.hidden = next !== 'settings';
  els.deviceView.hidden = next !== 'device';
  els.gear.setAttribute('aria-pressed', String(next === 'settings'));
  els.settingsSaved.textContent = '';
  els.scroll.scrollTop = 0;
}

els.gear.addEventListener('click', () => showView(view === 'settings' ? 'devices' : 'settings'));

els.back.addEventListener('click', () => {
  showView('devices');
  // Back disappears with Settings: keep the focus nearby.
  els.gear.focus();
});

/** Opens a device's page when its row is clicked, or Enter or Space pressed on it. */
function openFromRows(/** @type {HTMLElement} */ list) {
  list.addEventListener('click', (e) => {
    const row = /** @type {Element} */ (e.target).closest('.device');
    const id = row ? rowIds.get(row) : undefined;
    if (id !== undefined) void openDevice(id);
  });
  list.addEventListener('keydown', (e) => {
    const target = /** @type {Element} */ (e.target);
    if ((e.key === 'Enter' || e.key === ' ') && target.matches('.device')) {
      e.preventDefault(); // Space would scroll
      const id = rowIds.get(target);
      if (id !== undefined) void openDevice(id);
    }
  });
}
for (const section of SECTIONS) openFromRows(section.list);
openFromRows(page.children);

// ---- a device's page ----

/** The device whose page is open (or was last). */
let pageId = '';
/** That device as last seen: its page still names it once it's gone.
 * @type {import('./shared.js').DeviceView | null} */
let pageDevice = null;
/** Its history, snooze and reading time, from device_details.
 * @type {import('./shared.js').DeviceDetails | null} */
let details = null;
/** Mute switches flipped but not yet in a snapshot: device id → muted.
 * @type {Map<string, boolean>} */
const pendingMute = new Map();

/** Opens the page of the device `id`, with its details already there, so it doesn't
 * grow as they arrive. */
async function openDevice(/** @type {string} */ id) {
  pageId = id;
  pageDevice = null;
  details = null;
  crossAt = null;
  showWarnError('');
  try {
    const answer = await api.deviceDetails(id);
    if (pageId === id) details = answer;
  } catch (e) {
    console.error('device_details failed', e);
  }
  if (pageId !== id) return; // another row was opened meanwhile
  showView('device');
  page.chartDetails.removeAttribute('open');
  renderPage();
  // The row went with the device list: the page's name takes the focus, so a screen
  // reader says which device this is.
  page.name.focus({ preventScroll: true });
}

page.back.addEventListener('click', () => {
  const id = pageId;
  showView('devices');
  // Back on its row, if it's still there.
  if (!focusRow(id)) els.gear.focus();
});

/** Fills the page from the latest snapshot and details. */
function renderPage() {
  if (view !== 'device' || !current) return;
  const device = current.devices.find((d) => d.id === pageId) ?? null;
  if (device) pageDevice = device;
  const shown = device ?? pageDevice;
  page.gone.hidden = device !== null;
  page.body.hidden = device === null;
  page.icon.setAttribute('href', `#${shown ? iconFor(shown) : 'i-plug'}`);
  setText(page.name, shown?.name ?? 'Unknown device');
  setText(page.sub, shown ? heroLine(shown, current.devices) : '');
  if (!device) return;

  if (pendingMute.get(device.id) === device.muted) pendingMute.delete(device.id);
  renderBattery(device, current.settings);
  renderWarnings(device);
  renderAbout(device);
  renderChildren(device);
  drawChart();
}

/** Sets `element`'s text only when it changes, so live regions aren't re-announced. */
function setText(/** @type {HTMLElement} */ element, /** @type {string} */ text) {
  if (element.textContent !== text) element.textContent = text;
}

const capitalize = (/** @type {string} */ text) => text.charAt(0).toUpperCase() + text.slice(1);

/** "Mouse · Bluetooth", "Keyboard · through USB Receiver", "Wireless receiver (mouse or
 * keyboard) · USB". */
function heroLine(
  /** @type {import('./shared.js').DeviceView} */ device,
  /** @type {import('./shared.js').DeviceView[]} */ devices,
) {
  const kinds = kindsText(device);
  const what = device.receiver ? (kinds ? `wireless receiver (${kinds})` : 'wireless receiver') : kinds;
  const parent = device.parent ? devices.find((d) => d.id === device.parent) : undefined;
  const how = parent ? `through ${parent.name}` : device.transport === 'usb' ? 'USB' : 'Bluetooth';
  return capitalize([what, how].filter(Boolean).join(' · '));
}

/**
 * @param {import('./shared.js').DeviceView} device
 * @param {import('./shared.js').Settings} settings
 */
function renderBattery(device, settings) {
  const components = componentsInOrder(device);
  const hasBattery = device.effective != null || device.coarse != null || components.length > 0;
  page.components.replaceChildren(
    ...components.map(([name, value]) => componentRow(name, value, device, settings)),
  );
  page.components.hidden = components.length === 0;
  page.caseNote.hidden = !components.some(([name]) => name.toLowerCase() === 'case');
  page.noBattery.hidden = hasBattery;
  page.batterySection.hidden = !hasBattery;
  // Only a battery can warn; a level given as a word has no history to chart.
  page.warningsSection.hidden = !hasBattery;
  page.historySection.hidden = !hasBattery || device.coarse != null;
  if (!hasBattery) return;

  // A charging device is green at any level, as in its row.
  page.batteryCard.className = `group battery-card ${device.charge ? 'charging' : levelClass(device.level)}`;
  const charge = chargeLabel(device.charge);
  // A level reported only as a word shows the word, with no bar.
  setText(page.batteryValue, device.coarse ? coarseLabel(device.coarse) : formatPercent(device.effective));
  const state = device.coarse ? charge : charge || levelLabel(device.level);
  setText(page.batteryState, state);
  page.batteryState.hidden = !state;
  const hasPercent = device.effective != null && !device.coarse;
  page.batteryBar.hidden = !hasPercent;
  if (hasPercent) {
    const text = formatPercent(device.effective);
    page.batteryBar.setAttribute('aria-valuenow', String(device.effective));
    page.batteryBar.setAttribute('aria-valuetext', state ? `${text}, ${state.toLowerCase()}` : text);
    // CSSOM, not a style attribute: allowed by the strict CSP.
    page.batteryFill.style.width = `${device.effective}%`;
  }
  setText(page.batteryNote, batteryNote(device));
  page.batteryNote.hidden = page.batteryNote.textContent === '';
}

/** The line under the level: how long it lasts, or why it doesn't warn. */
function batteryNote(/** @type {import('./shared.js').DeviceView} */ device) {
  const notes = [];
  if (device.charge === 'charging') notes.push('No warnings while it charges.');
  else if (device.charge === 'full') notes.push('Full, and still on power.');
  else if (device.minutesLeft != null) {
    notes.push(`${capitalize(formatTimeLeft(device.minutesLeft))} left at this rate.`);
  }
  if (device.coarse) notes.push('It reports its level as a word, not a percentage.');
  return notes.join(' ');
}

/** A part (Left, Right, Case…) with its own bar, coloured by its own level. */
function componentRow(
  /** @type {string} */ name,
  /** @type {number} */ value,
  /** @type {import('./shared.js').DeviceView} */ device,
  /** @type {import('./shared.js').Settings} */ settings,
) {
  const level = componentLevel(value, settings);
  const row = document.createElement('li');
  row.className = `component ${device.charge ? 'charging' : levelClass(level)}`;
  const label = document.createElement('span');
  label.className = 'component-name';
  label.textContent = name;
  const bar = document.createElement('div');
  bar.className = 'bar';
  bar.setAttribute('role', 'progressbar');
  bar.setAttribute('aria-label', name);
  bar.setAttribute('aria-valuemin', '0');
  bar.setAttribute('aria-valuemax', '100');
  bar.setAttribute('aria-valuenow', String(value));
  const word = device.charge ? '' : levelLabel(level).toLowerCase();
  bar.setAttribute('aria-valuetext', [formatPercent(value), word].filter(Boolean).join(', '));
  const fill = document.createElement('div');
  fill.className = 'fill';
  fill.style.width = `${value}%`;
  bar.append(fill);
  const pct = document.createElement('span');
  pct.className = 'component-pct';
  pct.textContent = formatPercent(value);
  pct.setAttribute('aria-hidden', 'true');
  row.append(label, bar, pct);
  return row;
}

function renderWarnings(/** @type {import('./shared.js').DeviceView} */ device) {
  const muted = pendingMute.get(device.id) ?? device.muted;
  page.warn.checked = !muted;
  page.paused.hidden = !current?.paused;
  const snoozedFor = details?.snoozedFor ?? null;
  page.snoozed.hidden = snoozedFor == null || muted;
  if (snoozedFor != null) {
    const minutes = Math.max(1, Math.ceil(snoozedFor / 60));
    setText(
      page.snoozed,
      `Its card is snoozed: it comes back in about ${formatMinutes(minutes)} if the battery is still critical.`,
    );
  }
}

/** "25 min" or "1 h 5 min". */
function formatMinutes(/** @type {number} */ minutes) {
  return formatAgo(minutes * 60).replace(/\s*ago$/, '');
}

page.warn.addEventListener('change', async () => {
  const id = pageId;
  const muted = !page.warn.checked;
  pendingMute.set(id, muted);
  showWarnError('');
  renderPage(); // a muted device's snoozed card is gone too
  try {
    const settings = await api.setDeviceMuted(id, muted);
    if (saved) saved = { ...saved, mutedDevices: settings.mutedDevices };
  } catch (e) {
    showWarnError(String(e));
  }
  // The list, the tray and an open card follow with the next snapshot; until then the
  // switch keeps the choice. A failed save still applies until the app quits.
});

function showWarnError(/** @type {string} */ message) {
  page.warnError.hidden = !message;
  page.warnError.textContent = message;
}

/** Each fact about the device; rebuilt only when the facts' shape changes, so a focused
 * link keeps the focus while "Last read" ticks on. @type {string} */
let aboutShape = '';

function renderAbout(/** @type {import('./shared.js').DeviceView} */ device) {
  if (!current) return;
  /** @type {{ label: string, value: string, open?: string }[]} */
  const facts = [];
  const parent = device.parent ? current.devices.find((d) => d.id === device.parent) : undefined;
  if (parent) facts.push({ label: 'Connected through', value: parent.name, open: parent.id });
  facts.push({ label: 'Read through', value: sourceText(device.source, current.platform) });
  if (details?.checkedAgo != null) {
    const at = new Date(Date.now() - details.checkedAgo * 1000);
    facts.push({
      label: 'Last read',
      value: at.toLocaleTimeString([], { hour: '2-digit', minute: '2-digit' }),
    });
  }
  // The Bluetooth address is never shown: it's the device's id, and private.
  const usb = parseUsbId(device.id);
  if (usb) {
    facts.push({ label: 'USB ID', value: `${usb.vendor}:${usb.product}` });
    const port = portText(usb);
    if (port) facts.push({ label: 'Port', value: port });
  }

  const shape = facts.map((f) => `${f.label}|${f.open ?? ''}`).join('\n');
  if (shape !== aboutShape) {
    aboutShape = shape;
    page.about.replaceChildren(
      ...facts.map((fact) => {
        const row = document.createElement('div');
        row.className = 'fact';
        const term = document.createElement('dt');
        term.textContent = fact.label;
        const value = document.createElement('dd');
        if (fact.open !== undefined) {
          const link = document.createElement('button');
          link.type = 'button';
          link.className = 'link-button';
          const target = fact.open;
          link.addEventListener('click', () => void openDevice(target));
          value.append(link);
        }
        row.append(term, value);
        return row;
      }),
    );
  }
  const values = page.about.querySelectorAll('dd');
  facts.forEach((fact, i) => {
    const value = /** @type {HTMLElement} */ (values[i]);
    const target = /** @type {HTMLElement} */ (value.querySelector('button') ?? value);
    setText(target, fact.value);
  });
}

/** For a receiver: the devices behind it, as rows that open their own pages. */
function renderChildren(/** @type {import('./shared.js').DeviceView} */ device) {
  if (!current) return;
  const children = current.devices.filter((d) => d.parent === device.id);
  page.childrenSection.hidden = children.length === 0;
  const active = document.activeElement;
  const focused = active && page.children.contains(active) ? rowIds.get(active) : undefined;
  // Flat rows here: no lines from the receiver, which is the page itself.
  page.children.replaceChildren(...children.map((child) => deviceRow({ ...child, depth: 0 }, undefined)));
  if (focused !== undefined) {
    const row = [...page.children.children].find((r) => rowIds.get(r) === focused);
    /** @type {HTMLElement | undefined} */ (row)?.focus({ preventScroll: true });
  }
}

/** Asks for the open page's details again (after each reading), then redraws what
 * depends on them. An answer for a page since left is dropped. */
let detailsTurn = 0;
async function loadDetails() {
  const id = pageId;
  const turn = ++detailsTurn;
  try {
    const answer = await api.deviceDetails(id);
    if (turn !== detailsTurn || id !== pageId || view !== 'device') return;
    details = answer;
  } catch (e) {
    console.error('device_details failed', e);
    return;
  }
  renderPage();
}

// ---- the history chart: the level over the last hours, 0–100 %, with the warning
// levels as dashed lines. One series, so no legend; the table under it holds the
// readings. ----

const SVG_NS = 'http://www.w3.org/2000/svg';
/** The chart's height and the room around its plot, in px. */
const CHART = Object.freeze({ height: 136, top: 10, bottom: 22, left: 44, right: 8 });

/** Where the crosshair is: under the pointer (x in px), or on a reading picked with
 * the arrow keys (counted from the latest). @type {{ x: number } | { fromEnd: number } | null} */
let crossAt = null;
/** The drawn chart, for the crosshair. @type {{ svg: SVGSVGElement, cross: SVGGElement,
 * points: { x: number, y: number, ago: number, level: number }[] } | null} */
let drawn = null;

/** @param {string} name @param {Record<string, string | number>} attributes */
function svgElement(name, attributes) {
  const element = document.createElementNS(SVG_NS, name);
  for (const [key, value] of Object.entries(attributes)) element.setAttribute(key, String(value));
  return element;
}

/** @param {string} text @param {Record<string, string | number>} attributes */
function svgText(text, attributes) {
  const element = svgElement('text', attributes);
  element.textContent = text;
  return element;
}

function drawChart() {
  if (view !== 'device' || page.historySection.hidden || !current) return;
  const history = details?.history ?? [];
  const enough = history.length >= 2;
  const ready = details !== null;
  page.chart.hidden = !ready || !enough;
  page.chartEmpty.hidden = !ready || enough;
  page.chartDetails.hidden = !ready || history.length === 0;
  const span = historySpan(history);
  setText(page.historyTitle, ready && history.length > 0 ? span.title : 'History');

  page.readings.replaceChildren(
    ...historyRows(history).map(([ago, level]) => {
      const row = document.createElement('tr');
      const when = document.createElement('td');
      when.textContent = formatAgo(ago);
      const value = document.createElement('td');
      value.textContent = formatPercent(level);
      row.append(when, value);
      return row;
    }),
  );

  const width = page.chart.clientWidth;
  if (!enough || width <= 0) {
    drawn?.svg.remove();
    drawn = null;
    return;
  }
  const { height, top, bottom, left, right } = CHART;
  const plotW = width - left - right;
  const plotH = height - top - bottom;
  const x = (/** @type {number} */ ago) => left + plotW * (1 - ago / span.seconds);
  const y = (/** @type {number} */ level) => top + plotH * (1 - level / 100);
  const svg = /** @type {SVGSVGElement} */ (
    svgElement('svg', { class: 'chart-svg', width, height, viewBox: `0 0 ${width} ${height}` })
  );
  svg.setAttribute('aria-hidden', 'true');
  svg.setAttribute('focusable', 'false');

  // Hairline gridlines at 0, 50 and 100 %, on whole pixels.
  for (const level of [0, 50, 100]) {
    const gy = Math.round(y(level)) + 0.5;
    svg.append(svgElement('line', { class: 'chart-grid', x1: left, x2: width - right, y1: gy, y2: gy }));
  }

  const runs = historyRuns(history).map((run) =>
    run.map(([ago, level]) => ({ x: x(ago), y: y(level), ago, level })),
  );
  const path = (/** @type {{ x: number, y: number }[]} */ run) =>
    run.map((p, i) => `${i ? 'L' : 'M'}${p.x.toFixed(1)},${p.y.toFixed(1)}`).join('');
  // A wash under the line, then the warning levels over it, then the line.
  for (const run of runs) {
    if (run.length < 2) continue;
    const base = y(0).toFixed(1);
    const area = `${path(run)}L${run[run.length - 1].x.toFixed(1)},${base}L${run[0].x.toFixed(1)},${base}Z`;
    svg.append(svgElement('path', { class: 'chart-area', d: area }));
  }
  const { lowThreshold: low, criticalThreshold: critical } = current.settings;
  for (const level of [low, critical]) {
    svg.append(svgElement('line', { class: 'chart-ref', x1: left, x2: width - right, y1: y(level), y2: y(level) }));
  }
  for (const run of runs) {
    if (run.length >= 2) svg.append(svgElement('path', { class: 'chart-line', d: path(run) }));
    // A reading alone between gaps is a dot.
    else svg.append(svgElement('circle', { class: 'chart-point', cx: run[0].x, cy: run[0].y, r: 2 }));
  }
  const points = runs.flat();
  const last = points[points.length - 1];
  svg.append(svgElement('circle', { class: 'chart-dot', cx: last.x, cy: last.y, r: 4 }));

  // The warning levels' name and numbers, at their right end: above the low line, or
  // below the critical one when the low line is near the top.
  const above = y(low) - top >= 14;
  svg.append(
    svgText(`Warnings at ${formatPercent(low)} and ${formatPercent(critical)}`, {
      class: 'chart-ref-label',
      x: width - right,
      y: above ? y(low) - 5 : y(critical) + 13,
      'text-anchor': 'end',
    }),
  );
  for (const level of [0, 50, 100]) {
    svg.append(
      svgText(formatPercent(level), {
        class: 'chart-axis',
        x: left - 7,
        y: Math.round(y(level)) + 4,
        'text-anchor': 'end',
      }),
    );
  }
  for (let i = 0; i <= span.ticks; i++) {
    const ago = span.seconds * (1 - i / span.ticks);
    const anchor = i === 0 ? 'start' : i === span.ticks ? 'end' : 'middle';
    svg.append(
      svgText(formatAgo(ago), { class: 'chart-axis', x: x(ago), y: height - 6, 'text-anchor': anchor }),
    );
  }

  const cross = /** @type {SVGGElement} */ (svgElement('g', { class: 'chart-cross', visibility: 'hidden' }));
  cross.append(svgElement('line', { class: 'chart-cross-line', x1: 0, x2: 0, y1: top, y2: top + plotH }));
  cross.append(svgElement('circle', { class: 'chart-dot', cx: 0, cy: 0, r: 4 }));
  svg.append(cross);

  drawn?.svg.remove();
  page.chart.prepend(svg);
  drawn = { svg, cross, points };
  const lowest = Math.min(...history.map(([, level]) => level));
  page.chart.setAttribute(
    'aria-label',
    `Battery, ${span.title.toLowerCase()}: from ${formatPercent(history[0][1])} to ${formatPercent(
      last.level,
    )}, lowest ${formatPercent(lowest)}.`,
  );
  showCross();
}

/** Shows the crosshair and its tooltip where `crossAt` says, or hides them. */
function showCross() {
  if (!drawn || !crossAt) {
    drawn?.cross.setAttribute('visibility', 'hidden');
    page.chartTip.hidden = true;
    return;
  }
  const { points, cross } = drawn;
  let index;
  if ('x' in crossAt) {
    // The reading nearest the pointer's x: aim at a time, not at a 2 px line.
    const px = crossAt.x;
    index = 0;
    for (let i = 1; i < points.length; i++) {
      if (Math.abs(points[i].x - px) < Math.abs(points[index].x - px)) index = i;
    }
  } else {
    index = Math.max(0, points.length - 1 - crossAt.fromEnd);
  }
  const point = points[index];
  const line = /** @type {SVGLineElement} */ (cross.querySelector('line'));
  line.setAttribute('x1', String(point.x));
  line.setAttribute('x2', String(point.x));
  const dot = /** @type {SVGCircleElement} */ (cross.querySelector('circle'));
  dot.setAttribute('cx', String(point.x));
  dot.setAttribute('cy', String(point.y));
  cross.setAttribute('visibility', 'visible');

  setText(/** @type {HTMLElement} */ (page.chartTip.querySelector('.chart-tip-value')), formatPercent(point.level));
  setText(/** @type {HTMLElement} */ (page.chartTip.querySelector('.chart-tip-when')), formatAgo(point.ago));
  page.chartTip.hidden = false;
  // Beside the crosshair, on whichever side has room.
  const tipWidth = page.chartTip.offsetWidth;
  const width = page.chart.clientWidth;
  const leftSide = point.x + 10 + tipWidth > width;
  page.chartTip.style.left = `${leftSide ? point.x - 10 - tipWidth : point.x + 10}px`;
}

page.chart.addEventListener('pointermove', (e) => {
  crossAt = { x: e.clientX - page.chart.getBoundingClientRect().left };
  showCross();
});
page.chart.addEventListener('pointerleave', () => {
  crossAt = null;
  showCross();
});
// The same readout from the keyboard: the latest reading on focus, the arrows step.
page.chart.addEventListener('focus', () => {
  crossAt = { fromEnd: 0 };
  showCross();
});
page.chart.addEventListener('blur', () => {
  crossAt = null;
  showCross();
});
page.chart.addEventListener('keydown', (e) => {
  if (!drawn) return;
  const count = drawn.points.length;
  const at = crossAt && 'fromEnd' in crossAt ? crossAt.fromEnd : 0;
  const step = { ArrowLeft: 1, ArrowRight: -1, Home: count, End: -count }[e.key];
  if (step === undefined) return;
  e.preventDefault();
  crossAt = { fromEnd: Math.min(count - 1, Math.max(0, at + step)) };
  showCross();
});
// Redraw at the new width when the window is resized (window mode).
let chartWidth = 0;
new ResizeObserver(() => {
  const width = page.chart.clientWidth;
  if (width > 0 && width !== chartWidth) {
    chartWidth = width;
    drawChart();
  }
}).observe(page.chart);

// ---- settings ----

const NUMBER_FIELDS = /** @type {const} */ (['lowThreshold', 'criticalThreshold', 'intervalSecs']);
const FLAG_FIELDS = /** @type {const} */ (['notifications', 'popup', 'pillMoments', 'showBuiltIn']);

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

/** Whether the shape is the open panel, not the notch or pill. */
const isOpen = () => els.island.classList.contains('open');

let settling = false;
let settleAgain = false;

/** Brings the shape and the window in line with what Rust last asked for (the panel or
 * the pill) and with the content, one change at a time. It grows the window before the
 * shape grows, and shrinks it after the shape has shrunk, so the window never changes
 * size during an animation and the shape never reaches past its edge. */
async function settle() {
  if (mode !== 'island') return;
  if (settling) {
    settleAgain = true;
    return;
  }
  settling = true;
  try {
    do {
      settleAgain = false;
      if (closing) return;
      if (wantOpen) await growOrFit();
      else await shrinkIntoPill();
    } while (settleAgain && !closing);
  } finally {
    settling = false;
  }
}

/** Opens the shape out of the notch or pill, or follows the content once it is open.
 * Stops when Rust changes its mind; `settle` goes on from there. */
async function growOrFit() {
  const target = contentHeight();
  if (!isOpen()) {
    await resizeWindow(target + padding());
    if (!wantOpen || closing) return;
    setShapeHeight(target);
    // The transition starts from the collapsed shape, even if it was never drawn.
    void els.island.offsetWidth;
    els.island.classList.add('open');
    await shapeSettled();
  } else if (target > shapeHeight) {
    await resizeWindow(target + padding());
    if (!wantOpen || closing) return;
    setShapeHeight(target);
    await shapeSettled();
  } else if (target < shapeHeight) {
    setShapeHeight(target);
    await shapeSettled();
    if (!wantOpen || closing) return;
    await resizeWindow(target + padding());
  }
}

/** Resolves once the shape has shrunk into the pill. */
let shrunk = Promise.resolve();

/** Starts shrinking the shape into the pill, at once, even halfway through growing or
 * fitting: the window is already big enough, and the transition turns around. */
function startShrink() {
  if (!isOpen()) return;
  shrunk = shapeSettled();
  els.island.classList.remove('open');
}

/** Shrinks the shape into the pill, then tells Rust, which makes the window the pill's
 * size and lets clicks beside the pill through. */
async function shrinkIntoPill() {
  startShrink();
  await shrunk;
  if (wantOpen || closing) return;
  if (reportedTurn === collapseTurn) return;
  reportedTurn = collapseTurn;
  // Rust sizes the window from here: the next open asks for its height again.
  windowHeight = 0;
  // The next open starts at the device list, as a fresh one did.
  showView('devices');
  try {
    await api.islandShrunk(collapseTurn);
  } catch (e) {
    console.error('island_shrunk failed', e);
  }
}

// ---- the pill's reading, and its moments ----

const pill = {
  root: $('pill-reading'),
  icon: /** @type {SVGUseElement} */ ($('pill-reading').querySelector('.pill-icon use')),
  name: /** @type {HTMLElement} */ ($('pill-reading').querySelector('.pill-name')),
  value: /** @type {HTMLElement} */ ($('pill-reading').querySelector('.pill-value')),
};

/** Beside a notch, each side of the pill at rest, in px: room for an icon or "100 %". */
const EAR = 44;
/** The widest a moment makes the pill, and each side beside a notch. */
const MOMENT_MAX_W = 360;
const MOMENT_MAX_EAR = 130;
/** How long the pill says each moment, and how long its text takes to fade. */
const MOMENT_MS = 4000;
const SWAP_MS = 110;
/** From IslandInfo: whether the pill sits around a camera notch, and the notch's or
 * plain pill's size. */
let hasNotch = false;
let notchW = 0;
let notchH = 0;

/** Set once the island first shrank into the pill: before, the shape is the notch or
 * plain pill it grows out of. */
let pillEver = false;
/** The pill's width as drawn, and as last told to Rust. */
let pillWidth = 0;
let reportedPillWidth = 0;
/** What the pill shows at rest. @type {import('./shared.js').PillReading | null} */
let reading = null;
/** Moments waiting to be said, oldest first. @type {import('./shared.js').Moment[]} */
let moments = [];
/** Counts runs of moments, so one cut short by an open stops. */
let momentRun = 0;
/** A moment is on show. */
let saying = false;

const sleep = (/** @type {number} */ ms) => new Promise((resolve) => setTimeout(resolve, ms));

function renderPill(/** @type {import('./shared.js').Snapshot} */ snapshot) {
  if (mode !== 'island') return;
  reading = pillReading(snapshot);
  if (isPill()) els.island.setAttribute('aria-label', pillLabel());
  if (pillEver && !saying) showReading();
}

/** The pill's name for screen readers: what it does, then what it shows. */
function pillLabel() {
  return reading ? `Open Plug Me Maybe, ${reading.spoken}` : 'Open Plug Me Maybe';
}

function setTone(/** @type {import('./shared.js').Tone} */ tone) {
  for (const each of ['plain', 'low', 'critical', 'charging']) {
    pill.root.classList.toggle(`tone-${each}`, each === tone);
  }
}

/** The pill at rest: its reading, at its rest width. Around a notch, the icon goes
 * left of it and the level right of it. `now`: tell Rust the width at once. */
function showReading(now = false) {
  if (!reading) return;
  pill.root.classList.remove('moment');
  setTone(reading.tone);
  pill.icon.setAttribute('href', `#${reading.icon}`);
  setText(pill.name, reading.name);
  setText(pill.value, hasNotch ? reading.short : reading.value);
  setPillWidth(hasNotch && !reading.empty ? notchW + 2 * EAR : notchW, now);
}

/** A moment: "Mouse is critical · 8 %", or around a notch "Mouse" left of it and
 * "Critical · 8 %" right of it. The pill grows to fit, up to a limit. */
function showMoment(/** @type {import('./shared.js').Moment} */ moment) {
  const content = momentContent(moment, current);
  pill.root.classList.add('moment');
  setTone(content.tone);
  pill.icon.setAttribute('href', `#${content.icon}`);
  if (hasNotch) {
    setText(pill.name, content.name);
    setText(pill.value, [capitalize(content.state), content.value].filter(Boolean).join(' · '));
  } else {
    setText(pill.name, `${content.name} is ${content.state}`);
    setText(pill.value, content.value);
  }
  // As wide as its text, measured as laid out (the name is cut short past the limit).
  const icon = 14;
  const gap = 6;
  const left = icon + (pill.name.textContent ? gap + pill.name.scrollWidth : 0);
  const right = pill.value.textContent ? pill.value.scrollWidth : 0;
  if (hasNotch) {
    const side = Math.min(MOMENT_MAX_EAR, Math.max(EAR, Math.max(left, right) + 20));
    setPillWidth(notchW + 2 * side);
  } else {
    setPillWidth(Math.min(MOMENT_MAX_W, Math.max(notchW, left + (right ? gap + right : 0) + 28)));
  }
}

/** Draws the pill `width` wide (CSSOM, allowed by the CSP), and tells Rust how much of
 * the window takes clicks: a wider pill at once, a narrower one once it has shrunk, or
 * at once when `now` (the island is shrinking into it, and Rust sizes the window when
 * it has). */
function setPillWidth(/** @type {number} */ width, now = false) {
  const w = Math.round(width);
  if (w === pillWidth) {
    if (now) reportPillWidth(w);
    return;
  }
  const wider = w > pillWidth || now;
  pillWidth = w;
  const style = els.root.style;
  style.setProperty('--pill-w', `${w}px`);
  // Wider than a notch, its ends are round; the notch alone keeps its tighter corners.
  style.setProperty('--pill-r', hasNotch && w <= notchW ? 'var(--notch-r)' : `${notchH / 2}px`);
  if (wider) reportPillWidth(w);
  else void pillSettled().then(() => pillWidth === w && reportPillWidth(w));
}

function reportPillWidth(/** @type {number} */ w) {
  if (w === reportedPillWidth) return;
  reportedPillWidth = w;
  api.islandPillWidth(w).catch((e) => console.error('island_pill_width failed', e));
}

/** Resolves once the pill has reached its new width. */
function pillSettled() {
  return reducedMotion.matches ? Promise.resolve() : transitionEnd(els.island, ['width'], 600);
}

/** Fades the pill's text out, changes it, and fades it back in. */
async function swapReading(/** @type {() => void} */ change) {
  if (reducedMotion.matches) {
    change();
    return;
  }
  pill.root.classList.remove('shown');
  await sleep(SWAP_MS);
  change();
  if (isPill()) pill.root.classList.add('shown');
}

/** Rust's pill-moment: the pill says each moment for a few seconds, in order, then
 * goes back to its reading. Only the pill does; an open island already shows it all. */
function onMoments(/** @type {import('./shared.js').Moment[]} */ list) {
  if (!isPill() || !current?.settings.pillMoments) return;
  moments.push(...list);
  // A burst is said in order, but no more than three wait.
  if (moments.length > 3) moments.splice(0, moments.length - 3);
  if (!saying) void sayMoments();
}

async function sayMoments() {
  const run = ++momentRun;
  saying = true;
  while (moments.length > 0 && run === momentRun && isPill()) {
    const moment = /** @type {import('./shared.js').Moment} */ (moments.shift());
    await swapReading(() => showMoment(moment));
    await sleep(MOMENT_MS);
  }
  if (run !== momentRun) return; // cut short: whatever cut it handles the rest
  saying = false;
  if (isPill()) await swapReading(showReading);
}

/** The island opens: no more moments, and the reading goes. */
function stopMoments() {
  momentRun++;
  moments = [];
  saying = false;
  pill.root.classList.remove('shown');
}

/** @param {import('./shared.js').IslandInfo | null} info */
function setMode(info) {
  mode = info?.mode === 'island' ? 'island' : 'window';
  document.body.classList.toggle('window-mode', mode === 'window');
  // The shape may show from here on (island.css hides it until then).
  document.body.classList.add('ready');
  if (!info || mode !== 'island') return;
  maxHeight = info.maxH;
  hasNotch = info.hasNotch;
  notchW = info.notchW;
  notchH = info.notchH;
  document.body.classList.toggle('has-notch', hasNotch);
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

// ---- the pill and closing ----

/** Island mode, shrunk into the pill or shrinking: a click or Enter opens it again. */
const isPill = () => mode === 'island' && !wantOpen && !closing;

/** The pill: the content is out of reach (no focus, no clicks, hidden from screen
 * readers), and the shape itself is a button that opens the island again. */
function setPill(/** @type {boolean} */ on) {
  els.island.classList.toggle('pill', on);
  els.inner.inert = on;
  if (on) {
    els.island.setAttribute('role', 'button');
    els.island.setAttribute('aria-label', pillLabel());
    els.island.removeAttribute('aria-labelledby');
  } else {
    els.island.setAttribute('role', 'dialog');
    els.island.setAttribute('aria-labelledby', 'app-title');
    els.island.removeAttribute('aria-label');
  }
}

// Every trigger goes through Rust, which answers with island-collapse, island-expand
// or island-close, so the tray, the page and the OS share one path.

/** Esc, or a click on the transparent padding: into the pill. */
function requestCollapse() {
  if (!closing) api.islandCollapse().catch((e) => console.error('collapse failed', e));
}

/** A click on the pill, or Enter or Space while it has the focus: open it again. */
function requestExpand() {
  if (!closing) api.islandExpand().catch((e) => console.error('expand failed', e));
}

/** The close button or Cmd+W / Ctrl+W. The close goes through Rust (CloseRequested),
 * which keeps the island: it answers with island-collapse, as for Esc. A window, which
 * has no pill, gets island-close and closes. */
function requestClose() {
  if (!closing) api.closeWindow().catch((e) => console.error('close failed', e));
}

/** Rust's island-collapse: save a pending edit and shrink into the pill, which stays. */
function onCollapse(/** @type {number} */ turn) {
  if (closing) return;
  // The page couldn't start (window mode as a fallback): it has no pill to shrink into.
  // Rust makes the window the pill's size anyway, and the next expand makes room again.
  if (mode !== 'island') return;
  wantOpen = false;
  collapseTurn = turn;
  setPill(true);
  // The pill's reading, at its width, fading in once the shape has shrunk.
  pillEver = true;
  if (!saying) showReading(true);
  els.island.focus({ preventScroll: true });
  startShrink();
  void shrunk.then(() => {
    if (isPill()) pill.root.classList.add('shown');
  });
  void savePending().then(() => {
    // An invalid edit is dropped, as a close drops it: the next open shows what's saved.
    if (!wantOpen && saved) {
      fillForm(saved);
      showSettingsError();
    }
  });
  void settle();
}

/** Rust's island-expand: grow out of the pill again, on the screen it is on now. */
function onExpand(/** @type {import('./shared.js').IslandInfo | null} */ info) {
  if (closing) return;
  if (mode !== 'island') {
    // The page couldn't start: make room for its message again, as at the start.
    api.islandResize(FALLBACK_HEIGHT).catch(() => {});
    return;
  }
  if (info?.mode === 'island') setMode(info);
  wantOpen = true;
  stopMoments();
  setPill(false);
  els.island.focus({ preventScroll: true });
  if (!isOpen() && reportedTurn !== collapseTurn) {
    // Still shrinking, so the window is still the panel's size: turn around at once.
    els.island.classList.add('open');
  } else {
    // Ask for the height even if it looks unchanged: Rust sized the window for the pill.
    windowHeight = 0;
  }
  void settle();
}

/** Rust's island-close: save a pending edit, shrink back into the notch or pill, then
 * close the window. Rust destroys it anyway if this takes longer than 800 ms. */
async function onClose() {
  if (closing) return;
  closing = true;
  await savePending();
  if (mode === 'island' && isOpen()) {
    // With reduced motion the shape changes at once.
    const ended = reducedMotion.matches
      ? Promise.resolve()
      : transitionEnd(els.island, ['height'], 450);
    els.island.classList.remove('open');
    await ended;
  }
  await api.closeWindow();
}

els.close.addEventListener('click', requestClose);
els.island.addEventListener('click', () => {
  if (isPill()) requestExpand();
});

// Esc shrinks the island into its pill, in Settings too; a window, which has no pill,
// closes. Cmd+W / Ctrl+W do what the close button does: as a tray app it has no menu
// bar to provide Cmd+W on macOS. Enter or Space open the pill when it has the focus.
document.addEventListener('keydown', (e) => {
  const closeShortcut = (e.metaKey || e.ctrlKey) && !e.altKey && e.key.toLowerCase() === 'w';
  if (closeShortcut) {
    e.preventDefault();
    requestClose();
  } else if (e.key === 'Escape') {
    e.preventDefault();
    if (mode !== 'island') requestClose();
    else if (!isPill()) requestCollapse();
  } else if ((e.key === 'Enter' || e.key === ' ') && isPill()) {
    e.preventDefault();
    requestExpand();
  }
});

// A click on the transparent padding around the open island shrinks it into the pill.
document.addEventListener('mousedown', (e) => {
  if (
    mode === 'island' &&
    wantOpen &&
    (e.target === document.body || e.target === document.documentElement)
  ) {
    requestCollapse();
  }
});

// ---- start ----

async function init() {
  // Listen first so no update is missed between the calls.
  await onDevicesUpdated(render);
  await onIslandClose(onClose);
  await onIslandCollapse(onCollapse);
  await onIslandExpand(onExpand);
  await onPillMoment(onMoments);
  const snapshot = await api.getState();
  setMode(snapshot.island);
  saved = snapshot.settings;
  fillForm(snapshot.settings);
  render(snapshot);
  // Into the island, so Tab starts at its header and screen readers land in it.
  els.island.focus({ preventScroll: true });

  if (mode === 'island') await settle();
  else els.island.classList.add('open');
  // Follow the content as it changes: rows come and go, banners appear, Settings.
  const observer = new ResizeObserver(() => void settle());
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
  api.islandResize(FALLBACK_HEIGHT).catch(() => {});
});
