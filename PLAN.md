# PLAN v2: Plug Me Maybe, every connected device (Rust + Tauri v2)

You are restructuring **Plug Me Maybe**, a tray app for Linux, macOS and Windows. Today it warns
before connected Bluetooth devices run out of battery. After this plan it shows **every external
device connected to the machine: USB devices (including the device behind a wireless receiver) and
Bluetooth devices**. It keeps the battery alerts, and it opens as a black "island" that grows out of
the top centre of the screen, like the iPhone's Dynamic Island. **Main goal, unchanged: use as few
resources as possible while staying easy to extend.**

The first plan, the battery monitor, is `docs/PLAN-v1.md`, and `docs/DECISIONS.md` records how it
was built. Its phases 1–9 are done. Of its phase 10, the release workflow exists and per-push CI waits
for the user's decision. Its performance measurements and final README move into this plan (§2,
phase 9). Everything already built stays unless this plan changes it. Where this plan and an older
DECISIONS entry disagree, this plan wins; say so in DECISIONS.md.

The platform facts below were checked on 2026-12-23 and 2026-12-24 against Tauri 2.13.1,
tauri-runtime-wry 2.14.0, tao 0.38.0, wry 0.58.2, tray-icon 0.27.0, muda 0.22.3, objc2 0.6.5,
block2 0.6.2, objc2-foundation and objc2-app-kit 0.3.2, windows-sys 0.61.2, zbus 5.19.0 and
nusb 0.2.10, plus the Apple SDK headers and the Linux kernel, BlueZ and systemd sources. Items marked
**VERIFY** couldn't be checked on the development Mac (no notch, no USB or Bluetooth devices
attached, no Windows or Linux machine). Confirm them on hardware or with the user before relying on
them.

### Naming (unchanged)
| Where | Value |
|---|---|
| Display name | `Plug Me Maybe` |
| Repo folder, Cargo package and binary | `plug-me-maybe` |
| Rust crate/lib name | `plug_me_maybe` |
| Tauri `identifier` / bundle id | `com.plugmemaybe.app`. Don't change it: the settings folder, the single-instance lock and the autostart entries depend on it. |

### How to work: a review gate after every phase (mandatory)
This plan is phase 0. Once the user approves it, commit it on `feature/update-plan` as
`[feature] update plan`, together with the move of the old plan to `docs/PLAN-v1.md` and the note at
the top of DECISIONS.md. Then fast-forward `master`.

Work through the phases in §9 one at a time, each on its own branch cut from `master`:
- Branch: `feature/<verb>-<thing>` in kebab-case (the phase table in §9 names each one). Bug fixes
  use `fix/<what>`.
- Commit subject: `[feature] <verb> <thing>`, e.g. `[feature] add usb devices`.

At the end of each phase:
1. Build. Run `cargo fmt`, `cargo clippy --all-targets -- -D warnings` and `cargo test`. Run
   `scripts/check-linux.sh` and `scripts/check-windows.sh`: there is no per-push CI, so they are
   the only check of the other OSes' code. Fix every failure.
2. **Stop. Don't commit, and don't start the next phase.** Leave the changes in the working tree.
3. Post a short review summary:
   - what was done, and any deviation from this plan with the reason;
   - `git status --short` and `git diff --stat`;
   - the test results, and what you couldn't verify;
   - how to try it now (the exact command) and what the user should see;
   - VERIFY items resolved, open questions, and what the next phase does.
4. Wait for the user.
   - If they approve: commit on the phase branch, fast-forward `master` to it, then cut the next
     phase's branch from `master`.
   - If they ask for changes: make them, re-run the checks, post the updated summary and stop again.
   - Never push, squash, amend or rewrite history unless the user asks.

Rules for every phase:
- Record every deviation and every resolved VERIFY in `docs/DECISIONS.md`, in a new section per
  phase ("Device list, phase N: …").
- Never render, save or open images or screenshots to check visuals. Describe what the user should
  look for; they test visuals by hand.
- On the development machine, run nothing that opens USB/HID devices or touches Bluetooth, except
  the read-only listing the app itself does.
- Never log serial numbers or anything that contains them. That includes nusb's `DeviceInfo` with
  `{:?}`, and its `instance_id()`, `parent_instance_id()` and `location_paths()`, which end in the
  serial on Windows. Never log Linux power_supply names or `HID_UNIQ` either; they contain addresses
  or serials.
- Keep I/O and parsing apart: every parser and rule is a pure function, tested with fixtures on
  every OS.

---

## 1. Product requirements

### What the user sees
1. **Tray icon (always present).** A **plug** glyph replaces the battery (§5.3). It gets a small
   mark when a device's battery is low or critical. The tooltip (Windows, macOS) gives a summary.
   The menu lists the devices, those with a battery level first, lowest first.
   - Left-click (macOS, Windows) toggles the island. Linux tray hosts don't report clicks, so there
     the menu's first action, *Open Plug Me Maybe*, is the way in.
   - Right-click opens the menu (§5.3).
