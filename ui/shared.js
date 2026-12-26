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
  pillMoment: 'pill-moment',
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
 *             minutesLeft: number | null, charge: Charge | null, muted: boolean,
 *             depth: number }} DeviceView
 * @typedef {{ source: SourceKind, message: string }} Problem
 * @typedef {{ lowThreshold: number, criticalThreshold: number, intervalSecs: number,
 *             notifications: boolean, popup: boolean, pillMoments: boolean,
 *             showBuiltIn: boolean, mutedDevices: string[] }} Settings
 * @typedef {'low' | 'critical' | 'charging' | 'charged'} MomentKind
 * @typedef {{ deviceId: string, name: string, kind: MomentKind, battery: number | null,
 *             coarse: Coarse | null }} Moment
 * @typedef {{ history: [number, number][], snoozedFor: number | null,
 *             checkedAgo: number | null }} DeviceDetails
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
  /** Saves settings; resolves to the settings as saved (clamped by the backend). The
   * muted devices are left as they are: only `setDeviceMuted` changes them. */
  setSettings: (/** @type {Omit<Settings, 'mutedDevices'>} */ settings) =>
    tauri.core.invoke('set_settings', { settings }),
  /** A device page's battery history (`[seconds ago, level]`, oldest first), how long
   * its snoozed card waits, and how long ago the devices were read.
   * @returns {Promise<DeviceDetails>} */
  deviceDetails: (/** @type {string} */ id) => tauri.core.invoke('device_details', { id }),
  /** Turns a device's warnings off (`muted`) or back on; resolves to the settings as saved.
   * @returns {Promise<Settings>} */
  setDeviceMuted: (/** @type {string} */ id, /** @type {boolean} */ muted) =>
    tauri.core.invoke('set_device_muted', { id, muted }),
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
  /** Tells Rust how wide the pill is drawn now, so only that much of its window takes
   * clicks (Windows, X11). */
  islandPillWidth: (/** @type {number} */ width) =>
    tauri.core.invoke('island_pill_width', { width }),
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

