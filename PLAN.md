# PLAN: Plug Me Maybe (Rust + Tauri v2)

You are implementing **Plug Me Maybe**, a small cross-platform (Linux, macOS, Windows) tray app that
watches the battery level of connected Bluetooth devices and warns the user before a device shuts
down. **Main goal: use as few resources as possible while staying easy to extend.**

### Naming
| Where | Value |
|---|---|
| Display name (window titles, tray tooltip, notifications, installers, README) | `Plug Me Maybe` |
| Repo folder, Cargo package and binary | `plug-me-maybe` |
| Rust crate/lib name | `plug_me_maybe` |
| Tauri `identifier` / macOS bundle id | `com.plugmemaybe.app` (the user may change it later) |
| Config folder | whatever Tauri's `app_config_dir()` gives for that identifier |

### How to work: a review gate after every phase (mandatory)
Work through the phases in §9 **one at a time**. At the end of each phase:
1. Build it, run `cargo fmt`, `cargo clippy --all-targets` and `cargo test`, and fix any failures.
2. **Stop. Do not commit and do not start the next phase.** Stage nothing. Leave the changes in
   the working tree so the user can inspect them with `git diff` / `git status`.
3. Post a short review summary:
   - what was done in this phase, and anything that deviates from this plan (and why)
   - the files added or changed (`git status --short`) and the diff size (`git diff --stat`)
   - the test results and anything you could not verify
   - how the user can try it now (exact command, e.g. `cargo run -- --demo`) and what they should see
   - any **VERIFY** item you resolved, and any open question for the user
   - what the next phase will do
4. **Wait for the user's reply.**
   - If they approve, commit with a message like `phase 3: demo backend, service loop, tray`,
     then start the next phase.
   - If they ask for changes, make them, re-run the checks, and post the updated summary. Stop
     again and don't commit until they approve.
   - Never squash, amend, force-push or rewrite earlier commits unless the user asks.