2. **The island (only exists while open).** Opening it grows a black shape out of the top centre of
   the screen: out of the camera notch on Macs that have one, and out of a small pill elsewhere. It
   shows:
   - a header with a one-line summary, *Refresh*, a **gear button** for settings and a close
     button. The summary gives the device count and, when a battery is low or critical, names the
     lowest one ("7 devices · Travel Mouse is low"), so it can't be missed when its section is
     further down;
   - a **USB** section, then a **Bluetooth** section. Inside each, the lowest battery comes first,
     as in v1, and the devices without a level follow by name (§3.1). Each row has a kind icon and
     the device's name with its kinds in parentheses, e.g. `HD Webcam (webcam, microphone)`. When
     the device reports a battery level, the row also shows the bar, the %, the "Low"/"Critical" tag
     and the time-left estimate, as today. A battery that only reports a word (Linux, some Logitech
     devices) shows the word. Devices behind a receiver are indented under it;
   - a problem line inside a section when that section's source failed. The other section keeps
     working;
   - the **Settings** section (§1 Settings). The gear button switches the island from the device
     list to it, like a tab, and back.

   It closes on a click outside it, the close button, **Esc**, **⌘W / Ctrl+W**, or another tray
   click. It shrinks back into the notch or pill and is then destroyed.

   Where an island can't work, the same page opens as a normal window instead (§5.1). That happens
   when there is no tray (v1's fallback), and on Linux under Wayland, where apps can't place their
   own windows.
3. **Which devices appear.** Every device has the name the OS shows for it; the app never renames
   one. Only a device the OS has no name for gets a fallback (§4.1). The HyperX mouse keeps the name
   the user chose, `ej-tvoiu-mati`, because the OS sees only its dongle.
   - **USB:** every external USB device, with the name the OS shows (the product string the device
     reports) and kinds taken from what it declares to the OS (§4.1). Hubs, USB-C "billboard"
     devices and Bluetooth radios never appear.
   - **Built-in devices never appear:** a laptop's webcam, fingerprint reader, card reader, internal
     Bluetooth chip, internal hubs and so on. Settings has *Show built-in devices*, off by default,
     only to undo a wrong guess. When an OS can't tell, the device is shown.
   - **Wireless receivers (dongles):** every dongle is handled the same way, whatever its make. Its
     row has the OS's name for it and says what it serves, in the style of the user's example
     `usb-dongle-123 (mouse or keyboard)`.
     - When the app knows the kind from a curated table, it uses it: the HyperX dongle reads
       `(mouse)`.
     - Otherwise the row shows the kinds the receiver declares, joined with "or": a Logitech
       Unifying receiver reads `USB Receiver (mouse or keyboard)`. These are the kinds it *can*
       carry, not proof of what is paired.
     - A subtitle says "Wireless receiver".
     - A dongle the app doesn't recognize as a receiver (§4.2) is still listed, as an ordinary USB
       device: its kinds are joined with commas, and it has no subtitle.

     When the app can read the device behind a receiver, that device appears indented under it,
     with its own name, kind and battery:

     | Receiver | Windows | macOS | Linux |
     |---|---|---|---|
     | HyperX 03F0:0AB5 | the mouse, with its battery (hedgehog-case) | receiver row only | receiver row only |
     | Logitech Unifying, Nano, Lightspeed | receiver row only | receiver row only | each paired device that is on, with its name, kind and usually its battery (the kernel provides them) |
     | Logitech Bolt | receiver row only | receiver row only | receiver row only (the mainline kernel doesn't split Bolt receivers) |
     | Other receivers | receiver row only | receiver row only | receiver row, with a battery when its kernel driver reports one (some Corsair and SteelSeries headsets) |

     Naming the device behind other receivers takes vendor-specific code (§9 "Later").
   - **Bluetooth:** every paired device that is connected, with or without a battery level, named
     as the OS shows it, with its kind. On Windows, a device with a level also stays visible when
     Windows can't say whether it's connected, as in v1 (§4.3).
4. **Alerts: unchanged.** Low gives one notification; critical gives a notification plus the corner
   card. They apply to every device that reports a level. That includes devices behind receivers,
   and devices that only report a word: their own "Low" and "Critical" raise the alerts (§3.1). The
   rules in `docs/PLAN-v1.md` §1 ("Alert rules") stay exactly as `monitor.rs` implements them.
5. **No connect/disconnect notifications.** Devices appear and disappear silently.
6. **Demo mode** (`--demo`) shows every kind of row (§4.4).

### Settings
The same as today (low and critical thresholds, check interval, notifications, on-screen card), plus
*Show built-in devices* (`showBuiltIn`, default off). They live in the island's own Settings section,
which the gear button in its header opens (§6). An edit is saved when it's complete (on `change`, as
today), and a valid pending edit is also saved when the island closes.

The macOS-only *Read headphone and AirPods levels* setting goes away in phase 8, as the user agreed:
`system_profiler` becomes the main source of macOS Bluetooth devices and runs at most once a minute,
which is cheap (§4.3). Removing the key is safe, because unknown keys in `settings.json` are ignored.

### Non-goals (for now)
- Wi-Fi/LAN discovery. The user deferred it to a later plan.
- Connect/disconnect notifications.
- Scanning for, pairing with or connecting to devices. The app still only reads what the OS knows,
  with one kind of exception: read-only vendor queries for the device behind a receiver
  (hedgehog-case today).
- Logitech HID++ on Windows/macOS, which would name the devices behind Logitech receivers there
  (§9 "Later").
- New app icons (the bundle icons stay the battery placeholders), mobile, an auto-updater, code
  signing.

---

## 2. Resource budget (acceptance criteria)

| State | Target |
|---|---|
| Idle, island closed | **0 webviews**, ~0 % CPU, no child processes, and RSS no more than ~5 MB above the v1 baseline. Exception: on macOS, `system_profiler` runs briefly, at most once a minute. |
| One refresh | A few ms of CPU for USB and Bluetooth on Linux and Windows. On macOS, add one `system_profiler` run when one is due: ~0.08 s wall time, ~0.04 s CPU, ~10 MB peak RSS in the child. A refresh takes as long as its slowest source. |
| Island open | One webview. 60 s after the island closes, RSS is back within ~5 MB of the idle baseline. Count WebKit and WebView2 helper processes, and record them separately. |
| Release binary | Small, same profile. nusb adds ~50 KB. No other crate is added: only features of crates already in `Cargo.lock`. |

**Measure.** v1's "< ~30 MB" target was never measured, so this plan measures before it changes
anything:
- when: at the start of phase 1 (the v1 baseline), after phase 2 (the island), and in phase 9;
- how: a release build, 5 minutes idle, recording RSS, CPU and processes;
- who: the development Mac measures macOS, and the user measures Windows and Linux;
- where: `docs/PERFORMANCE.md`, as v1 planned.

The v1 rules still hold; changes are in bold:
1. Never keep a webview alive in the background. **The island is created on each open and destroyed
   after its close animation.**
2. No shelling out, except `system_profiler` on macOS: **at most once per 60 s, plus on Refresh and
   whenever the island opens.**
3. Event-driven where the OS allows it: BlueZ signals on Linux, and **USB plug/unplug events on all
   three OSes (nusb)**. Slow polling stays as the safety net.
4. The default poll interval is 120 s (the setting accepts 30–900).
5. Push to the UI only when the data changed, and only if the island exists. **Device fields must be
   stable between reads: no RSSI, signal strength or timestamps, or idle reads start pushing.**
6. Redraw the tray icon only when its state changes. **There are only a few states now: ok, low,
   critical, problem.**
7. On macOS the app is an accessory app (no Dock icon).
8. **Opening the island requests a refresh**, so the list is fresh whenever the user looks at it.

---

## 3. Architecture

### 3.1 Device model (`model.rs`)

```rust
pub enum Transport { Usb, Bluetooth }   // serde: "usb" | "bluetooth"

pub enum Kind {   // serde lowercase; the order is the display order; labels in §6
    Mouse, Keyboard, Keypad, Touchpad, PenTablet, Gamepad, Joystick, Remote,
    Headset, Headphones, Earbuds, Speaker, Microphone, Audio,
    Webcam, Camera, Storage, Printer, Scanner, Phone, Computer, Watch,
    NetworkAdapter, SecurityKey, CardReader, Serial, Display,
}

/// A battery that reports only a word (Linux `capacity_level`), not a percentage.
pub enum Coarse { Critical, Low, Normal, High, Full }

pub struct Device {
    pub id: String,
    pub name: String,
    pub transport: Transport,
    pub kinds: Vec<Kind>,          // sorted in Kind order, no duplicates; empty = unknown
    pub receiver: bool,            // a wireless receiver (dongle)
    pub parent: Option<String>,    // id (or VID:PID hint) of the receiver this device connects through
    pub battery: Option<u8>,
    pub coarse: Option<Coarse>,    // only when there is no battery %
    pub components: BTreeMap<String, u8>,
    pub source: &'static str,
}
```
- **Construction.** `Device::new(id, name, battery, source)` keeps its signature; it has 26 call
  sites. The new fields get builder methods: `.usb()`, `.kind(k)`, `.kinds(..)`, `.receiver()`,
  `.parent(id)`, `.coarse(c)`.
  - `transport` defaults to `Bluetooth`. The call sites that aren't Bluetooth are the demo's USB
    rows and `hedgehog_case::device()` (the HyperX mouse uses its 2.4 GHz dongle), and they must call
    `.usb()`.
  - A test checks that every device from a USB source (the nusb listing and hedgehog-case) is
    `Usb`.
- **Coarse levels.** `State::apply` turns a coarse level into a % for the monitor and the views,
  using the user's thresholds. The device's own "Low" and "Critical" then raise the alerts, whatever
  the thresholds are:
  - Critical → the critical threshold;
  - Low → the low threshold;
  - Normal, High, Full → 100.

  `DeviceView` carries `coarse`. The UI shows the word instead of the %, and such a device gets no
  time-left estimate.
- Unchanged: `effective_battery`, `Level`, `Thresholds`, `Alert` and its wording, `AlertCard`.
- **Ids.** They key the monitor's state (alerted level, snooze, history, the 24 h memory) and the
  alert-card window labels, so they must be stable. Serial numbers are never part of an id: ids end
  up in logs and window labels.
  - **Bluetooth:** the normalized MAC (`AA:BB:…`), as today. The macOS fallbacks `iokit:<product>`
    and `system_profiler:<name>` stay.
  - **USB:** `usb:VVVV:PPPP@<bus_id>-<port chain joined with '.'>`, hex in upper case.
    - Only the port chain is documented as stable across re-insertions and reboots. Bus ids are
      assigned when a controller registers: the Linux bus number, the macOS `locationID >> 24`, and
      on Windows a location path such as `PCIROOT(0)#PCI(1400)#USBROOT(0)`, which the card labels
      turn into `_`. A Thunderbolt or USB4 dock can come back on another bus, and one port has a
      different chain at USB 2 and USB 3 speeds. Either way the device gets a new id; accept that
      and note it in DECISIONS.
    - When the port chain is empty (nusb couldn't parse a location), use `@x<short hash of
      parent_instance_id()>-<port_number()>` on Windows and `@addr<device_address()>` elsewhere.
      The latter changes on every re-plug. Append `#2`, `#3`… to any ids that are still equal, in
      listing order.
  - **Devices behind Linux receivers:** `<receiver id>/<slot>:<child PID>`. The slot is the
    trailing `:N` of the child's `HID_PHYS`, and the PID comes from its `HID_ID`. Never use `HID_UNIQ`
    (a serial) or the `.NNNN` counter in the HID device's sysfs name, which changes on every
    re-plug, resume and reboot.
  - **A battery that belongs to a USB device itself** (a headset dongle) uses that device's id.
  - **HyperX:** `hedgehog-case:03F0:0AB5` must not change. The monitor state and the card label
    `alert-hedgehog-case_03F0_0AB5` derive from it.
- **`DeviceView`** (what the UI and the tray get) adds `depth: u8` (0, or 1 under a receiver) and
  `coarse`. It keeps `effective`, `level` and `minutes_left`.
- **Order: the lowest battery first** (the user's choice), as `sort_lowest_first` does today, but
  inside sections. `sort_for_display` replaces it:
  - the USB section first, then Bluetooth (the order the user named them);
  - within a section: the lowest effective level first, then the devices without a level. Ties go
    by name (case-insensitive), then id. A coarse level sorts as the % it maps to;
  - a receiver and its children move as one group, placed by the lowest level among them. The
    receiver comes first, then its children, in the same order;
  - a child shows in its parent's section; an orphan (parent not listed, or hidden as built-in)
    shows top-level in its own transport's section.

  Rows move when levels change, as in v1. The tray menu uses the same order without the sections
  (§5.3).

### 3.2 Sources (`backends/`)
The `Backend` trait changes in phase 1, so that one source can return devices *and* problems:

```rust
pub trait Backend: Send + Sync + 'static {
    fn read(&self, request: &ReadRequest) -> SourceRead;
    fn subscribe(&self) -> Option<mpsc::Receiver<()>> { None }   // unchanged
}
pub struct SourceRead { pub devices: Vec<Device>, pub problems: Vec<String> }

pub enum SourceKind { Usb, Bluetooth, Demo }
pub struct Sources { list: Vec<(SourceKind, Arc<dyn Backend>)> }
pub struct Reading { pub devices: Vec<Device>, pub problems: Vec<Problem> }
pub struct Problem { pub source: SourceKind, pub message: String }

impl Sources {
    /// Reads every source, each on its own scoped thread, then merges.
    pub fn read(&self, request: &ReadRequest) -> Reading;
    /// One coalescing channel fed by every source's subscribe() (capacity 1, try_send).
    pub fn subscribe(&self) -> Option<mpsc::Receiver<()>>;
}
```
- **Failures.** A total failure is no devices and one problem. A partial failure keeps the devices
  the source has: for example the HyperX mouse when Windows Bluetooth fails, which v1 already
  shows, or the IOKit devices when macOS `system_profiler` fails. Phase 1 converts every backend
  mechanically.
- **Sources per OS:**
  - Linux and macOS: `usb` and `bluetooth`;
  - Windows: `usb`, `bluetooth`, and **hedgehog-case as its own source** (registered as
    `SourceKind::Usb`, §4.2). A failing nusb listing then can't hide the mouse, and the source's own
    `subscribe()` keeps its 6 s settle wake-up;
  - `--demo`: `demo` only.
- **No reuse.** Every wake-up reads every source, and the service never reuses a source's earlier
  result. `Monitor::update` records a timestamped sample for every device it gets, so stale levels at
  new times would bend the time-left estimate. A source may re-serve its own cache between expensive
  runs: macOS `system_profiler`, at most 60 s old, as v1 does. Repeated samples only flatten the
  estimate slightly.
- **Isolation.** A failing source contributes its problems and whatever devices it still has; the
  others still show. v1 cleared the whole list on any error; that now applies per source.
- **Parallel reads.** Run the sources with `std::thread::scope` inside the blocking read. Sources
  don't slow each other down, but a reading takes as long as its slowest source: the HyperX dongle
  needs ~1.6 s when it doesn't answer (four 400 ms reply timeouts), and macOS `system_profiler` adds
  its run when one is due.
- **Best-effort extras.** A failed built-in check, HID-usage query, report-descriptor read or
  power_supply read logs one line and keeps the defaults (the device is shown, with its kinds from
  interfaces). It never fails the source.
- **No panics.** Release builds use `panic = "abort"` (root `Cargo.toml`), so a panicking source
  ends the app. Never `unwrap`/`expect` OS data.
- `ReadRequest` keeps `user` (set by *Refresh* and by opening the island) and gains
  `show_built_in: bool` (phase 6). `system_profiler` leaves it in phase 8, together with the
  setting.
- **`merge.rs` (pure):**
  - dedupe by id across sources: the first source wins for the name and kinds, and the lowest
    battery wins. Duplicates across sources are rare. Within a source, each backend keeps its own
    merge rules; on macOS, for example, IOKit's level wins over the profiler's;
  - resolve each `parent`: either a receiver's id, or a hint `usb:VVVV:PPPP` that resolves to the
    first listed USB device with that VID:PID;
  - a child whose parent isn't listed is shown top-level, in its own transport's section;
  - deterministic output (ties by id). Fixtures cover every rule.
- **`kind.rs` (pure, shared):** `kinds_from_usb_interfaces`, `kinds_from_hid_usages`,
  `kind_from_cod(u32)`, `kind_from_appearance(u16)`, `kind_from_label(&str)` (BlueZ `Icon`) and
  `kind_from_bt_type_key(&str)` (macOS, §4.3), plus `kind_from_uuids`. The tables are in §4.
- **Module layout.** Files that exist today keep their names:
  ```
  backends/mod.rs            Backend, SourceRead, ReadRequest, Sources, Reading, Problem, platform(), normalize_mac
  backends/merge.rs          pure merge
  backends/kind.rs           pure kind tables
  backends/demo.rs
  backends/linux.rs          Bluetooth (BlueZ, plus kernel batteries of Bluetooth HID devices)
  backends/windows.rs        Bluetooth (CfgMgr32 + AEP)
  backends/macos.rs          Bluetooth (IOKit HID + system_profiler)
  backends/win32.rs          cfg(windows): CfgMgr32/DevGetObjects/HID helpers and the shared diagnostics log, moved out of windows.rs
  backends/iokit.rs          cfg(macos): IOKit helpers moved out of macos.rs
  backends/hedgehog_case.rs  the HyperX protocol (pure, unchanged)
  backends/usb/mod.rs        pure: UsbInfo → Device (hide rules, built-in tri-state, names, kinds, receivers, ids), curated tables
  backends/usb/list.rs       the nusb listing and the hotplug watch (all OSes)
  backends/usb/hedgehog.rs   cfg(windows): the hedgehog-case source (HID I/O, settle timer, wake channel), moved out of windows.rs
  backends/usb/linux.rs      sysfs extras: built-in walk, HID report descriptors, receiver children, power_supply
  backends/usb/windows.rs    CfgMgr32 extras: local-machine container, HID usages
  backends/usb/macos.rs      IOKit extras: port type, T2 bus, IOHIDDevice usages, hub-string fix
  ```

### 3.3 Service (`service.rs`)
- It holds `Arc<Sources>` instead of one `Arc<dyn Backend>`. The loop keeps its shape: timer,
  refresh channel, change channel, `spawn_blocking`.
- `State.error` and `Snapshot.error` become `problems: Vec<Problem>` (serialized with their source).
  `apply(Reading)` never drops a healthy source's devices, and it maps coarse levels (§3.1).
  `changed` keeps using `PartialEq` on the views.
- `Snapshot` gains `island: Option<IslandInfo>` (§5.1), stored before the window is built.
- The island's state machine (§5.1) lives in `State` too.
- The lock rule and the main-thread rule are unchanged: never hold the state lock across a tray or
  window call.

### 3.4 Data flow
```
usb (nusb + extras; hotplug) ─────┐
hedgehog-case (Windows only) ─────┤
bluetooth ────────────────────────┼─► Sources::read (all, in parallel) ─► merge ─► service ─► Monitor::update ─► alerts
demo (--demo only) ───────────────┘                                          │
                                          tray (icon state, menu) ◄──────────┤
                                          island (devices-updated) ◄─────────┘
island ── invoke ──► get_state, set_settings, refresh_now, island_resize
```

---

## 4. Sources per platform

### 4.1 USB (all OSes): `nusb` plus small per-OS extras
- **Crate:** `nusb = "0.2.10"`, no features. It is pure Rust with no build script, licensed
  Apache-2.0 OR MIT, MSRV 1.85. Pin `0.2`, since a 0.3 may break the API. Add `futures-core = "0.3"`
  for `Stream`; it is already in the tree. Every crate nusb needs is already in `Cargo.lock`.
- **Listing:** `nusb::list_devices().wait()` inside the blocking read. **Never `.await` it.** Without
  nusb's `tokio` feature that panics, but only on Windows, so testing on macOS or Linux won't catch it.
- **Use only the cached strings:** `product_string()` and `manufacturer_string()`.
  - Never call the `get_*_string()` methods. On Windows they talk to the device through its hub for
    up to 10 s.
  - On Windows, `manufacturer_string()` is always `None`.
  - Never use `serial_number()`.
- **Hotplug:**
  - Create `nusb::watch_devices()` once, **before** the first listing; nusb's docs say this avoids
    missing an arrival.
  - Poll it on its own thread, with a small park/unpark waker and no new crate. On Windows, nusb's
    `poll_next` probes each new device (it opens the hub and waits up to 50 ms), so keep it off the
    async workers.
  - Coalesce events for 500 ms (the first event opens the window, like BlueZ's coalescing), then
    `try_send(())`.
  - Send one more wake-up ~2 s after the last event of a burst. Windows reports a device before its
    drivers and HID collections exist, so the first re-read can miss its interfaces and HID usages,
    and the HyperX dongle's mouse.
  - Treat events as "something changed" hints and always re-list. Keep the interval poll: a device
    whose probe fails produces no event, and on Windows it's left out of a listing until the next one.
- **Per OS:**
  - **Linux:** everything comes from sysfs, with no udev rules or root needed. Hotplug needs a
    running udevd, because nusb listens to udev's netlink broadcast.
  - **Windows:** nusb opens each device's **parent hub** (read/write, shared) to get its descriptors,
    never the device itself.
    - **VERIFY:** every device appears for a standard user.
    - `interfaces()` is empty when nusb can't read the cached configuration descriptor within 50 ms
      (for example from an idle device). Then fall back to the device class.
  - **macOS:** IORegistry only, no permission. nusb's property lookup also searches parent entries,
    so a device without its own product string can show its hub's string. Treat a string equal to
    the parent hub's (same bus, port-chain prefix) as missing, or re-read it without the parent
    search via `registry_entry_id()`.
- **Always hide:**
  - device class `0x09` (hubs; USB 3 hubs appear twice);
  - device class `0x11` (billboard);
  - Bluetooth radios: an interface, or the device class when there are no interfaces, of
    `E0/01/01`.

  Dedupe by nusb's `id()`.
- **Hide built-in devices** unless *Show built-in devices* is on. Each OS decides what is built-in;
  when the OS gives no answer, the device is shown.
  - **Linux** (the same logic as systemd's `65-integration.rules`): walk the device's sysfs
    directory and its USB ancestors, skipping root hubs, and read `removable` (`removable`, `fixed`
    or `unknown`).
    - Any `removable` in the chain → external.
    - Otherwise, any `fixed` → built-in.
    - All `unknown` → external.

    Write it as a pure function over a fixture tree.
  - **Windows:** read `DEVPKEY_Device_InLocalMachineContainer`
    (`{8c7ed206-3f8a-4827-b3ab-ae9e1faefc6c}`, pid 4, BOOLEAN) on the device node, with
    `CM_Locate_DevNodeW(instance_id)` and `CM_Get_DevNode_PropertyW`. TRUE → built-in.
    - Internal devices inherit the computer's container. Devices behind an external hub, a dock or a
      monitor's hub get their own container, so they read FALSE and are shown.
    - Fallback when the key is missing: `DEVPKEY_Device_ContainerId` equals
      `{00000000-0000-0000-FFFF-FFFFFFFFFFFF}`. **VERIFY:** this value comes from one Microsoft page
      and wasn't confirmed elsewhere.
    - Desktop boards with wrong ACPI port data can mark external ports as internal. That's what the
      setting is for.
  - **macOS:** read the port type, in this order:
    1. the parent port's `port-status & 0xF` (public, `kUSBHostPortPropertyStatus` bits 0–3);
    2. the device's `USBPortType` property. Apple's header lists it as an internal property whose
       name and contents may change, hence only the fallback.

    The values (`tIOUSBHostPortType`): 0 Standard, 1 Captive, 2 Internal, 3 Accessory,
    4 ExpressCard, 5 Type-C, 6 Unknown.
    - `2` → built-in.
    - `1` (captive) → built-in only when the device sits directly on a root port of a built-in
      controller, not behind a hub or dock.
    - Anything on a T2 virtual controller → built-in. Call `nusb::list_buses()` in the same read and
      join on `bus_id()`; the bus's `controller_type()` is `VHCI`. `DeviceInfo` doesn't carry it.
    - Both keys missing → shown.

    **VERIFY** with a real device; the development Mac had none attached. On Apple-silicon Macs the
    keyboard, trackpad and camera aren't USB devices at all.
- **Name: the one the OS shows**, i.e. `product_string()` as it is, only trimmed. The user chose
  this: no vendor prefixes, no renaming. It is the product string the device reports, which macOS
  System Information shows and the Linux kernel keeps in sysfs. **VERIFY** on Windows that it
  matches the name in Settings › Bluetooth & devices › Devices.
  - Only when the OS has no name: the curated VID:PID name, then `<vendor> <kind>` (curated VID
    table), then `USB device VVVV:PPPP`.
  - The curated tables live in `usb/mod.rs`: about 100 vendors (046D Logitech, 045E Microsoft,
    05AC Apple, 03F0 HP/HyperX, 0951 Kingston/HyperX, 1532 Razer, 1B1C Corsair, 1038 SteelSeries,
    054C Sony, 057E Nintendo, 28DE Valve, …) and the receiver table (§4.2).
  - Don't add `usb-ids`: it adds 1.46 MB, about 44 % of today's binary, and its names aren't the
    OS's.
- **Kinds from interfaces:** take each `interfaces()` entry's class/subclass/protocol, or the device
  class when there are no interfaces.

  | Interface | Kind |
  |---|---|
  | 03/01/01 (HID boot keyboard) | keyboard |
  | 03/01/02 (HID boot mouse) | mouse |
  | 03/00/xx (HID, non-boot) | from HID usages (§4.2, phase 7), else none |
  | 01 (audio) | audio. Headset when a HID telephony collection (usage page 0x0B, phase 7) is present or the name says "headset"; headphones, speaker or microphone from name keywords. A consumer-control interface (volume keys) never decides it. |
  | 0E (video) | webcam |
  | 06/01/01 (still image, PTP) | camera; phone if the name says iPhone/iPad |
  | 08 (mass storage) | storage |
  | 07 (printer) | printer |
  | 0B (smart card) | card reader |
  | 02/02 (CDC ACM) | serial device |
  | 02/06, 02/0D (ECM, NCM), E0/01/03 and EF/04/01 (RNDIS) | network adapter |
  | FF/42/01 (Android ADB) | phone |
  | FF/47/D0, FF/5D/01 (Xbox controllers) | gamepad |

  A composite device gets every kind found, without duplicates, in `Kind` order.

### 4.2 HID usages and receivers
- **HID top-level usages** refine the kinds of non-boot HID interfaces (gamepads, pen tablets,
  security keys, headsets). They are read without opening any device:
  - **Windows:** one `DevGetObjects` query over HID device interfaces (`GUID_DEVINTERFACE_HID`),
    with the same filter shape as today's `dongle_interfaces()`, which works on the user's machine.
    - Request `DEVPKEY_DeviceInterface_HID_UsagePage` and `_UsageId`
      (`{cbf38310-4a17-4310-a1eb-247f0b67593b}`, pids 2 and 3, UINT16), plus
      `DEVPKEY_Device_InstanceId`, which interface objects carry for the device they belong to.
    - Join each one to its USB device: `CM_Locate_DevNodeW(instance id)`, then `CM_Get_Parent` up to
      3 levels, stopping at the first ancestor whose `CM_Get_Device_IDW` equals a listed device's
      `instance_id()`, case-insensitively. On a composite device the HID collection sits under the
      `USB\…&MI_xx` interface node, not directly under the device.
    - Don't join through the container id: every built-in device shares the computer's container.
  - **macOS:** the IOHIDDevice registry properties `DeviceUsagePairs` (or `PrimaryUsagePage` and
    `PrimaryUsage`). Link each one to its IOUSBHostDevice by walking IOService parents. Skip entries
    with `Built-In` = true and entries whose `Transport` isn't USB.
  - **Linux:** parse the `report_descriptor` file (mode 0444) of the device's HID children with a
    generic item walker. Write it as a pure parser, with a fixture for each case:
    - `prefix & 3` gives 0, 1, 2 or 4 data bytes;
    - `0xFE` is a long item: skip it by its length;
    - Usage Page (`0x05`/`0x06`/`0x07`). A 4-byte Usage (`0x0B`) carries its own page in the high
      16 bits. 1–2-byte usages take the page in force at the next main item, even when the page was
      declared after the usage;
    - Push and Pop (`0xA4`/`0xB4`) save and restore the page;
    - local items reset after every main item;
    - take the usages of Collection Application (`0xA1 0x01`) at depth 0.
  - **Mapping:**
    - Generic Desktop (0x01): 0x02 mouse, 0x06 keyboard, 0x07 keypad, 0x04 joystick, 0x05 gamepad.
    - Digitizer (0x0D): 0x02 pen tablet, 0x05 touchpad.
    - Telephony (0x0B): headset (for audio devices).
    - FIDO (0xF1D0): security key.
    - System Control (0x01/0x80), Consumer Control (0x0C/0x01) and vendor pages (≥ 0xFF00) never
      decide a kind on their own.
- **Receivers.** No descriptor flag marks a receiver. A device is a receiver if any of these holds:
  - its VID:PID is in the receiver table, taken from the kernel's `hid-ids.h` and
    `hid-logitech-dj.c` and from Solaar's `base_usb.py` (facts only; Solaar is GPL):
    - Logitech 046D:
      - Unifying C52B, C532;
      - Bolt C548;
      - Nano C52F, C534, C518, C51A, C51B, C521, C525, C526, C52E, C531, C535, C537;
      - Lightspeed C539, C53A, C53D, C53F, C541, C543, C545, C547, C54D;
      - 27 MHz C513, C517;
      - the older HID++ and Bluetooth receivers C70A, C70E, C713, C714, C71B, C71C, C71E, C71F;
    - Lenovo nano receiver 17EF:6042;
    - HyperX 03F0:0AB5;
  - or its product string contains one of these whole words (case-insensitive): `receiver`,
    `dongle`, `transceiver`, `2.4g`, `unifying`, `lightspeed`. `nano` and `bolt` count only for a
    known receiver vendor (046D, 17EF), and never inside "thunderbolt". Add fixtures: "Thunderbolt 4
    Dock", "Nano S", "Arduino Nano", "USB Receiver";
  - on Linux, the kernel has split it into child devices (below), whatever its VID:PID.

  Never infer a receiver from a keyboard + mouse + vendor interface layout alone, because wired
  gaming mice look the same.

  **What a receiver row shows** (§1): the table has a "carries" column where the kind is known
  (03F0:0AB5 → mouse, 046D:C52F → mouse). Otherwise the row shows the kinds the receiver declares,
  joined with "or". Most receivers declare both a boot keyboard and a boot mouse, even mouse-only
  ones, so "or" is the honest wording.
- **Devices behind receivers:**
  - **Windows, HyperX (hedgehog-case).** The source moves out of the Windows Bluetooth backend into
    `backends/usb/hedgehog.rs` as its own `Backend`, registered as `SourceKind::Usb`.
    - Its device keeps the id `hedgehog-case:03F0:0AB5`, the name `ej-tvoiu-mati` and the source
      `hedgehog-case`. It gains `.usb()`, `.kind(Mouse)` and the parent hint `usb:03F0:0AB5`, so it
      shows indented under the dongle's row from the USB source.
    - Its own `subscribe()` feeds `Sources::subscribe` unchanged. A test checks that the settle
      wake-up still triggers a read ~6 s after the link comes up.
    - **The diagnostics log becomes shared.** `Log` moves to `backends/win32.rs` as one process-wide
      log: `static DIAG: LazyLock<Mutex<Log>>` and `pub fn diag_line(&str)`.
      - It is opened once, with the same file (`%TEMP%\plug-me-maybe-hedgehog-case.log`), header,
        1 MiB cap and `hedgehog-case:` stderr prefix.
      - HedgehogCase and the Bluetooth source (its `bluetooth:` lines) both call it. It never takes
        HedgehogCase's state lock, which is held across the dongle's I/O.
      - Never create a second `Log`: it opens the file with `File::create`, which would truncate it.
    - The protocol doesn't change. The user runs the hedgehog-case checklist in `docs/TESTING.md` on
      Windows before approving the phase.
  - **Linux, from the kernel (no protocol code):**
    - **Children.** A child is a HID device directory whose parent directory is also a HID device
      (its `uevent` has `HID_ID`), below a listed receiver. Each receiver interface also has its own
      HID device directly on the USB interface; those aren't children.
    - **Name:** `HID_NAME` from the child's `uevent`; hid-logitech-hidpp renames it to the real
      device name. If it still ends in ` PID:xxxx` (hidpp couldn't read the name), use
      "Logitech " + its power_supply's `model_name`.
    - **Kind:** from the child's report descriptor.
    - **Connected:** a child counts as connected only while its power_supply reports `online` = 1
      (**VERIFY**). Children without a power_supply aren't shown. Unlike a Bluetooth device, a dj
      child stays in sysfs while its device is switched off.
    - **Batteries:** scan `/sys/class/power_supply/*` and keep the entries whose `scope` is `Device`
      and whose HID device is on bus `0003` (USB).
      - Attach each one to the nearest listed row by sysfs ancestry: the dj child if its HID device
        is one, else the USB row that owns the HID interface (headset dongles, wired controllers).
      - Read `capacity`. If there is only `capacity_level`: Critical, Low, Normal, High and Full
        become `coarse`, and Unknown gives no level.
      - Read each file once per refresh. A hid-input battery that hasn't reported yet sends a
        request to the device on every read.
      - Bus `0005` (Bluetooth) batteries belong to the Bluetooth source (§4.3).
    - Mainline Linux doesn't split Logitech Bolt receivers, so Bolt shows as a receiver only.
  - **macOS, and other receivers on Windows:** the receiver row only, until a vendor source exists
    (§9 "Later").

### 4.3 Bluetooth: every connected device, with its kind
- **Linux (BlueZ):**
  - Remove the battery filter in `linux.rs` `parse_devices`.
  - Keep `Connected == true`. Also require `Paired || Bonded || CablePairing` when any of them
    exists. This hides transient LE connections, as Windows and macOS do.
    - `Bonded` exists since BlueZ 5.65.
    - `CablePairing` covers Sixaxis-style controllers, which are never Paired.
  - Add `Prop::U16`, `Prop::U32` and `Prop::Strs(Vec<String>)`, so `Class`, `Appearance` and
    `UUIDs` survive `prop()`.
  - Kind: Appearance (category/subcategory), then Class of Device, then `Icon`, then UUID hints.
    - UUIDs arrive as 128-bit strings. Match `0000xxxx-0000-1000-8000-00805f9b34fb`
      case-insensitively to get the 16-bit value.
    - The hints: 0x1124 and 0x1812 for HID; 0x110B, 0x1108 and 0x111E for audio.
  - Add `Icon`, `Class`, `Appearance`, `Name`, `Paired`, `Bonded`, `CablePairing` and `UUIDs` to
    `DEVICE_PROPS`.
    - An LE device's appearance arrives after it connects.
    - A device that connects first and pairs a moment later must not wait for the next poll.
    - None of these change while idle. Never add RSSI.
  - **Kernel batteries of Bluetooth HID devices.** Classic-Bluetooth HID devices (PlayStation and
    Switch controllers, Apple Magic devices) report their level only through the kernel's
    power_supply; BlueZ's input profile reports none.
    - For power_supply entries with scope `Device` on HID bus `0005`, normalize the HID device's
      `HID_UNIQ` (the device address) and attach the level to the BlueZ row with that address. Do
      this only when that row has no `Battery1` level.
    - Read each file once per refresh, off the UI thread.
- **Windows:**
  - **Which devices are listed:**
    - Devices with a level keep v1's rule: shown unless their endpoint says IsConnected = FALSE. No
      endpoint, or an endpoint without IsConnected, means shown.
    - Battery-less devices are listed only when an endpoint says IsConnected = TRUE.
    - When the AEP query succeeds but matches none of the battery nodes (and there is at least one),
      write one `bluetooth:` log line with counts only, no addresses. The AEP query has never run on
      real hardware, so **VERIFY** the match there.
  - **Kind keys.** Append them to the AEP request, never to the filter. Use no OR groups and no
    ignore-case comparisons: the earlier E_INVALIDARG came from the filter.
    - Classic: `System.Devices.Aep.Bluetooth.Cod.Major` and `.Cod.Minor`
      (`{5FBD34CD-561A-412E-BA98-478A6B0FEF1D}`, pids 2 and 3, UInt16). Recombine them as
      `(major << 8) | (minor << 2)` before `kind_from_cod`. Fixtures: major 5 + minor 0x20 → mouse,
      5 + 0x10 → keyboard, 4 + 0x01 → headset.
    - LE: `System.Devices.Aep.Bluetooth.Le.Appearance`
      (`{995EF0B0-7EB3-4A8B-B9CE-068BB3F4AF69}`, pid 1, UInt16; `.Category` is pid 5 and
      `.Subcategory` pid 6).
    - Define these keys with the existing `key()` helper. A requested key that an object lacks comes
      back as `DEVPROP_TYPE_EMPTY`, so read them type-tolerantly. If the extended request fails
      anyway, retry once with the original three keys.
    - Fallback kind for classic devices: the node's `DEVPKEY_Bluetooth_ClassOfDevice`
      (`{2bd67d8b-8beb-48d5-87e0-6cda3428040a}`, pid 10, UINT32 in practice; accept any integer
      type). windows-sys only has it under the driver-kit feature `Wdk_Devices_Bluetooth`, so
      define it with `key()` too.
    - **VERIFY:** log the raw Cod.Major, Cod.Minor and ClassOfDevice values once on hardware.
      Cod.Minor is believed to be the 6-bit minor (CoD bits 7–2), which matches WinRT's
      `BluetoothMinorClass`.
  - **When the AEP query fails** (this only affects battery-less devices):
    1. Read each node's `DEVPKEY_Device_ContainerId` (a GUID) with CfgMgr32. Then make one
       `DevGetObjects(DevObjectTypeDeviceContainer, [DEVPKEY_DeviceContainer_IsConnected], no filter)`
       call (`{78c34fc8-104a-4aca-9ea4-524d52996e57}`, pid 55), keyed by the object id `{GUID}`.
       This is a property of the container, not of the device node.
    2. If that fails too, list no battery-less devices, and add the problem "Couldn't tell which
       Bluetooth devices are connected".

    Log which step answered. **VERIFY** that Bluetooth containers report Connected.
- **macOS: no IOBluetooth, no permission prompt.**
  - **IOKit HID** entries with `Transport` = `Bluetooth` or `BluetoothLowEnergy` give:
    - the name (`Product`);
    - the address (`DeviceAddress`; **VERIFY** that BLE entries carry it);
    - the kind from usages: keyboards, mice and game controllers, BLE included.

    The existing `BatteryPercent` match stays for levels.
  - **`system_profiler SPBluetoothDataType -json`:**
    - Remove the "has a level" filter, so every entry under `device_connected` is listed. Keep the
      Left/Right/Case levels. Never read `device_rssi`.
    - **Kind:** `device_minorType` is a *localized* display string (the reporter calls
      `CBDeviceTypeToNSLocalizedString`; "Keyboard" is "Clavier" on a French Mac), and the profiler
      gives no class of device. So:
      1. Load CoreBluetooth's `CBLocalizable.loctable` once with core-foundation
         (`CFPropertyListCreateWithData`). Invert it, so every language's value points to its
         `bt_type_*` key.
      2. Map the keys to kinds:
         - keyboard and mouse;
         - apple_trackpad → touchpad;
         - gamepad, joystick, toy_controller;
         - headset and handsfree → headset; headphones;
         - speaker, portable_audio, car_stereo, hifi_stereo, a2dp → speaker;
         - microphone; remote_control → remote;
         - mobile_phone and cordless_phone → phone;
         - desktop_computer and laptop_computer → computer;
         - camera and video_camera → camera; display and video_display → display;
         - printer, scanner, watch and card_reader → the kind of the same name;
         - hearing_aid → audio.
      3. Keep the English values as a fallback, for when the file is missing or its format changes.

      Otherwise use the IOKit HID usages for the same address, else no kind. **VERIFY** on a Mac set
      to another language.
    - Run it when the last run is older than 60 s, and on every user refresh (*Refresh*, opening the
      island). It needs no permission: `/usr/sbin/system_profiler` carries its own Bluetooth
      entitlement. Between runs the source re-serves its cache (§3.2).
    - If a run fails, the IOKit devices still show, and the source reports the problem "Couldn't
      read Bluetooth audio devices". Today that failure is only printed.
  - Merge by normalized address, as today: IOKit's main level wins, and the profiler's components
    are added.
  - Optional change trigger: an IOKit matching notification for HID services with a Bluetooth
    transport (`IOServiceAddMatchingNotification` with an `IOPropertyMatch`), so HID devices appear
    at once. Audio devices refresh on the poll and when the island opens.
  - **Why not IOBluetooth** (record this in DECISIONS). These reasons come from research and weren't
    reproduced:
    - `pairedDevices` misses BLE-only devices on some macOS versions, and `isConnected` is reported
      to be unreliable;
    - under `cargo run`, the terminal is the responsible process, and it has no Bluetooth usage
      string, so macOS kills the process.

    If it's ever needed:
    - use `objc2-io-bluetooth 0.3.2` with minimal features;
    - add a `src-tauri/Info.plist` holding `NSBluetoothAlwaysUsageDescription`. Tauri embeds it in
      dev binaries and merges it into the bundle; don't use `-sectcreate`;
    - call it only when `CBManager.authorization` is AllowedAlways (or, in the bundled app, on
      purpose when it is NotDetermined, to raise the prompt);
    - never call `name()`: the binding's return type is non-optional, so a nil name panics;
    - accept a new permission prompt after every ad-hoc-signed update.
- **Kind tables (`kind.rs`), from the Bluetooth SIG Assigned Numbers:**
  - **Class of Device:** major = `(cod >> 8) & 0x1F`, minor = `(cod >> 2) & 0x3F`.
    - Major 1 → computer. Major 2 → phone.
    - Major 4 (audio/video), by minor: 1 headset; 2 hands-free → headset; 4 microphone;
      5 loudspeaker → speaker; 6 headphones; 7 portable audio, 8 car audio and 10 HiFi → speaker;
      12 and 13 video camera → camera; 19 hearing aid → audio.
    - Major 5 (peripheral):
      - `minor >> 4`: 1 keyboard; 2 pointing → mouse; 3 combo → keyboard + mouse.
      - `minor & 0x0F`: 1 joystick; 2 gamepad; 3 remote; 5 digitizer tablet and 7 digital pen →
        pen tablet; 6 card reader; 8 handheld scanner → scanner.
    - Major 6 (imaging), flags in CoD bits 4–7: 4 display, 5 camera, 6 scanner, 7 printer.
    - Major 7 (wearable): minor 1 (wristwatch) → watch.
  - **GAP Appearance:** category = `(a >> 6) & 0x3FF`, subcategory = `a & 0x3F`.
    - 0x001 → phone. 0x002 → computer. 0x003 → watch. 0x006 → remote. 0x00B → scanner.
    - 0x00F (HID), by subcategory:
      - 1 keyboard; 2 mouse; 3 joystick; 4 gamepad;
      - 5 and 7 (digitizer, digital pen) → pen tablet;
      - 6 card reader; 8 (barcode scanner) → scanner; 9 touchpad; 10 (presenter) → remote.
    - 0x021 (audio sink) → speaker. 0x022 (audio source) → microphone.
    - 0x025 (wearable audio): 1, 5 and 6 → earbuds; 2 → headset; 3 and 4 → headphones.
    - 0x029 (hearing aid) → audio. Gaming consoles (0x02A) and the rest → no kind.
  - **BlueZ `Icon` labels:** `input-mouse`, `input-keyboard`, `input-gaming`, `input-tablet`,
    `audio-headset`, `audio-headphones`, `audio-card`, `phone`, `computer`, `camera-video`,
    `camera-photo`, `printer`, `scanner`, `video-display`, `multimedia-player`, `modem`,
    `network-wireless`. An unknown label → no kind.

### 4.4 Demo
- Keep the four devices with ids `00:DE:00:00:00:0x`; the alert tests depend on them.
- Add:
  - `USB Keyboard` (usb, keyboard, no battery);
  - `HD Webcam` (usb, webcam);
  - `Bluetooth Speaker` (bluetooth, speaker, no battery);
  - `USB Receiver` (usb, receiver, mouse or keyboard), with two devices behind it:
    - `Travel Mouse`, draining like the others;
    - `Wireless Keyboard`, with a coarse level stepping Full → High → Normal → Low → Critical.
- Every 40 ticks (2 minutes of real time), the webcam disappears for one tick, so the list's
  add/remove path gets exercised.

---

## 5. Tauri specifics

### 5.1 The island window
- **It replaces the main window.** Keep the label `main`: the capability and `emit_devices_updated`
  rely on it. Rework `open_main` in place, and add `toggle_island(app, click: Option<PhysicalPosition>)`
  for tray clicks. The single-instance handover (lib.rs), the no-tray fallback (lib.rs) and the
  menu's *Open* go through `open_main`, which passes no click position.
- **Two modes:**
  - **island** (the default);
  - **window:** in NO_TRAY mode, and on Linux under Wayland (`WAYLAND_DISPLAY` is set and
    `GDK_BACKEND` isn't `x11`; **VERIFY** the detection). In window mode:
    - the window is decorated, resizable and in the taskbar, not always on top, sized like v1's
      window (420 × 560, at least 340 × 400) and centred;
    - it doesn't close on focus loss;
    - it shows the same page, drawn as a card.

    In NO_TRAY mode, closing it still quits the app, as in v1.
- **Size (island mode).**
  - Width: about 420 logical px, plus ~24 px of shadow padding.
  - The window is built at the collapsed size: the notch or pill plus padding, anchored to the top
    edge.
  - Before the open animation, the page measures its content and calls `island_resize(height)`. It
    calls it again when the content grows, and after the shape animation when the content shrinks.
    Never resize during an animation.
  - Rust clamps the height to the monitor's work-area height minus a margin, and keeps the
    top-centre anchor. The list scrolls inside past that.
  - Sizing the window to its content matters on Windows and X11, where the transparent part of a
    window still catches clicks.
- **Builder, all OSes:** `.title(APP_NAME)` (tao's default title is "tao window", which screen
  readers and Alt+Tab would show), `decorations(false)`, `transparent(true)`, `shadow(false)`,
  `resizable(false)`, `visible(false)`, `skip_taskbar(true)`.
  - Windows also: `no_redirection_bitmap(true)` and `always_on_top(true)`.
  - Linux (X11) also: `always_on_top(true)`.
  - Transparency needs **no** Cargo feature or config in Tauri 2.13.1: `macos-private-api` has been
    a no-op since 2.12.1. **Don't add it**: tauri-build fails unless `app.macOSPrivateApi` matches
    it. Note in DECISIONS that v1's phase 5 note (transparency needs the private API) is outdated.
- **macOS native setup:** in a new `island_macos.rs`, `cfg(target_os = "macos")`, on the main thread
  only (get a `MainThreadMarker::new()`, and bail out on `None`). It runs right after `build()`,
  while the window is still hidden, through `window.ns_window()`.
  - **Dependencies.** These are all already in `Cargo.lock`. With default features, objc2-app-kit
    and objc2-foundation would pull in `objc2-core-video`, a new crate, and compile every framework.
    ```toml
    objc2 = "0.6.5"
    block2 = "0.6.2"
    objc2-foundation = { version = "0.3.2", default-features = false, features = ["std", "NSGeometry", "NSProcessInfo", "NSArray", "NSEnumerator"] }
    objc2-app-kit = { version = "0.3.2", default-features = false, features = ["std", "NSResponder", "NSWindow", "NSScreen", "NSEvent", "block2"] }
    ```
  - **Level:** `setLevel(NSMainMenuWindowLevel + 3)`, i.e. 24 + 3 = 27: above the menu bar, below
    pop-up menus. tao's `always_on_top` uses level 5, below the menu bar; v1's alert cards sit there
    too. On macOS, don't call `always_on_top`, `set_always_on_top` or `set_visible_on_all_workspaces`:
    they overwrite these values. tao resets them only on its own fullscreen paths.
  - `setCollectionBehavior(current | CanJoinAllSpaces | FullScreenAuxiliary | Stationary | IgnoresCycle)`,
    `setHasShadow(false)`, `setMovable(false)`.
  - **Screen:** the `NSScreen` whose frame contains `NSEvent::mouseLocation()` (edges inclusive),
    else `screens[0]`. **On macOS, never pass the tray click position or `cursor_position()` to
    `monitor_from_point`.** Those values are scaled differently from tao's monitor test, so on
    Retina screens they pick the wrong monitor, or none.
  - **Frame,** in Cocoa points with the origin at the bottom left: `x = frame.midX − W/2`,
    `y = frame.maxY − H`, applied with `setFrame_display`. Borderless windows aren't pushed below
    the menu bar.
  - **Notch geometry (macOS 12+).** The selectors don't exist before 12, and an unknown selector
    aborts the app. So guard with
    `NSProcessInfo::processInfo().isOperatingSystemAtLeastVersion(NSOperatingSystemVersion { majorVersion: 12, minorVersion: 0, patchVersion: 0 })`.
    - `has_notch = safeAreaInsets.top > 0`;
    - notch width = `frame.width − auxiliaryTopLeftArea.width − auxiliaryTopRightArea.width`;
    - notch height = `safeAreaInsets.top`;
    - menu bar height = `frame.maxY − visibleFrame.maxY`. **VERIFY** that it is 0 when the menu bar
      auto-hides; fall back to 24 pt then.
    - Don't use `NSStatusBar.thickness` (research saw it report 22 where the menu bar measured 30;
      unconfirmed) or `NSScreen.CGDirectDisplayID` (macOS 26+ only).
    - Re-read on every open, because screens change.
  - **Global mouse-down monitor.** While the island is open, install
    `NSEvent::addGlobalMonitorForEventsMatchingMask_handler`, for left, right and other mouse-down,
    with a `block2::RcBlock` handler that starts the close.
    - Mouse events need no permission; only key events need Accessibility.
    - The handler isn't called for clicks in our own windows; `Focused(false)` covers those.
    - The token is a non-`Send` `Retained<AnyObject>`, so keep it in a `thread_local` on the main
      thread, and remove it with `removeMonitor` on close.
- **Windows placement:**
  - The monitor: `app.monitor_from_point(click.position)` for tray clicks, `cursor_position()`
    otherwise, then the primary monitor. On Windows these are all physical pixels and consistent.
  - The window goes at the top centre of that monitor's `work_area()`:
    `x = wa.x + (wa.width − W·scale) / 2`, `y = wa.y`. This also handles a taskbar at the top.
  - Before `show()`, call `set_position(P)`, `set_size(S)`, then `set_position(P)` again, with P
    and S as physical values from the target monitor's `work_area()` and `scale_factor()`. On
    Windows 11, tao applies Windows' suggested rectangle (position and size) when the DPI changes,
    so neither order alone is safe.
  - **VERIFY:** no taskbar button or Alt+Tab entry while the island is open. If one appears, call
    `set_skip_taskbar(true)` again after `set_focus()`.
- **Linux:**
  - X11: the top centre of the work area of the monitor under the cursor. Transparency needs a
    compositor; without one the corners show black.
  - Wayland: window mode (above). Apps can't position windows or keep them on top there, and a
    window opened from the tray menu may not get focus. Don't use layer-shell: gtk-layer-shell
    needs gtk 0.18, and Tauri uses gtk 0.19.
  - Keep *Open Plug Me Maybe* in the menu.
- **What the page gets:** `IslandInfo { mode, has_notch, notch_w, notch_h, menubar_h, max_h }`, in
  logical px. It is stored in `State` before the window is built and carried by the snapshot
  (`get_state`). Rust sends no "opened" event: Tauri events aren't buffered, so a listener that
  registers after the emit never sees it.
- **States.** One pure, unit-tested state machine: Closed, Opening, Open, Closing, plus `opened_at`,
  `close_began_at` and a `reopen` flag.
  - `toggle_island` (tray left-click, button up):
    - Opening or Open:
      - within 500 ms of the open starting (Windows' default double-click time) → ignore it. It is
        the second click of a double-click, and tray-icon sends a click for each mouse-up;
      - otherwise → `begin_close`.
    - Closing → ignore it.
    - Closed:
      - less than 300 ms since the last close began → ignore it. That close came from this same
        click's focus loss, which Windows delivers first;
      - otherwise → open.
  - `open_main` (the menu's *Open*, the single-instance handover, the no-tray fallback):
    - Opening or Open → focus;
    - Closing → set `reopen`, and open again on `Destroyed`;
    - Closed → open.
  - `begin_close` is idempotent. It records `close_began_at`, emits `island-close`, starts an
    800 ms fallback timer, and removes the macOS monitor.
  - `WindowEvent::CloseRequested` on `main`: if not Closing, call `prevent_close()` and then
    `begin_close`; if Closing, let it close.
  - `WindowEvent::Destroyed` → Closed. Clear `IslandInfo`, and open again if `reopen` is set. If the
    fallback timer fires first, Rust destroys the window.
- **Opening:**
  1. The state machine allows it.
  2. Call `request_user_refresh()` first, so the read overlaps the webview's cold start.
  3. Compute and store `IslandInfo`.
  4. Build the window hidden, and apply the macOS native setup.
  5. On `PageLoadEvent::Finished`, Rust calls `show()` and `set_focus()`.
  6. The page registers its listeners, then calls `get_state`, renders, measures, calls
     `island_resize`, and adds `.open` to play the animation.

  Log timings in release builds (click → build → loaded → shown) to stderr, and record them per OS
  in DECISIONS. **VERIFY** the cold-open latency; research suggests ~0.2–1 s on macOS.
- **Closing: one path for every trigger.**
  - **Triggers:**
    - `WindowEvent::Focused(false)` (island mode only);
    - the macOS global mouse-down monitor;
    - a tray left-click (see States);
    - in the page: Esc, ⌘W / Ctrl+W, the close button, or a click on the transparent padding.
  - The page's own triggers call `closeWindow()` at once. That comes back to Rust as
    `CloseRequested`, which starts `begin_close`, so every trigger takes the same path.
  - On `island-close`, the page:
    1. saves a valid pending settings edit (awaits `setSettings`);
    2. removes `.open` and waits for `transitionend` (≤ 500 ms);
    3. calls `closeWindow()`, which `core:window:allow-close` already permits.
- On macOS, focus may stay with our now-windowless app after the island closes. **VERIFY** by hand.
  If it does, re-activate the app that was frontmost before opening (record it on open). Don't use
  `AppHandle::hide()`, which also hides visible alert cards.
- **NSPanel is the fallback, not the default.** A plain window can become key, because tao's
  `canBecomeKeyWindow` honours `focusable`. If manual tests show activation trouble, switch to
  `tauri-nspanel 2.1.1` (a non-activating panel), after deciding with the user. Signs of trouble:
  focus doesn't return to the previous app, activation is refused, or the island doesn't appear
  over full-screen apps.
  - Research says the crate compiles against Tauri 2.13.1 and swaps the window's class at runtime;
    neither was re-checked.
  - Set `hides_on_deactivate(false)`, and call `to_window()` before destroying the window.

### 5.2 Alert cards
Unchanged: corner cards that never take focus, with the `alert` capability. Transparency is now
free, so they could get rounded corners, but only if the user asks.

### 5.3 Tray
- **Glyph:** a plug (body, two prongs, a short cable), drawn in code with the existing SDF
  primitives in `tray_icon_render.rs`. No image assets: `include_image!` works for fixed art, but
  this would need a file per size and state.
  - **macOS:** a template (alpha-only) image, set with `TrayIconBuilder::icon_templated` and
    `TrayIcon::set_icon_templated`. (`icon_as_template` and `set_icon_with_as_template` have been
    deprecated since 2.13.0.)
    - The canvas is exactly **44 px tall**, with a tight width. Tauri passes scale 1.0 (1 px = 1 pt),
      and tray-icon shrinks the icon to 22 pt tall, so 44 px is the height that stays sharp on Retina
      screens. Today's 64 px icon gets resampled. Keep the glyph about 32 px (16 pt) tall.
    - States: low → a small solid dot cut into the lower-right corner; critical → an exclamation
      badge there; problem (every source failed) → the glyph at half alpha.
    - No colour: a template follows the menu bar's light/dark appearance on its own.
  - **Windows/Linux:** coloured and dual-contrast, as today: a white body with a dark outline
    (`#1F2430`). Low/critical add an amber (`#E0A100`) or red (`#D64541`) dot; problem makes the body
    grey.
    - Windows size: `round(16 × app.primary_monitor().scale_factor())`, i.e. 16, 20, 24, 28, 32…
      Re-read it on each refresh.
      - tao's scale factor follows scale changes during a session. `GetDpiForSystem` doesn't: the
        system DPI is fixed at sign-in.
      - This needs no new windows-sys features.
    - Linux: 32 px.
  - The icon cache keys on (state, size, mode). On Linux, each icon change writes a PNG into a temp
    folder, so change the icon only when the state changes, and never animate it.
  - The state comes from the same `DeviceView.level` the rows use, so the mark, the tags and the
    summary always agree.
- **Tooltip** (Windows and macOS; Linux shows none): `Plug Me Maybe`, the device counts and the most
  urgent battery ("Mouse 8 % — critical"). Measure it in UTF-16 units (≤ 127), not chars.
- **Menu:** built once and edited in place with `line_ops`, as today.
  1. A summary line (disabled): "2 USB · 3 Bluetooth devices".
  2. Device lines (disabled), `name (kinds) — 80 %`, in the island's order without its sections
     (§3.1): the lowest battery first, across USB and Bluetooth, then the devices without a level;
     - a coarse level shows its word, and a line without a level has no `— …`;
     - children follow their receiver, indented with `   ↳ `;
     - at most 8 lines, then `…and N more`. A low or critical device is never cut, and neither is
       its receiver's line; the cap applies to the rest.
  3. One line per problem.
  4. A separator; **Open Plug Me Maybe** (the first action, and the only way in on Linux); Refresh
     now; Pause alerts for 1 h (check); Start at login (check); a separator; Quit.

  Sanitize device text in this order:
  1. strip control characters and tabs (muda puts the accelerator after a `\t` on Windows);
  2. cut it at ~40 chars, ending with `…`;
  3. escape `&` as `&&`.

  Cutting after escaping could split `&&` into a lone `&`.
- Left-click toggles the island on macOS and Windows; `show_menu_on_left_click(false)` stays. Don't
  enable `linux-ksni`: it prints a build warning every time, and tray creation would succeed without
  a tray host, which skips the no-tray fallback.

### 5.4 Capabilities and config
- **One new command, `island_resize(height)`** (logical px). Rust clamps it and keeps the anchor; it
  does nothing in window mode. Like every command, it touches four places:
  - `build.rs` `COMMANDS`;
  - `generate_handler!`;
  - the `main` capability (`allow-island-resize`);
  - `ui/shared.js`.

  The island also uses `get_state`, `set_settings`, `refresh_now` and `core:window:allow-close`. The
  new event `island-close` goes from Rust to the page, and the `main` capability already allows
  listening.
- `tauri.conf.json`: no new keys. No `Info.plist` while IOBluetooth isn't used.
- `src-tauri/Cargo.toml`:
  - all OSes: `nusb`, `futures-core`;
  - macOS: `objc2`, `block2`, `objc2-foundation` and `objc2-app-kit`, as listed in §5.1;
  - Windows: nothing new. `GUID_DEVINTERFACE_HID` is already in the enabled
    `Win32_Devices_HumanInterfaceDevice` feature, and `DEVPKEY_Bluetooth_ClassOfDevice` is defined
    with `key()`.

---

## 6. Frontend (`ui/`)
Plain HTML/CSS/JS, with no framework or bundler and the strict CSP (`style-src 'self'`): set dynamic
styles through the CSSOM, never with inline `style=""`. The contract stays in `ui/shared.js` and
`commands.rs`, plus the command list in `build.rs`.

**The island page** (`index.html`, `main.js` and styles reworked). `styles.css` is shared with
`alert.html`: move the island's rules into a new `island.css` (or keep them clearly apart) without
changing the card's look.
- **Colours:** always black (`#000`) with light text, in both system themes, so it merges with the
  hardware notch.
  - The page sets `color-scheme: dark` and uses the dark token set in both themes. Today the light
    tokens apply unless the system is dark, and they'd be unreadable on black.
  - Text in level colours uses `#f0c050` amber and `#ff8a80` red. Bars stay `#2E9E5B`, `#E0A100` and
    `#D64541`.
  - Re-check v1 phase 9's contrast figures on black.
- **Shape:**
  - The top edge is flush with the screen.
  - Collapsed: the notch rectangle (`--notch-w`, `--notch-h`), or, without a notch, a pill about
    200 px wide and the menu bar's height (about 200 × 32 px on Windows/Linux).
  - Open: the panel, with bottom corner radii of ~24–28 px and concave top "ears" drawn with two
    `radial-gradient` pseudo-elements (`shape()` is too new to rely on).
  - Window mode: no notch shape and no morph. The page is a card that fills the window.
- **Animation, CSS only:**
  - Morph with `clip-path: inset(… round …)`, or with width/height on a small element.
  - A spring curve with `linear(...)` behind `@supports`, and a `cubic-bezier` fallback. Tauri needs
    WebKitGTK ≥ 2.40, and `linear()` arrived with Safari 17.2's WebKit, so WebKitGTK 2.40–2.42 may
    lack it.
  - Open ~400 ms, close ~300 ms; the content fades in after the shape.
  - With `prefers-reduced-motion`: a 150 ms fade and no morph.
  - Don't animate to `height: auto`: measure the content, set a px variable, and call
    `island_resize` (§5.1).
  - The user tunes the curves and radii by eye.
- **Content:**
  - a header: the summary (§1), then icon buttons for *Refresh*, Settings (a gear) and Close, each
    with a label for screen readers and a tooltip;
  - "USB" and "Bluetooth" sections (`<section aria-labelledby>`);
  - rows with:
    - a kind icon (inline SVG in the HTML templates: one per kind group, plus a generic plug for the
      rest);
    - `name` with `(kinds)`;
    - a battery bar when a level exists, or the word for a coarse level;
    - the detail line (components, time left);
  - receivers show their kinds joined with "or", and a "Wireless receiver" subtitle. Their children
    are indented with a connector;
  - a problem banner per section, and an empty state per section ("No USB devices connected");
  - the **Settings** section, behind the gear button (`aria-pressed`). The gear switches the
    island's content from the device list to Settings, like a tab; the gear again, or Back, returns
    to the devices. It holds today's form plus *Show built-in devices*. Every open starts on the
    device list.
- **Settings are saved:**
  - on `change`, as today;
  - when the island closes: on `island-close`, a valid edit that differs from the saved settings is
    saved (awaited) before the close animation. An invalid edit is discarded.

  Whether a window losing focus fires `change` differs between WebKit and WebView2, so the save on
  close is needed.
- **Keyboard:**
  - Focus moves into the island when it opens. Tab order: the header, then the section on show
    (the rows, or the settings form).
  - Esc always closes the island; Back or the gear button leaves Settings. ⌘W / Ctrl+W closes.
  - Labels and `aria-valuetext` stay as today. The status live region only updates when its text
    changes.
- **Kind labels:** mouse, keyboard, keypad, touchpad, pen tablet, game controller, joystick, remote,
  headset, headphones, earbuds, speaker, microphone, audio, webcam, camera, storage, printer,
  scanner, phone, computer, watch, network adapter, security key, card reader, serial device,
  display.

The alert card page is unchanged.

---

## 7. Repo, run, release
- One command still runs it: `cargo run`, `cargo run -- --demo`, `cargo run --release`.
- `scripts/check-linux.sh` and `scripts/check-windows.sh` must pass in every phase. nusb compiles for
  Windows without system libraries (checked with a probe); **VERIFY** the Linux script in phase 6.
- No per-push CI: the user hasn't approved one. `release.yml` stays. At the end, ask the user to run
  a trial release to check the dependency changes build on all three OSes.
- `PLAN §n` references in code comments: this plan keeps §1 (product), §2 (resource budget) and §6
  (frontend), so `Cargo.toml`, `lib.rs`, `windows_ui.rs` and `ui/styles.css` stay valid.
  `monitor.rs` cites §1 for the alert rules, which now live in `docs/PLAN-v1.md` §1: point it there
  (phase 1).

---

## 8. Testing
- **Pure tests, run on every OS:**
  - the `kind.rs` tables: CoD (including the Windows major/minor recombination), appearance, HID
    usages, interfaces, BlueZ labels, macOS `bt_type_*` keys (with a small loctable fixture), UUIDs;
  - `usb/mod.rs`:
    - the hide rules and the built-in tri-state;
    - naming fallbacks and vendor prefixes;
    - receiver detection, including the keyword fixtures;
    - ids, including the empty-chain fallbacks and duplicates;
  - the Linux `removable` walk over fixture trees;
  - the HID report-descriptor parser (one fixture per item rule);
  - Linux receiver children and power_supply linking over fixture trees: a three-interface dj
    receiver, a headset dongle, coarse levels, the ` PID:xxxx` name fallback;
  - `merge.rs`: dedupe, parent resolution, orphans, order;
  - `Sources`: a failing source keeps the others, partial results, problems, the parallel read;
  - service `apply` with problems and coarse levels;
  - `sort_for_display`: sections, the lowest battery first, receiver groups, coarse levels, orphans;
  - the island state machine: every transition, the double-click and focus-loss cases, a reopen
    while closing;
  - the tray model:
    - summary, battery-first order, the cap and the never-cut rule;
    - children and problem lines;
    - the UTF-16 tooltip;
    - the sanitizer order;
  - icon rendering: sizes, states, template images being alpha-only;
  - the island geometry math: notch → collapsed rect, top-centre placement on Windows with scale,
    the height clamp, and the macOS frame math as a pure function of rects.
- **Existing tests to update, by phase:**

  | Phase | About | Tests |
  |---|---|---|
  | 1 | 17 | model `sorts_lowest_first_with_unknown_last` (it moves to `sort_for_display`); the 9 service tests that call `st.apply(..)`, where `apply_sorts_devices_and_reports_alerts` gains sections and `errors_clear_devices_and_are_kept_until_a_good_read` and `snapshot_reflects_the_state` change meaning; the 6 tray tests that build the model with `error`, including `error_replaces_devices_and_greys_the_icon` and the "No devices are reporting a battery level" line; demo `starts_at_the_planned_levels` |
  | 4 | 13 | the 8 `tray_icon_render` tests, and the tray tests that assert `IconKey`, the line format or the tooltip |
  | 6 | 4 | settings `serializes_with_camel_case_keys`, `round_trips_through_json` and `save_then_load_round_trips` (the new `showBuiltIn`); macOS `system_profiler_runs_when_due` (its `ReadRequest` literal) |
  | 8 | 12 | Linux `skips_disconnected_devices_and_devices_without_battery` and `odd_battery_values_are_handled`; Windows `devices_without_a_level_are_dropped` and `devices_without_an_endpoint_are_kept`, plus the other merge tests if `merge`'s signature changes; macOS `system_profiler_runs_when_due`, `system_profiler_output_is_parsed` and `profiler_devices_merge_with_iokit_by_address`; the 4 settings tests that mention `macos_system_profiler` |
- **`docs/TESTING.md`** (manual checks):
  - the island on each OS: a notch Mac and a screen without a notch, an external display, over a
    full-screen app, Spaces and Mission Control, mixed-DPI Windows, the taskbar at the top, X11, and
    window mode on Wayland and without a tray;
  - focus after closing; a tray click while open closes it and doesn't reopen it; double-clicking the
    tray icon leaves the island open; no taskbar button or Alt+Tab entry on Windows;
  - the gear button switches to Settings and back; type a threshold, press Esc, reopen: the value
    was saved;
  - plugging a USB device in and out updates the list within about a second, and its kinds within
    ~2 s on Windows. Also check that built-in devices are absent, and try a hub or dock and
    receivers;
  - the hedgehog-case checklist on Windows, after phase 5 and again after phase 7;
  - Bluetooth connect and disconnect, and that alerts still fire;
  - idle RSS is back at the baseline 60 s after closing the island.

---

## 9. Phases

| # | Branch | What |
|---|---|---|
| 0 | `feature/update-plan` | this plan (already written; committed once the user approves it) |
| 1 | `feature/add-device-sources` | the v1 baseline; the model, `SourceRead`, Sources, merge, problems per source, demo devices |
| 2 | `feature/add-island-window` | the island window: modes, placement, states, dismissal, `island_resize`, a plain page |
| 3 | `feature/add-island-design` | the shape, the animation, kind icons, the rows, the Settings section (gear button) and saving on close |
| 4 | `feature/update-tray-icon` | the plug glyph, its states and sizes, the menu, the tooltip |
| 5 | `feature/move-platform-code` | moves only: win32.rs, iokit.rs, the hedgehog-case source and the shared log |
| 6 | `feature/add-usb-devices` | the nusb source, kinds from interfaces, the built-in filter, hotplug |
| 7 | `feature/add-receivers` | HID usages, receivers, the HyperX mouse under its receiver, Linux children and batteries |
| 8 | `feature/update-bluetooth-devices` | every connected Bluetooth device with its kind, on all three OSes |
| 9 | `feature/update-docs` | strings, README, TESTING, DECISIONS, release notes, measurements |

1. **Model and sources** (§3).
   - First, measure the v1 baseline (§2).
   - The new Device fields and builders, `Kind`, `Transport`, `Coarse`, `DeviceView.depth` and
     `.coarse`, and `sort_for_display`.
   - The `SourceRead` trait change in every backend, then `Sources`, `Reading`, `Problem` and
     `merge.rs`.
   - For now there is still one real source per OS: the existing backend, registered as `bluetooth`.
     On Windows the hedgehog-case flow stays inside it until phase 5.
   - The service and the snapshot carry problems, and the tray shows problem lines instead of
     replacing the device lines.
   - The demo devices (§4.4). Point `monitor.rs`'s comment at PLAN-v1 §1.
   - The old window keeps working with a flat list:
     - it renders `problems`;
     - the empty text no longer says "reporting a battery level", and the list's aria-label no
       longer says "lowest battery first";
     - the `shared.js` typedefs are updated.

   Try `cargo run -- --demo`: the new demo rows appear in the old window and the tray.
2. **Island window** (§5.1).
   - The window, both modes, the macOS native setup and notch geometry, placement per OS.
   - The state machine, `CloseRequested`, the dismissal triggers, `island_resize`, the timing logs.
   - A plain page on black: sections, rows and today's settings form, with no shape or animation
     yet.
   - Measure again (§2).

   Try `cargo run -- --demo` and click the tray icon, double-click it, press Esc, and click
   elsewhere.
3. **Island design** (§6): the notch or pill shape, the morph and reduced motion, dark tokens, kind
   icons, receivers and children, problem banners and empty states, the Settings section behind the
   gear button with saving on close, the close button, keyboard and focus.
4. **Tray** (§5.3): the glyph per OS and state, the Windows size from the scale factor, the cache
   keys, the menu order, the cap, the tooltip and the label sanitizer.
5. **Move platform code**, with no change in behaviour except that the HyperX mouse moves to the USB
   section (as a top-level row until phase 6 lists its receiver):
   - the CfgMgr32/DevGetObjects/HID helpers into `backends/win32.rs`;
   - the IOKit helpers into `backends/iokit.rs`;
   - the hedgehog-case source into `backends/usb/hedgehog.rs` as its own source, with the shared
     diagnostics log (§4.2).

   The user runs the hedgehog-case checklist on Windows.
6. **USB** (§4.1): the nusb listing and the hotplug thread, the hide rules, the built-in filter per
   OS, names and vendor prefixes, the curated tables, kinds from interfaces, ids, and *Show built-in
   devices*.

   Try: plug a USB stick or mouse in and out; the island updates within about a second.
7. **Receivers** (§4.2):
   - HID usages on each OS and the descriptor parser;
   - receiver detection and the "carries" kinds;
   - the HyperX mouse resolved under its receiver;
   - the Linux kernel children and power_supply batteries, including coarse levels.
8. **Bluetooth** (§4.3), on each OS, with the kind tables:
   - Linux: the new filter, the `DEVICE_PROPS`, and the kernel batteries;
   - Windows: the listing rule, the AEP kind keys and the failure policy, plus one log of the raw
     class and appearance values for VERIFY;
   - macOS: IOKit HID devices, all profiler devices, the localized minor types, and the 60 s rule
     instead of the 10-minute one. The `macosSystemProfiler` setting, its UI toggle and
     `ReadRequest.system_profiler` go.
9. **Docs.**
   - Every user-facing string that still says "Bluetooth battery": the Cargo description, module
     docs, README sections, release notes, TESTING.md, the `backends/mod.rs` doc. The README's
     status line ("phase 9 of 10") is updated.
   - README: "where the data comes from", per OS.
   - DECISIONS: a section per phase. The note that the earlier entries refer to PLAN-v1 is already
     in place since phase 0.
   - The final measurements and island open timings per OS in `docs/PERFORMANCE.md` (§2).

### Later (not scheduled; ask the user first)
- **Logitech receivers on Windows/macOS (HID++).**
  - Read the receiver's pairing registers (`0xB5` sub-registers: name, kind) and per-device
    features (0x0005 name/type; 0x1004/0x1000/0x1001 battery) over the vendor interface (usage page
    FF00, reports 0x10/0x11).
  - Windows needs no admin rights. On macOS the receiver's separate interface shouldn't prompt; this
    is unverified.
  - Take only facts from GPL sources (Solaar, logiops). The 0BSD crates `hidpp` and
    `openlogi-hidpp` may be used with attribution.
  - Medium effort, moderate risk: it has to coexist with Logi Options+ and G HUB.
- **HyperX on macOS/Linux.** Linux needs a udev rule for hidraw access.
- **Wi-Fi/LAN devices**, which the user deferred.
- **A short keep-alive after closing the island**, only if cold opens feel slow and the user accepts
  breaking the zero-idle-webview rule for ~30–60 s.
- **IOBluetooth on macOS**, only if IOKit + `system_profiler` miss devices (§4.3).

---

## 10. Decisions and open questions

**Decided by the user on 2026-12-24.** The plan above already follows these:
1. **Order:** the lowest battery first, as in v1, inside the USB and Bluetooth sections (§3.1).
2. **Dongles:** every dongle is handled the same way, whatever its make, and every device has the
   name the OS shows for it (§1, §4.1). Vendor code for the devices behind other receivers stays
   under §9 "Later".
3. **macOS:** *Read headphone and AirPods levels* goes, and `system_profiler` runs at most once a
   minute (§4.3).
4. ***Show built-in devices*** stays, off by default.
5. **Settings** live inside the island, in their own section behind a gear button (§6).

**Still open.** The plan uses these defaults until the user decides:
1. **Tray icon:** a plug with a dot or "!" mark, no battery fill; the app icon stays a battery for
   now. Default: yes.
2. **IOBluetooth:** permission prompts are acceptable to the user, but the plan avoids IOBluetooth
   anyway. Default: avoid it unless devices are missing.
3. **No tray, and Wayland:** a normal window instead of the island? Default: yes.
4. **Cold opens:** each open builds a webview (~0.2–1 s, plus ~0.4 s of animation). Accept that, or
   allow a short keep-alive that breaks the zero-idle-webview rule? Default: accept it, and measure in
   phase 2.
5. **Phones, watches and computers** connected over Bluetooth (e.g. an iPhone for Continuity): list
   them? Default: yes.
6. **Hubs and docks:** hidden, with the devices behind them shown? Default: yes.
7. **macOS version:** keep supporting macOS 10.13+ with a runtime guard for the notch APIs, rather
   than requiring macOS 12? Default: the runtime guard.
