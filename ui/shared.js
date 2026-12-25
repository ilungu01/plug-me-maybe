// The frontend ↔ backend contract and shared formatting.
// Mirrors src-tauri/src/commands.rs: commands, events and payload shapes live here
// and nowhere else in ui/, so a later move to a framework only replaces the views.

const tauri = window.__TAURI__;

export const EVENTS = Object.freeze({
  devicesUpdated: 'devices-updated',
  alertUpdated: 'alert-updated',
});

/**
 * @typedef {'ok' | 'low' | 'critical'} Level
 * @typedef {'usb' | 'bluetooth'} Transport
 * @typedef {keyof typeof KIND_LABELS} Kind
 * @typedef {'critical' | 'low' | 'normal' | 'high' | 'full'} Coarse
 * @typedef {{ id: string, name: string, transport: Transport, kinds: Kind[],
 *             receiver: boolean, parent: string | null, battery: number | null,
 *             coarse: Coarse | null, components: Record<string, number>, source: string,
 *             effective: number | null, level: Level | null,
 *             minutesLeft: number | null, depth: number }} DeviceView
 * @typedef {{ source: 'usb' | 'bluetooth' | 'demo', message: string }} Problem
 * @typedef {{ lowThreshold: number, criticalThreshold: number, intervalSecs: number,
 *             notifications: boolean, popup: boolean, macosSystemProfiler: boolean }} Settings
 * @typedef {{ devices: DeviceView[], settings: Settings, problems: Problem[],
 *             hasRead: boolean, paused: boolean, demo: boolean,
 *             platform: string }} Snapshot
 * @typedef {{ deviceId: string, level: Level, battery: number,
 *             title: string, message: string }} AlertCard
 */

export const api = Object.freeze({
  /** @returns {Promise<Snapshot>} */
  getState: () => tauri.core.invoke('get_state'),
  /** Saves settings; resolves to the settings as saved (clamped by the backend). */
  setSettings: (/** @type {Settings} */ settings) => tauri.core.invoke('set_settings', { settings }),
  refreshNow: () => tauri.core.invoke('refresh_now'),
  /** Closes the calling window (the app keeps running in the tray). */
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

/** "webcam, microphone"; a receiver can carry either, so "mouse or keyboard"; "" when unknown. */
export function kindsText(/** @type {DeviceView} */ device) {
  const labels = device.kinds.map((kind) => KIND_LABELS[kind] ?? kind);
  return labels.join(device.receiver ? ' or ' : ', ');
}

/** "Low", "Normal", … for a level reported only as a word. */
export function coarseLabel(/** @type {Coarse} */ coarse) {
  return coarse.charAt(0).toUpperCase() + coarse.slice(1);
}
