// The frontend ↔ backend contract and shared formatting.
// Mirrors src-tauri/src/commands.rs: commands, events and payload shapes live here
// and nowhere else in ui/, so a later move to a framework only replaces the views.

const tauri = window.__TAURI__;

export const EVENTS = Object.freeze({
  devicesUpdated: 'devices-updated',
  islandClose: 'island-close',
  islandCollapse: 'island-collapse',
  islandExpand: 'island-expand',
  alertUpdated: 'alert-updated',
});

/**
 * @typedef {'ok' | 'low' | 'critical'} Level
 * @typedef {'usb' | 'bluetooth'} Transport
 * @typedef {keyof typeof KIND_LABELS} Kind
 * @typedef {'critical' | 'low' | 'normal' | 'high' | 'full'} Coarse
 * @typedef {'charging' | 'full'} Charge
 * @typedef {{ id: string, name: string, transport: Transport, kinds: Kind[],
 *             receiver: boolean, parent: string | null, battery: number | null,
 *             coarse: Coarse | null, components: Record<string, number>, source: string,
 *             effective: number | null, level: Level | null,
 *             minutesLeft: number | null, charge: Charge | null,
 *             depth: number }} DeviceView
 * @typedef {{ source: SourceKind, message: string }} Problem
 * @typedef {{ lowThreshold: number, criticalThreshold: number, intervalSecs: number,
 *             notifications: boolean, popup: boolean, showBuiltIn: boolean }} Settings
 * @typedef {{ mode: 'island' | 'window', hasNotch: boolean, notchW: number, notchH: number,
 *             menubarH: number, maxH: number }} IslandInfo
 * @typedef {'usb' | 'bluetooth' | 'demo'} SourceKind
 * @typedef {{ devices: DeviceView[], settings: Settings, problems: Problem[],
 *             hasRead: boolean, paused: boolean, demo: boolean,
 *             platform: string, island: IslandInfo | null,
 *             sources: SourceKind[] }} Snapshot
 * @typedef {{ deviceId: string, level: Level, battery: number,
 *             title: string, message: string }} AlertCard
 */

export const api = Object.freeze({
  /** @returns {Promise<Snapshot>} */
  getState: () => tauri.core.invoke('get_state'),
  /** Saves settings; resolves to the settings as saved (clamped by the backend). */
  setSettings: (/** @type {Settings} */ settings) => tauri.core.invoke('set_settings', { settings }),
  refreshNow: () => tauri.core.invoke('refresh_now'),
  /** Asks for an island window `height` logical px tall, padding included. Rust clamps
   * it to the screen and keeps the top centre in place; window mode ignores it. */
  islandResize: (/** @type {number} */ height) => tauri.core.invoke('island_resize', { height }),
  /** Asks to shrink into the pill (Esc, a click on the padding): Rust answers with
   * island-collapse. */
  islandCollapse: () => tauri.core.invoke('island_collapse'),
  /** Asks to open the pill again (a click on it): Rust answers with island-expand. */
  islandExpand: () => tauri.core.invoke('island_expand'),
  /** Tells Rust the shape has shrunk into the pill of collapse `turn`, so it can make
   * the window the pill's size. */
  islandShrunk: (/** @type {number} */ turn) => tauri.core.invoke('island_shrunk', { turn }),
  /** Closes the calling window (the app keeps running in the tray). For the island this
   * starts its close: Rust answers with island-close. */
  closeWindow: () => tauri.window.getCurrentWindow().close(),

  // Alert cards: each acts on the calling card's own alert.
  /** @returns {Promise<AlertCard | null>} */
  getAlert: () => tauri.core.invoke('get_alert'),
  /** Remind me in 30 min (closes the card). */
  snooze: () => tauri.core.invoke('snooze'),
  /** Closes the card. */
  dismissAlert: () => tauri.core.invoke('dismiss_alert'),
});

/** Calls `callback(snapshot)` on every devices-updated event. Resolves to an unlisten function. */
export function onDevicesUpdated(/** @type {(s: Snapshot) => void} */ callback) {
  return tauri.event.listen(EVENTS.devicesUpdated, (event) => callback(event.payload));
}

/** Calls `callback()` when the island should close: save, animate, then `api.closeWindow()`. */
export function onIslandClose(/** @type {() => void} */ callback) {
  return tauri.event.listen(EVENTS.islandClose, () => callback());
}