Phase 1 starts with `git init` (no commit until it's approved). Don't push anywhere unless the user asks.

If anything in this plan conflicts with the current Tauri v2 docs or crate APIs, follow the docs
and note what you changed in `docs/DECISIONS.md`. Items marked **VERIFY** are details you must
confirm against the real API or docs before relying on them.

---

## 1. Product requirements

### What the user sees
1. **Tray icon (always present).** A battery glyph that shows the *lowest* device's level, colored
   green (OK), amber (low), red (critical) or grey (no data). The tooltip lists every device with its %.
   - Left-click opens the main window.
   - Right-click opens a menu with one disabled entry per device ("MX Master — 18 %"), then
     *Open window*, *Refresh now*, *Pause alerts for 1 h*, *Start at login* (checkbox) and *Quit*.
2. **Main window (only exists while open).** A list of devices, lowest first. Each row has a name,
   a colored progress bar, the %, and an optional detail line (earbuds: "Left 80 % · Right 7 % ·
   Case 55 %", plus "≈ 25 min left" once an estimate exists). Below the list is a Settings section:
   low threshold (default 20 %), critical threshold (default 10 %), check interval (default 120 s),
   and toggles for system notifications and the on-screen popup.
3. **Low-battery alert (≤ low threshold).** A native system notification:
   "MX Master: 18 % — battery is getting low."
4. **Critical alert (≤ critical threshold).** A native notification **plus** a small frameless,
   always-on-top card in the bottom-right corner of the screen's work area (top-right on macOS).
   It says "Charge now: MX Master" / "8 % left. It will switch off in about 12 min. Plug it in now."
   (when there's no estimate: "It will switch off soon.") and has two buttons, **Remind me in 30 min**
   and **Dismiss**. It must not steal keyboard focus. Several cards stack vertically. A card for a
   device that charges back above the threshold closes itself.
5. **Demo mode:** `--demo` swaps in fake devices that drain quickly, with the monitor's clock sped
   up 60× so time-left estimates appear within seconds. This is used to develop the UI without
   hardware.

### Alert rules (port exactly; unit-test all of them)
- `effective_battery` = the minimum of the main level and all component levels **except "Case"**
  (with earbuds, the weakest bud dies first). If neither exists, the value is unknown and gets no alerts.
- Levels: `Critical` if ≤ critical threshold, else `Low` if ≤ low threshold, else `Ok`.
- Per device, remember the highest level already alerted. Alert only when the current level is
  **higher** than that (one Low alert, then one Critical alert, no repeats).
- Re-arm with hysteresis (margin 5 %): if alerted=Critical and battery > critical+5, drop to Low;
  if alerted=Low and battery > low+5, drop to Ok.
- **Snooze(device, secs)** sets `snoozed_until = now + secs` and resets alerted to `Ok`. While
  snoozed there are no alerts. Afterwards it alerts again at the current level.
- **Pause all** (tray menu) behaves like a global snooze.
- **Time-left estimate:** keep up to 240 `(timestamp, level)` samples per device. If the level jumps
  up by more than 2 % (charging), clear the history. The estimate uses samples from the last 3600 s,
  needs at least 3 samples spanning at least 120 s, and fits a least-squares line. If the slope is
  ≥ ~0 (not draining) there's no estimate; otherwise `minutes = last_level / -slope / 60`, clamped ≥ 0.
- Format it as "less than a minute" (< 1), "about N min" (< 90), or "about X.Y h".
- The monitor takes an injectable clock so the tests are deterministic.

### Non-goals (for now)
- The app does not connect to, pair with, or scan for devices. It only reads what the OS already knows.
- No mobile, no auto-updater, and no code signing in this pass (document how to add them later).

---

## 2. Resource budget (treat this as acceptance criteria)

| State | Target |
|---|---|
| Idle, no window open | **0 webviews alive**, < ~30 MB RSS, ~0 % CPU, no child processes |
| Polling tick | ≤ a few ms of CPU on Linux/Windows. On macOS the expensive source is rate-limited (see §4) |
| Window open | Whatever one webview costs. Freed when the window closes |
| Release binary | Small: `opt-level="s"`, `lto=true`, `codegen-units=1`, `strip=true`, `panic="abort"` |

The rules that achieve this:
1. **Never keep a webview alive in the background.** The main window and the alert cards are
   created on demand and **destroyed** on close, not hidden. The app keeps running with zero
   windows: handle `RunEvent::ExitRequested` and call `api.prevent_exit()` when `code` is `None`
   (a user-initiated close). Quit from the tray calls `app.exit(0)`.
2. **No shelling out** (`powershell`, `ioreg`, `bluetoothctl`) except the one rate-limited
   `system_profiler` call on macOS. Use native OS APIs.
3. **Event-driven where the OS supports it** (BlueZ signals on Linux), with slow polling as a fallback.
4. **The default poll interval is 120 s** (the setting accepts 30–900). Battery levels change slowly.
5. **Only push updates to the UI when the data actually changed**, and only if a window exists.
6. **Redraw the tray icon only when its rendered state changes** (bucket the level to 5 % steps + color).
7. On macOS, run as an accessory app (no Dock icon): `app.set_activation_policy(ActivationPolicy::Accessory)`.

At the end, measure idle RSS and CPU on the dev machine with the window closed for 5 minutes and
record the numbers in `docs/PERFORMANCE.md`.

---

## 3. Architecture

```
plug-me-maybe/
├─ Cargo.toml                 # workspace; makes `cargo run` work from the repo root
├─ rust-toolchain.toml        # channel = "stable"
├─ README.md  LICENSE  .gitignore
├─ docs/ DECISIONS.md  PERFORMANCE.md
├─ ui/                        # static frontend, no build step, no Node required
│  ├─ index.html  main.js  styles.css     # main window
│  ├─ alert.html  alert.js                # critical card
│  └─ shared.js                           # invoke/listen helpers, formatting, colors
├─ src-tauri/
│  ├─ Cargo.toml  build.rs  tauri.conf.json
│  ├─ capabilities/default.json           # least-privilege permissions for both windows
│  ├─ icons/                              # app icons (generate with `cargo tauri icon` from one PNG)
│  └─ src/
│     ├─ main.rs              # #![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
│     ├─ lib.rs               # builder, plugins, setup, run-event loop
│     ├─ model.rs             # Device, Level, Alert (serde-serializable)
│     ├─ monitor.rs           # pure alert logic + estimator (§1), heavily unit-tested
│     ├─ settings.rs          # load/save JSON in app_config_dir, validation, defaults
│     ├─ service.rs           # the core loop: backend → monitor → tray/notify/windows
│     ├─ tray.rs              # tray creation, menu rebuild, tooltip
│     ├─ tray_icon_render.rs  # draws the battery glyph into an RGBA buffer (no image crates)
│     ├─ windows_ui.rs        # open/close the main window and alert cards, positioning, stacking
│     ├─ commands.rs          # #[tauri::command] functions for the frontend
│     └─ backends/
│        ├─ mod.rs            # trait + platform selection
│        ├─ linux.rs  windows.rs  macos.rs  demo.rs
└─ .github/workflows/ ci.yml  release.yml
```

### Core data flow
```
backend (events or poll) ──► service task ──► Monitor::update() ──► alerts
                                   │                                   │
                                   ├─► tray (icon/tooltip/menu, if changed)
                                   ├─► emit "devices-updated" (only if a window exists)
                                   └─► notifications + alert cards ◄────┘
frontend ── invoke ──► commands (get_state, set_settings, snooze, refresh_now, dismiss_alert)
```
- Keep the state in one `AppState` behind a `std::sync::Mutex` (or `parking_lot`) managed by Tauri:
  devices, settings, monitor, paused_until.
- The service runs on Tauri's async runtime (`tauri::async_runtime::spawn`). It waits on
  `tokio::select!` over a backend change stream, a refresh-now channel, and an interval timer.
- Each tick runs the platform read on `spawn_blocking` when the API is blocking (Windows/macOS).

### Backend trait
```rust
pub trait Backend: Send + Sync + 'static {
    /// Read the current devices. Blocking implementations are fine; the service wraps them.
    fn read(&self) -> anyhow::Result<Vec<Device>>;
    /// Optional change notifications; the default is None (poll only).
    fn subscribe(&self) -> Option<tokio::sync::mpsc::Receiver<()>> { None }
}
```
`Device { id: String, name: String, battery: Option<u8>, components: BTreeMap<String,u8>, source: &'static str }`.
Use the MAC address as `id` where possible so the same physical device merges across sources.
Every backend splits **I/O** from **parsing**: the parse functions are pure and unit-tested
with fixtures, so tests run on any OS.

---

## 4. Platform backends

### Linux: BlueZ over D-Bus (`zbus`, tokio feature)
- On the system bus, call `org.freedesktop.DBus.ObjectManager.GetManagedObjects` on `org.bluez` at `/`.
- Keep objects that have both `org.bluez.Device1` (with `Connected == true`) and
  `org.bluez.Battery1` (`Percentage: u8`). Name = `Alias`, falling back to `Name`, then `Address`.
  id = `Address`.
- **Event-driven:** subscribe to `InterfacesAdded` / `InterfacesRemoved` and to
  `org.freedesktop.DBus.Properties.PropertiesChanged` for paths under `/org/bluez`. Any signal
  touching `Battery1` or `Device1.Connected` triggers a re-read, debounced by 500 ms. Keep the
  interval poll as a safety net.
- If BlueZ isn't running, show the status "Bluetooth service not available" instead of crashing,
  and retry on the next tick.
- README note: classic headsets report battery over HFP only with `Experimental = true`
  in `/etc/bluetooth/main.conf` (then `sudo systemctl restart bluetooth`). **VERIFY** this against
  the current BlueZ documentation.

### Windows: native PnP device property (`windows` crate)
- The value Windows shows in Settings → Bluetooth is the device property
  `DEVPKEY_Bluetooth_Battery` = `{104EA319-6EE2-4701-BD47-8DDBF425BBE5}`, pid `2`, type BYTE.
- Enumerate present device nodes (SetupAPI `SetupDiGetClassDevsW(NULL, NULL, NULL,
  DIGCF_PRESENT | DIGCF_ALLCLASSES)` or CfgMgr32 `CM_Get_Device_ID_ListW`). Keep instance IDs that
  start with `BTHENUM\` or `BTHLE\`, read the property with `SetupDiGetDevicePropertyW` /
  `CM_Get_DevNode_PropertyW`, and read the friendly name (`DEVPKEY_Device_FriendlyName`).
- One physical device often has several nodes (Hands-Free, A2DP, LE). Extract the 12-hex-digit MAC
  from the instance ID, merge by MAC, keep the shortest friendly name and the lowest level.
- **VERIFY** how to tell whether a device is currently *connected* (the battery property can be
  stale for disconnected devices). Look into `DEVPKEY_Device_IsConnected`-style properties and the
  Windows.Devices.Bluetooth WinRT APIs (`BluetoothDevice.ConnectionStatus` /
  `BluetoothLEDevice.ConnectionStatus`). Document the choice in DECISIONS.md.
- Optional later: a `CM_Register_Notification` or `DeviceWatcher` for change events. Polling is
  microseconds here, so it isn't required.
- No console window may ever flash.

### macOS: IOKit + a rate-limited system_profiler
- **IOKit (cheap, every tick):** iterate IORegistry services that have a `BatteryPercent` property
  (e.g. `IOServiceMatching("AppleDeviceManagementHIDEventService")`, **VERIFY** which classes to
  match, or walk the registry). Read `Product`, `BatteryPercent` and `DeviceAddress`
  (normalize `aa-bb-…` → `AA:BB:…`). This covers Magic Mouse, Keyboard, Trackpad and many HID devices.
  Use `io-kit-sys` + `core-foundation`. Release every CF/IO object (no leaks; check for them).
- **AirPods / Beats (Left/Right/Case):** use `system_profiler SPBluetoothDataType -json`. It's
  expensive (~1 s), so run it **at most every 10 minutes**, plus on *Refresh now*, and make it
  switchable in Settings. Parse `SPBluetoothDataType[*].device_connected[*].{name: props}` with keys
  `device_batteryLevelMain`, `device_batteryLevelLeft`, `device_batteryLevelRight`,
  `device_batteryLevelCase` ("85%" strings) and `device_address`. Merge with IOKit by address; IOKit
  wins for the main level. **VERIFY** these key names on the current macOS.
- Notifications on macOS only work properly from a bundled `.app`. Document this for `cargo run`.

### Demo
- Headphones 34 % (−1.5/tick), Mouse 18 % (−1/tick), Keyboard 72 % (−0.3/tick), and Earbuds with
  Left 26 / Right 22 / Case 60, draining. A 3 s tick. The monitor clock is `now * 60`.

---

## 5. Tauri specifics

- **Cargo features/plugins:** `tauri` with `tray-icon` (and `image-png` only if needed);
  `tauri-plugin-notification`, `tauri-plugin-autostart`, `tauri-plugin-single-instance` (a second
  launch just opens the main window). Avoid other plugins unless needed. Settings are a hand-written
  serde JSON file; no store plugin is needed.
- **tauri.conf.json:** `"app": { "windows": [], "withGlobalTauri": true }`. No windows are created
  at startup. `build.frontendDist = "../ui"`, with **no** `devUrl` and **no** `beforeDevCommand`, so
  plain `cargo run` works without Node or the Tauri CLI. Set a strict CSP (`default-src 'self'`).
- **Windows are created in Rust** with `WebviewWindowBuilder`:
  - main: label `main`, 420×560, resizable, centered, title "Plug Me Maybe".
    If it already exists, `show()` + `set_focus()` instead of creating another.
  - alert: label `alert-<sanitized device id>`, ~380×130, `decorations(false)`,
    `always_on_top(true)`, `skip_taskbar(true)`, `resizable(false)`, `focused(false)`,
    `visible(false)` until positioned, then shown. Positioned from
    `primary_monitor()?.work_area()`. **VERIFY**: `work_area` is in physical pixels; convert using
    the scale factor. Stack cards upward with a 10 px gap and re-layout when one closes. Pass the
    alert payload via the URL query string or an `init` event.
- **Capabilities:** the main window may call its commands and receive `devices-updated`. Alert
  windows may only call `snooze`, `dismiss_alert` and `get_alert`. No filesystem, shell or HTTP permissions.
- **Notifications:** notification plugin. Respect the user's toggle. Don't request permission in a
  loop. Ask once and remember a denial.
- **Autostart:** plugin, toggled from the tray menu (checkbox reflects the real state).

### Tray icon rendering
Draw the icon in code into a 32×32 RGBA buffer (plus 64×64 for HiDPI if the API supports it):
a rounded battery outline, a terminal nub, and a fill rect proportional to the level in the level
color. Use a white body under a dark outline so it reads on light and dark bars. Cache it by
(bucketed level, color). No image-decoding crates.

---

## 6. Frontend (ui/): plain HTML/CSS/JS, no framework, no bundler
- Use `window.__TAURI__.core.invoke` and `window.__TAURI__.event.listen`.
- Support system light/dark via `prefers-color-scheme`. Use CSS variables for the three level
  colors (`#2E9E5B`, `#E0A100`, `#D64541`, grey `#8A8F98`). Use the system font stack.
- The main window: header (status text + Refresh button), device list, settings form (validate
  critical < low and save on change), and an empty state ("No connected Bluetooth devices are reporting
  a battery level. If your OS shows a battery % for a device, it should appear here."), plus an
  error banner when the backend fails.
- The alert card: dark card, left accent bar in the level color, small battery glyph (inline SVG),
  title, message and two buttons. The card closes itself when it receives an "alert-resolved" event.
- Keep the frontend↔backend contract in one place (`ui/shared.js` + `commands.rs`) so a later move
  to Vite + Svelte/React only replaces `ui/`. Document how in README "Extending".

---

## 7. Repo, one-command run, CI

- The root `Cargo.toml` workspace has `members = ["src-tauri"]` and the `[profile.release]` settings from §2.
- **One command:** `cargo run` (or `cargo run -- --demo`) from the repo root builds and starts the app.
  Parse args with `std::env::args` (no clap): `--demo`, `--interval <secs>`, `--version`.
- `README.md`: what it does, screenshots placeholder, **prerequisites per OS** (Rust via rustup;
  Windows: MSVC Build Tools + WebView2, already present on Win 10/11; macOS: Xcode Command Line Tools;
  Debian/Ubuntu: `sudo apt install libwebkit2gtk-4.1-dev build-essential curl wget file libxdo-dev
  libssl-dev libayatana-appindicator3-dev librsvg2-dev`, **VERIFY** against
  https://v2.tauri.app/start/prerequisites/), the run commands, where battery data comes from per OS
  (and its limits), GNOME needing the AppIndicator extension for tray icons, how to build installers,
  and "Extending".
- `LICENSE`: **ask the user which license** (suggest MIT). Don't guess.
- `.gitignore`: `target/`, `.DS_Store`, editor folders.
- `ci.yml` (push/PR): a matrix of ubuntu-latest, macos-latest and windows-latest running `cargo fmt --check`,
  `cargo clippy --all-targets -- -D warnings` and `cargo test`. Install the Linux system deps first.
  Cache with `Swatinem/rust-cache`.
- `release.yml` (on tag `v*`): `tauri-apps/tauri-action` builds installers (Windows .msi/.exe,
  macOS .dmg for both arm64 and x86_64, Linux .deb/.AppImage) and attaches them to a draft GitHub
  Release. Set `LSUIElement=true` for macOS through the bundle config. Document that the builds are
  unsigned (Gatekeeper/SmartScreen warnings) and what signing would need.

---

## 8. Testing
- `monitor.rs`: every rule in §1 (escalation, no repeats, hysteresis re-arm, snooze, pause, estimator
  with a draining/flat/charging history, earbuds ignoring the case, the time formatter).
- Parsers with fixtures in `src-tauri/tests/fixtures/`: BlueZ managed-objects (built in code),
  Windows instance-ID → MAC + merge of multiple nodes, a macOS IOKit property map → Device, and
  system_profiler JSON (AirPods connected, speaker without battery, a not-connected device ignored).
- `tray_icon_render`: the buffer size is right, the fill width grows with the level, and the cache hits.
- Settings: defaults, round-trip, invalid values clamped, unknown keys ignored.
- Manual checklist in `docs/TESTING.md`: run `--demo`, see the low notification and then the critical
  card stack, snooze, dismiss, close the window (the process must keep running with no webview
  processes), quit from the tray, and launch twice (single instance).

---

## 9. Phases (each one ends at the review gate described at the top: stop, summarize, wait for approval, then commit)

1. **Skeleton:** workspace, Tauri app with no windows, tray with Quit, `prevent_exit`, release
   profile, `.gitignore`, README stub. `cargo run` shows a tray icon and keeps running.
2. **Core logic:** `model.rs`, `monitor.rs`, `settings.rs` with full unit tests.
3. **Demo backend + service loop + tray:** dynamic icon, tooltip and menu; `--demo` works end to end in the tray.
4. **Main window:** on-demand creation/destruction, commands, the `devices-updated` event, settings UI.
5. **Alerts:** notifications plus alert cards (positioning, stacking, snooze/dismiss, auto-close on recovery).
6. **Linux backend** (event-driven) + tests.
7. **Windows backend** + tests (parsers are tested on every OS, the FFI only on Windows).
8. **macOS backend** + tests.
9. **Polish:** autostart, single instance, pause alerts, error states, accessibility (keyboard
   navigation, labels, sufficient contrast).
10. **CI + release workflows, final README**, and performance measurements in `docs/PERFORMANCE.md`.

If you can't test a platform backend on this machine, make it compile (use `cargo check --target`
where practical, otherwise rely on CI), keep its parsing fully unit-tested, and list in the final
summary exactly what was and wasn't verified on real hardware.