/** Calls `callback(moments)` when the pill should say something for a few seconds. */
export function onPillMoment(/** @type {(m: Moment[]) => void} */ callback) {
  return tauri.event.listen(EVENTS.pillMoment, (event) => callback(event.payload));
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

/** The low or critical device with the lowest battery that needs a warning (not
 * charging, not muted); the first one on a tie. Mirrors tray.rs. */
export function mostUrgent(/** @type {DeviceView[]} */ devices) {
  /** @type {DeviceView | null} */
  let lowest = null;
  for (const device of devices) {
    if (device.level !== 'low' && device.level !== 'critical') continue;
    if (device.charge || device.muted) continue;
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

// ---- the device page ----

/** A component's own level, by the same thresholds as a device's. */
export function componentLevel(
  /** @type {number} */ value,
  /** @type {Pick<Settings, 'lowThreshold' | 'criticalThreshold'>} */ settings,
) {
  /** @type {Level} */
  const level =
    value <= settings.criticalThreshold ? 'critical' : value <= settings.lowThreshold ? 'low' : 'ok';
  return level;
}

/** A device's components in the order Left, Right, Case, then the rest by name. */
export function componentsInOrder(/** @type {DeviceView} */ device) {
  return Object.keys(device.components)
    .sort((a, b) => {
      const ia = COMPONENT_ORDER.indexOf(a);
      const ib = COMPONENT_ORDER.indexOf(b);
      return (ia < 0 ? 99 : ia) - (ib < 0 ? 99 : ib) || a.localeCompare(b);
    })
    .map((name) => /** @type {[string, number]} */ ([name, device.components[name]]));
}

/** What a USB device's id says, `usb:VVVV:PPPP@<bus>-<port chain>`: its vendor and
 * product IDs, and the bus and ports when the OS gave them (a bus only when it is a
 * number). `null` for any other id, and for a device behind a receiver, whose IDs are
 * its receiver's. */
export function parseUsbId(/** @type {string} */ id) {
  const match = /^usb:([0-9A-F]{4}):([0-9A-F]{4})(?:@([^/]*))?$/.exec(id);
  if (!match) return null;
  const at = /^(.*)-(\d+(?:\.\d+)*)$/.exec(match[3] ?? '');
  const bus = at && /^\d+$/.test(at[1]) ? String(Number(at[1])) : null;
  const ports = at ? at[2].split('.').map(Number) : [];
  return { vendor: match[1], product: match[2], bus, ports };
}

/** "Bus 1 · port 2", "port 3 on a hub (port 1)", or "" when the OS gave no ports. */
export function portText(/** @type {{ bus: string | null, ports: number[] }} */ usb) {
  if (usb.ports.length === 0) return '';
  const last = usb.ports[usb.ports.length - 1];
  const hubs = usb.ports.slice(0, -1);
  let port = `port ${last}`;
  if (hubs.length === 1) port += ` on a hub (port ${hubs[0]})`;
  else if (hubs.length > 1) port += ` on a hub (ports ${hubs.join(' › ')})`;
  return usb.bus ? `Bus ${usb.bus} · ${port}` : port.charAt(0).toUpperCase() + port.slice(1);
}

/** Where a device and its level were read, in words. */
export function sourceText(/** @type {string} */ source, /** @type {string} */ platform) {
  switch (source) {
    case 'iokit':
      return 'macOS Bluetooth (IOKit)';
    case 'system_profiler':
      return 'macOS System Information';
    case 'bluez':
      return 'BlueZ, Linux’s Bluetooth';
    case 'windows':
      return 'Windows Bluetooth';
    case 'usb':
      return platform === 'linux' ? 'USB, levels from the kernel' : 'USB';
    case 'hedgehog-case':
      return 'Its receiver’s reports';
    case 'demo':
      return 'Demo data';
    default:
      return source;
  }
}

/** "now", "12 min ago", "1 h 20 min ago". */
export function formatAgo(/** @type {number} */ seconds) {
  if (seconds < 60) return 'now';
  const minutes = Math.round(seconds / 60);
  if (minutes < 60) return `${minutes}${NBSP}min ago`;
  const hours = Math.floor(minutes / 60);
  const rest = minutes % 60;
  return rest === 0 ? `${hours}${NBSP}h ago` : `${hours}${NBSP}h ${rest}${NBSP}min ago`;
}

/** The spans a history chart can cover, in seconds, each with its axis ticks. */
const SPANS = Object.freeze([
  { seconds: 1800, title: 'Last 30 minutes', ticks: 2 },
  { seconds: 3600, title: 'Last hour', ticks: 2 },
  { seconds: 7200, title: 'Last 2 hours', ticks: 2 },
  { seconds: 3 * 3600, title: 'Last 3 hours', ticks: 3 },
  { seconds: 6 * 3600, title: 'Last 6 hours', ticks: 3 },
  { seconds: 12 * 3600, title: 'Last 12 hours', ticks: 3 },
  { seconds: 24 * 3600, title: 'Last 24 hours', ticks: 3 },
]);

/** The shortest span that holds the whole `history` (`[seconds ago, level]`, oldest
 * first), up to a day. */
export function historySpan(/** @type {[number, number][]} */ history) {
  const oldest = history.length > 0 ? history[0][0] : 0;
  return SPANS.find((span) => span.seconds >= oldest) ?? SPANS[SPANS.length - 1];
}

/** The history's points split where readings stop for a while (the device was away),
 * so the chart doesn't draw a line across the gap: more than 3 typical steps, and at
 * least 10 minutes. */
export function historyRuns(/** @type {[number, number][]} */ history) {
  const steps = history
    .slice(1)
    .map((point, i) => history[i][0] - point[0])
    .sort((a, b) => a - b);
  const typical = steps.length > 0 ? steps[Math.floor(steps.length / 2)] : 0;
  const gap = Math.max(600, 3 * typical);
  /** @type {[number, number][][]} */
  const runs = [];
  history.forEach((point, i) => {
    if (i === 0 || history[i - 1][0] - point[0] > gap) runs.push([]);
    runs[runs.length - 1].push(point);
  });
  return runs;
}

/** Up to `count` of the history's readings, evenly spread and newest first, with the
 * oldest and the latest always in: the chart's table. */
export function historyRows(/** @type {[number, number][]} */ history, count = 12) {
  if (history.length <= count) return [...history].reverse();
  const picked = new Set();
  for (let i = 0; i < count; i++) picked.add(Math.round((i * (history.length - 1)) / (count - 1)));
  return [...picked].sort((a, b) => b - a).map((i) => history[i]);
}

// ---- the pill ----

/**
 * @typedef {'plain' | 'low' | 'critical' | 'charging'} Tone
 * @typedef {{ icon: string, tone: Tone, name: string, value: string, short: string,
 *             spoken: string, empty: boolean }} PillReading
 */

/** A device's level as the pill shows it: "18 %", or the word it reports. */
function pillValue(/** @type {DeviceView} */ device) {
  return device.coarse ? coarseLabel(device.coarse) : formatPercent(device.effective);
}

/** The device with the lowest level among `devices`; the first one on a tie. */
function lowestOf(/** @type {DeviceView[]} */ devices) {
  /** @type {DeviceView | null} */
  let lowest = null;
  for (const device of devices) {
    if (lowest === null || (device.effective ?? 100) < (lowest.effective ?? 100)) lowest = device;
  }
  return lowest;
}

/** @returns {PillReading} */
function deviceReading(/** @type {DeviceView} */ device, /** @type {Tone} */ tone) {
  const value = pillValue(device);
  const state = tone === 'plain' ? '' : tone;
  const spoken = device.coarse
    ? [device.name, value.toLowerCase(), tone === 'charging' ? 'charging' : ''].filter(Boolean).join(', ')
    : `${device.name} ${value}${state ? `, ${state}` : ''}`;
  return {
    icon: tone === 'charging' ? 'i-bolt' : iconFor(device),
    tone,
    name: device.name,
    value,
    short: value,
    spoken,
    empty: false,
  };
}

/** What the pill shows at rest: the device that needs charging most (its icon amber or
 * red), else the lowest one charging (a green bolt), else the lowest battery, else the
 * plug and how many devices there are. Devices whose warnings are off are left out.
 * `short` is the value alone, for beside a notch; `spoken` is for screen readers. */
export function pillReading(/** @type {Snapshot} */ s) {
  const devices = s.devices.filter((device) => !device.muted);
  const urgent = mostUrgent(devices);
  if (urgent) return deviceReading(urgent, urgent.level === 'critical' ? 'critical' : 'low');
  const withLevel = devices.filter((device) => device.effective != null);
  const charging = lowestOf(withLevel.filter((device) => device.charge === 'charging'));
  if (charging) return deviceReading(charging, 'charging');
  const lowest = lowestOf(withLevel);
  if (lowest) return deviceReading(lowest, 'plain');
  const count = s.devices.length;
  const text = count === 1 ? '1 device' : `${count} devices`;
  return {
    icon: 'i-plug',
    tone: 'plain',
    name: '',
    value: s.hasRead ? text : 'Checking…',
    short: s.hasRead ? String(count) : '…',
    spoken: s.hasRead ? text : 'checking devices',
    empty: s.hasRead && count === 0,
  };
}

/** What the pill says about a moment: the device's icon in the level's colour, or a
 * green bolt; its name; what happened ("critical", "charging"…); and its level, left
 * out for a level given as a word, which the state already says. */
export function momentContent(/** @type {Moment} */ moment, /** @type {Snapshot | null} */ s) {
  const device = s?.devices.find((d) => d.id === moment.deviceId);
  const charging = moment.kind === 'charging' || moment.kind === 'charged';
  /** @type {Tone} */
  const tone = charging ? 'charging' : moment.kind === 'critical' ? 'critical' : 'low';
  return {
    icon: charging ? 'i-bolt' : device ? iconFor(device) : 'i-plug',
    tone,
    name: moment.name,
    state: moment.kind,
    value: moment.coarse || moment.battery == null ? '' : formatPercent(moment.battery),
  };
}