/** Calls `callback(turn)` when the island should shrink into its pill: save, animate,
 * then `api.islandShrunk(turn)`. */
export function onIslandCollapse(/** @type {(turn: number) => void} */ callback) {
  return tauri.event.listen(EVENTS.islandCollapse, (event) => callback(event.payload));
}

/** Calls `callback(info)` when the pill should grow again, with the screen it's on now. */
export function onIslandExpand(/** @type {(info: IslandInfo) => void} */ callback) {
  return tauri.event.listen(EVENTS.islandExpand, (event) => callback(event.payload));
}

/** Calls `callback(card)` when this card's level or estimate changes. */
export function onAlertUpdated(/** @type {(c: AlertCard) => void} */ callback) {
  return tauri.event.listen(EVENTS.alertUpdated, (event) => callback(event.payload));
}

// Limits mirror settings.rs (LOW_RANGE, CRITICAL_RANGE, INTERVAL_RANGE).
export const LIMITS = Object.freeze({
  lowThreshold: [2, 95],
  criticalThreshold: [1, 94],
  intervalSecs: [30, 900],
});

const NBSP = ' ';

/** "18 %" or "—". */
export function formatPercent(/** @type {number | null} */ value) {
  return value == null ? '—' : `${value}${NBSP}%`;
}

/** Same wording as monitor::format_time_left in Rust. */
export function formatTimeLeft(/** @type {number} */ minutes) {
  if (minutes < 1) return 'less than a minute';
  if (minutes < 90) return `about ${Math.round(minutes)}${NBSP}min`;
  return `about ${(minutes / 60).toFixed(1)}${NBSP}h`;
}

/** "≈ 25 min left". */
export function formatShortTimeLeft(/** @type {number} */ minutes) {
  if (minutes < 1) return `<${NBSP}1${NBSP}min left`;
  if (minutes < 90) return `≈${NBSP}${Math.round(minutes)}${NBSP}min left`;
  return `≈${NBSP}${(minutes / 60).toFixed(1)}${NBSP}h left`;
}

const COMPONENT_ORDER = ['Left', 'Right', 'Case'];

/** "Left 80 % · Right 7 % · Case 55 % · ≈ 25 min left", or "" when there is nothing to add. */
export function detailLine(/** @type {DeviceView} */ device) {
  const names = Object.keys(device.components).sort((a, b) => {
    const ia = COMPONENT_ORDER.indexOf(a);
    const ib = COMPONENT_ORDER.indexOf(b);
    return (ia < 0 ? 99 : ia) - (ib < 0 ? 99 : ib) || a.localeCompare(b);
  });
  const parts = names.map((name) => `${name} ${formatPercent(device.components[name])}`);
  if (device.minutesLeft != null) parts.push(formatShortTimeLeft(device.minutesLeft));
  return parts.join(' · ');
}

/** "Low" / "Critical", or "" when the level needs no warning. Shown as text so the
 * level never depends on color alone. */
export function levelLabel(/** @type {Level | null} */ level) {
  return level === 'low' ? 'Low' : level === 'critical' ? 'Critical' : '';
}

/** "Charging" or "Charged" while a device charges or sits full on power, else "". Its
 * level then needs no warning. */
export function chargeLabel(/** @type {Charge | null} */ charge) {
  return charge === 'charging' ? 'Charging' : charge === 'full' ? 'Charged' : '';
}

/** CSS class for a level; `level-unknown` when there is no data. */
export function levelClass(/** @type {Level | null} */ level) {
  return `level-${level ?? 'unknown'}`;
}

/** What each kind is called, keyed by the names Rust serializes (model::Kind, PLAN §6). */
export const KIND_LABELS = Object.freeze({
  mouse: 'mouse',
  keyboard: 'keyboard',
  keypad: 'keypad',
  touchpad: 'touchpad',
  penTablet: 'pen tablet',
  gamepad: 'game controller',
  joystick: 'joystick',
  remote: 'remote',
  headset: 'headset',
  headphones: 'headphones',
  earbuds: 'earbuds',
  speaker: 'speaker',
  microphone: 'microphone',
  audio: 'audio',
  webcam: 'webcam',
  camera: 'camera',
  storage: 'storage',
  printer: 'printer',
  scanner: 'scanner',
  phone: 'phone',
  computer: 'computer',
  watch: 'watch',
  networkAdapter: 'network adapter',
  securityKey: 'security key',
  cardReader: 'card reader',
  serial: 'serial device',
  display: 'display',
});

/** Each kind's icon group (PLAN §6): the icons in index.html are named after them.
 * Kinds without one get the plug. */
export const KIND_ICONS = Object.freeze({
  mouse: 'mouse',
  touchpad: 'mouse',
  penTablet: 'mouse',
  keyboard: 'keyboard',
  keypad: 'keyboard',
  gamepad: 'gamepad',
  joystick: 'gamepad',
  headset: 'headphones',
  headphones: 'headphones',
  earbuds: 'headphones',
  speaker: 'speaker',
  audio: 'speaker',
  microphone: 'microphone',
  webcam: 'camera',
  camera: 'camera',
  storage: 'storage',
  cardReader: 'storage',
  phone: 'phone',
  watch: 'phone',
  computer: 'computer',
  display: 'computer',
  printer: 'printer',
  scanner: 'printer',
});

/** The id of a row's icon in index.html: a receiver's own; else its first kind's, the
 * one its name is most likely about (a webcam's, not its microphone's); else the plug. */
export function iconFor(/** @type {DeviceView} */ device) {
  if (device.receiver) return 'i-receiver';
  const group = device.kinds.length > 0 ? KIND_ICONS[device.kinds[0]] : undefined;
  return `i-${group ?? 'plug'}`;
}

/** "webcam, microphone"; a receiver can carry either, so "mouse or keyboard"; "" when unknown. */
export function kindsText(/** @type {DeviceView} */ device) {
  const labels = device.kinds.map((kind) => KIND_LABELS[kind] ?? kind);
  return labels.join(device.receiver ? ' or ' : ', ');
}

/** "Low", "Normal", … for a level reported only as a word. */
export function coarseLabel(/** @type {Coarse} */ coarse) {
  return coarse.charAt(0).toUpperCase() + coarse.slice(1);
}

/** The header's one-line summary, e.g. "7 devices · Travel Mouse is low · demo mode". It
 * names the lowest low or critical device, which may be further down the list. */
export function summaryText(/** @type {Snapshot} */ s) {
  if (!s.hasRead) return 'Checking devices…';
  if (s.devices.length === 0 && s.problems.length > 0) return 'Couldn’t read devices';
  const parts = [s.devices.length === 1 ? '1 device' : `${s.devices.length} devices`];
  const urgent = mostUrgent(s.devices);
  if (urgent) parts.push(`${urgent.name} is ${urgent.level === 'critical' ? 'critical' : 'low'}`);
  if (s.paused) parts.push('alerts paused');
  if (s.demo) parts.push('demo mode');
  return parts.join(' · ');
}

/** The low or critical device with the lowest battery that isn't charging; the first one
 * on a tie. */
function mostUrgent(/** @type {DeviceView[]} */ devices) {
  /** @type {DeviceView | null} */
  let lowest = null;
  for (const device of devices) {
    if (device.level !== 'low' && device.level !== 'critical') continue;
    if (device.charge) continue;
    if (lowest === null || (device.effective ?? 100) < (lowest.effective ?? 100)) lowest = device;
  }
  return lowest;
}

/** Splits the devices, already in display order, into the USB and Bluetooth sections. A
 * device behind a receiver stays with its receiver, whatever its own transport. */
export function sections(/** @type {DeviceView[]} */ devices) {
  /** @type {Record<Transport, DeviceView[]>} */
  const out = { usb: [], bluetooth: [] };
  /** @type {Transport} */
  let current = 'usb';
  for (const device of devices) {
    if (device.depth === 0) current = device.transport;
    (out[current] ?? out.bluetooth).push(device);
  }
  return out;
}

/** Whether a source reads the `transport` section: only then can it say "no devices".
 * The demo reads both. */
export function readsSection(/** @type {Snapshot} */ s, /** @type {Transport} */ transport) {
  return s.sources.includes(transport) || s.sources.includes('demo');
}

/** Whether the saved settings already hold every value of `edited`. */
export function sameSettings(/** @type {Settings} */ edited, /** @type {Settings} */ saved) {
  return Object.keys(edited).every(
    (key) =>
      edited[/** @type {keyof Settings} */ (key)] === saved[/** @type {keyof Settings} */ (key)],
  );
}
