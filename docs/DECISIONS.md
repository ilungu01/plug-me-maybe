# Decisions and deviations from PLAN.md

This log records where the implementation differs from PLAN.md or fills in a detail it left open.

The sections up to and including "The dongle log" refer to the first plan, the battery monitor, which
is now `docs/PLAN-v1.md`; its "§n" references point there. The "Device list, phase N" sections refer
to the current `PLAN.md`.

## Phase 1: skeleton

- **Tauri 2.13 / tauri-build 2.8, Rust ≥ 1.92.** These are the latest stable 2.x releases. Tauri 3 is
  in alpha, and the plan targets v2. Their MSRV is 1.92, so `src-tauri/Cargo.toml` sets
  `rust-version = "1.92"`. `rust-toolchain.toml` uses `channel = "stable"`, as planned. An older
  local stable toolchain must be updated with `rustup update stable`.
- **Edition 2024, workspace resolver 3.**
- **The library is a plain `rlib`.** Tauri's template also builds `staticlib`/`cdylib`, but only
  mobile targets need those, and mobile is a non-goal. Dropping them speeds up builds.
- **Tray icon in phase 1** is the app's default window icon (the bundle icon embedded by
  `generate_context!`). The code-drawn battery glyph arrives in phase 3.
- **`show_menu_on_left_click(false)`** keeps left-click free for "open main window" (phase 4).
  In Tauri ≥ 2.2 this replaces the deprecated `menu_on_left_click`.
- **App icons** in `src-tauri/icons/` are placeholders: a white battery outline with a green fill on
  a dark rounded square. They were drawn with a small script, not `cargo tauri icon`, because the
  Tauri CLI isn't required to work on the project. To replace them, run
  `cargo install tauri-cli` and then `cargo tauri icon path/to/1024.png`.
- **CSP** is `default-src 'self'; script-src 'self'; style-src 'self'; img-src 'self' data:`.
  Tauri adds its own IPC origins at build time. This gets checked once real windows exist (phase 4).
- **`src-tauri/gen/` is gitignored.** `tauri-build` regenerates the ACL schemas there on every build.

## Phase 2: core logic

- **The global pause lives in `Monitor`,** not next to it in `AppState` as §3 sketches. Pause is a
  global snooze, so keeping it beside the per-device snooze means one place, and one test suite,
  covers both. `AppState` will hold the monitor.
- **`Monitor::update` returns `Update { alerts, resolved }`.** `resolved` lists devices whose
  critical alert re-armed (battery > critical + 5). Phase 5 uses it to close those alert cards.
  The plan says "charges back above the threshold". Using the hysteresis margin instead stops a
  card from flickering when the level wobbles around the threshold.
- **Re-arm steps run in sequence in one update.** A device that charges from critical to full
  between two ticks drops Critical → Low → Ok at once, so it gets a fresh Low alert later.
- **Clocks:** `SystemClock` uses wall time (`SystemTime`), not `Instant`. On macOS `Instant` stops
  during system sleep, which would stretch snoozes. `ScaledClock` (demo) speeds up time relative
  to its start. Any `Fn() -> f64` closure is a `Clock`, which the tests use.
- **Device state is kept across short disconnects,** so reconnecting doesn't repeat alerts. It's
  dropped after 24 h without a report, so memory stays bounded.
- **"Not draining"** means a fitted slope ≥ −1e-6 %/s (about 0.004 % per hour).
- **Settings:**
  - Keys are camelCase, both in the file and over IPC, so `ui/` can use them as-is.
  - Ranges are low 2–95 %, critical 1–94 % and interval 30–900 s. `critical < low` is enforced
    by lowering critical.
  - Parsing goes through `serde_json::Value`, field by field. A wrong type resets only that field
    and out-of-range numbers are clamped. `Deserialize` uses the same path, so values from the
    frontend are validated the same way.
  - Saving writes a temp file and renames it into place.
  - The `macosSystemProfiler` toggle from §4 already exists. Remembering a notification-permission
    denial is left to phase 5.
- **No new crates:** `serde`/`serde_json` were already in the dependency tree through Tauri. The
  tests use a small temp-dir helper instead of `tempfile`.

## Phase 3: demo backend, service loop, tray

- **Tray updates always run on the main thread** (`app.run_on_main_thread`). Tauri's tray and menu
  calls block a background thread until the main thread runs them. If the service updated the tray
  directly while a menu handler on the main thread waited for the same lock, the app would
  deadlock. The app-state lock is never held across a tray or window call.
- **Parts of phase 9 came early:** *Refresh now* and *Pause alerts for 1 h* are in the tray menu
  already, because the monitor and the service loop support them and they cost a few lines.
  *Pause* is a checkbox that also resumes, and the tooltip says "Alerts paused". *Open window*
  (phase 4) and *Start at login* (phase 9) are not in the menu yet.
- **Demo levels are a function of elapsed time** (one step per 3 s), not of how often the backend
  is read, so *Refresh now* doesn't speed up the drain. A device that runs empty is "recharged" to
  100 % and drains again. That also exercises history clearing and recovery.
- **Demo earbuds** drain Left 0.8, Right 1.0 and Case 0.25 % per tick. The plan only says
  "draining".
- **`--interval` accepts 1–3600 s** (the setting accepts 30–900), so developers can poll fast. It
  also overrides demo's 3 s tick. Unknown arguments only print a warning, because macOS and
  autostart entries can pass arguments of their own.
- **The read runs on `spawn_blocking` for every backend,** including the cheap demo one. The extra
  thread hop costs microseconds and keeps the loop the same for all backends.
- **A failed read clears the device list and shows the error.** Stale levels would mislead. The
  loop keeps polling, so it recovers on its own.
- **`devices-updated` (phase 4) and notifications (phase 5)** are stubs in `service::tick`. For
  now, alerts are printed to stderr, which shows the pipeline working in `cargo run -- --demo`.
- **The tray icon** is 64 px on macOS (drawn at 2× on Retina) and 32 px elsewhere. Its nub has a
  white core like the body, so it shows on dark bars too. `icon_as_template` is deprecated in
  Tauri 2.13 and non-template is already the default, so it isn't called.
- **Tooltips are cut at 127 characters** (the Windows limit), dropping whole lines and ending with
  "…".
- **Without `--demo` this phase shows an error line** ("isn't supported on this OS yet. Try
  --demo"), until phases 6–8 add the real backends.
- **New crates:** `anyhow` and `tokio` (`sync`, `time`, `macros`). Both were already in the
  dependency tree through Tauri.

## Phase 4: main window

- **Each command is a permission.** `build.rs` declares the commands through
  `tauri_build::AppManifest::commands`, so Tauri generates `allow-get-state`, `allow-set-settings`
  and `allow-refresh-now`. A window can call only what its capability grants. Without the
  manifest, every window could call every command. Tauri writes the generated permission files to
  `src-tauri/permissions/autogenerated/` on each build, so that folder is gitignored. The command
  list lives in three places: `build.rs`, `generate_handler!` in `lib.rs`, and `ui/shared.js`.
- **The capability file is still `capabilities/default.json`,** now with the identifier
  `main-window`. Phase 5 adds a separate capability for the alert cards. Their permissions differ,
  and one capability per file is the simplest layout Tauri supports.
- **The window is created hidden and shown when its page has finished loading** (`on_page_load`),
  so it doesn't flash a blank white frame in dark mode. Closing destroys it. Tauri's default close
  behavior isn't overridden.
- **`devices-updated` carries the whole snapshot** (devices, settings, error, paused, demo
  mode, platform), the same object `get_state` returns. With a handful of devices, a diff
  protocol isn't worth it. It's sent only when the data changed and only to the `main` window, if
  that window exists. *Pause* also triggers a push, because the window shows "alerts paused".
- **`set_settings` triggers a re-check,** so new thresholds recolor the devices and a new interval
  applies at once. It doesn't wait for the old interval's timer. Values are validated twice: the
  form checks ranges and that critical < low, and the backend clamps whatever arrives (see phase
  2).
- **Settings save on `change`** (blur or Enter for number fields), not on every keystroke.
- **Bar widths are set through `element.style`** (the CSS object model) rather than inline
  `style=""` attributes, which the strict CSP (`style-src 'self'`) would block.
- **Left-click on the tray opens the window.** Linux tray hosts (AppIndicator) don't report
  clicks, so the menu also has *Open window*.
- **The macOS-only "AirPods and Beats" toggle** is hidden on other platforms. The snapshot carries
  `platform` for this.

## Fix: the tray menu closed on every level change

- **Symptom:** with the tray menu open, any level change (e.g. 10 % → 9 %) closed it.
- **Cause:** each update built a new menu and swapped it in with `set_menu`. On macOS, `muda`
  calls `cancelTrackingWithoutAnimation()` when the old menu is dropped, which closes the menu
  the user has open. Windows has the same problem with a replaced popup menu.
- **Fix:** the menu is built once. Updates edit it in place: device lines change their text,
  lines are inserted or removed when devices appear or disappear, and the *Pause* checkbox is set.
  The edits are computed against the text each item actually shows (`line_ops`, unit-tested), so
  no-op updates make no calls and a failed edit corrects itself on the next refresh. Icon and
  tooltip updates were already safe; `set_icon` only swaps the button image.

## Phase 5: alerts

- **Cards never take focus.** They are built with `focused(false)`, `focusable(false)` and
  `accept_first_mouse(true)`:
  - macOS: the window can't become key or main, and the first click on a button acts at once.
  - Windows: `WS_EX_NOACTIVATE`, shown with `SW_SHOWNOACTIVATE`.
  - Linux: `accept_focus(false)`.

  This also means the card's buttons aren't reachable from the keyboard. That's deliberate,
  since the card must not take keyboard focus. The notification carries the same message.
- **The backend closes a card when its device recovers,** instead of sending `alert-resolved` for
  the card to close itself (§6). It needs no extra permission, and it works even if the page is
  stuck. "Recovered" means re-armed past critical + 5 % (see phase 2).
- **Open cards stay current:** each pass updates the card's % and estimate and sends
  `alert-updated` to that card only. Otherwise a card would still say "8 % left" at 3 %. The card
  of a device that disconnects keeps its last text, since it may have just switched off.
- **Card commands act on the calling window only.** `get_alert`, `snooze` and `dismiss_alert`
  take no device id; they look up the card by the caller's window label. A card can't touch
  another device, and `snooze` has a fixed 30 minutes, so a card can't snooze for days.
  `snooze`/`dismiss_alert` are async, so the window is closed from outside its own IPC callback.
- **Cleanup on `WindowEvent::Destroyed`:** however a card goes away (a button, recovery, the OS),
  the `Destroyed` handler removes it from `State::cards` and re-stacks the rest.
- **Layout:** the cards are 380×136 logical px, 16 px from the work-area edge, with a 10 px gap.
  Positions are computed in physical pixels from `primary_monitor().work_area()` and its scale
  factor (the **VERIFY**: `work_area` is physical), and set with `set_position` while the card is
  still hidden. Stacks that would run off the screen are clamped to it. On **Wayland** the
  compositor decides where windows go, so the cards may not land in the corner there (X11 is
  fine).
- **The card window is square and dark,** with no transparency. Rounded corners would need a
  transparent window, which on macOS needs Tauri's `macos-private-api` feature, and that isn't
  allowed in the App Store.
- **Notification permission:** on desktop, the plugin always reports `Granted`; the OS controls
  notifications in its own settings. The app checks once per run, requests if the answer is
  "prompt", and remembers a denial for the rest of the run, so it never asks in a loop. It
  doesn't persist this between runs, because there's nothing on desktop to persist.
- **Under `cargo run` on macOS, notifications come from Terminal.** The plugin uses
  `com.apple.Terminal` in dev builds; only a bundled app gets its own identity. This is noted in
  `docs/TESTING.md`.
- **Wording** (in `model.rs`, unit-tested):
  - Low: "Battery low" / "MX Master: 18 % — battery is getting low."
  - Critical notification: "Battery critical" / "MX Master: 8 % — plug it in now. It will switch
    off in about 12 min."
  - Card: "Charge now: MX Master" / "8 % left. It will switch off in about 12 min. Plug it in
    now." Without an estimate, the card says "It will switch off soon."
- **The phase 3 stderr alert lines are gone.** Notifications replace them.

## Phase 6: Linux backend (BlueZ)

- **zbus 5, `tokio` feature, default features off.** The Linux build already contains zbus 5
  (via `tauri-plugin-notification`) and zbus 6 (via `notify-rust`). Reusing 5 adds no new crate.
  `futures-util` (already in the tree) provides `select_all` over the three signal streams.
- **Sync `read()` over async zbus:** the service runs `read()` on a blocking thread, which blocks
  on Tauri's runtime (`async_runtime::handle().block_on`). Blocking there is allowed, and the
  `Backend` trait stays the same for every OS. The D-Bus connection is reused between reads and
  dropped after an unexpected error, so the next read reconnects.
- **Error messages:**
  - `ServiceUnknown` or `NameHasNoOwner` from `org.bluez` → "Bluetooth service not available".
  - No system bus at all → "Can't reach the system D-Bus: …".
  - The service loop keeps polling, so the app recovers on its own.
- **Signals:** three match rules.
  - `PropertiesChanged` under `/org/bluez`.
  - `InterfacesAdded`/`InterfacesRemoved` on `/`.
  - `NameOwnerChanged` for `org.bluez`, an addition so devices reappear as soon as BlueZ
    restarts.

  A read is triggered by:
  - any `Battery1` change
  - `Device1.Connected` or `Device1.Alias` changing (Alias is an addition, so renames show)
  - `Device1`/`Battery1` interfaces being added or removed
- **"Debounced by 500 ms"** is implemented as coalescing: the first relevant signal starts a
  500 ms window, later signals in that window are swallowed, then one read happens. A
  continuous stream of signals therefore can't postpone reads forever, which a resetting
  debounce would allow. If the bus or BlueZ goes away, the watcher retries every 60 s, and
  polling covers the gap.
- **Only `Device1` and `Battery1` are converted** from `GetManagedObjects`; the rest of the reply
  is dropped right away.
- **Component batteries:** current BlueZ (doc dated Oct 2023) can publish per-component
  batteries as separate `Battery1` objects (`…/dev_XX/battery_<id>`, marked experimental). They
  link to their device through the `Device` property, or through the parent path if that property
  is missing. They become components named after `Identifier`, e.g. "left" → "Left". A "case"
  battery is then ignored by the alert rules, as for any device. A device with only component
  batteries is kept, an extension of §4's "has `Battery1`" rule.
- **VERIFY resolved (`Experimental = true`):** current BlueZ docs no longer mark
  `BatteryProviderManager1` or `Battery1.Percentage` as experimental. A 2023 patch removed the
  marker, and the docs don't mention `main.conf`. PipeWire/PulseAudio use that API to forward HFP
  headset levels. So `Experimental = true` is only needed on older BlueZ, and the README says
  that. Sources: BlueZ `doc/org.bluez.BatteryProviderManager.rst` and `doc/org.bluez.Battery.rst`
  (master), plus the 2023 patch thread on lore.kernel.org.
- **How the Linux build was checked on macOS** (no Linux machine or Docker here, and no CI for
  now; `scripts/check-linux.sh` repeats this): `cargo check` and `cargo clippy -- -D warnings` for `aarch64-unknown-linux-gnu`.
  - Each GTK/WebKit `system-deps` library was given `SYSTEM_DEPS_<NAME>_NO_PKG_CONFIG=1` and
    `SYSTEM_DEPS_<NAME>_LIB=placeholder`.
  - `PKG_CONFIG` pointed at a stub that reports success, for `libdbus-sys`.
  - This type-checks everything, including the zbus code, but links nothing and runs nothing.
- **Linux build prerequisite to verify in phase 10:** `tao` 0.38 links `libdbus` on Linux
  (`dbus` → `libdbus-sys`), so building needs `libdbus-1-dev` and `pkg-config`. The plan's apt
  list doesn't name them; they may come in through the WebKit dev packages. To be checked
  against the Tauri prerequisites page.

## Linux check script

- **`scripts/check-linux.sh`** (at the user's request, since there's no CI) runs the phase 6
  cross-check: `cargo check` and `cargo clippy -D warnings` for a Linux target. It reads the
  `system-deps` library names from `cargo metadata --filter-platform <target>` instead of a
  hard-coded list, so dependency updates don't break it. The `pkg-config` stub lives in a temp
  folder that is removed on exit. On a Linux host it runs the normal clippy and tests instead.
  It needs `rustup` and `python3`, the latter only to read the metadata JSON.
- It was confirmed to exit non-zero (101) on a Linux-only type error.

## Phase 7: Windows backend

- **One API for everything: `DevGetObjects` (DeviceQuery, `windows-sys` 0.61).** The plan named
  SetupAPI or `CM_Get_Device_ID_ListW` for the nodes. The connection check below needs the
  device-query API anyway, and it can also list the nodes with their properties in one call
  (filter: `IsPresent` and enumerator `BTHENUM`/`BTHLE`/`BTHLEDEVICE`). One API, one way to free
  results, no buffer-size loops. A read is two calls. `windows-sys` 0.61 is already in the
  Windows dependency tree (tray-icon, muda), so this adds no crate.
- **Minimum Windows 10 1809:** `DevGetObjects` exists since then, and its DLL is imported at load
  time. Every Windows version still in support is newer.
- **VERIFY resolved (is the device connected?):** the battery property keeps its last value after
  a device disconnects. I chose the documented association-endpoint property
  `System.Devices.Aep.IsConnected` (`{A35996AB-11CF-4935-8B61-A6761081ECDF}`, 7). Settings and the
  WinRT `BluetoothDevice` APIs are built on these endpoints.
  - The query asks only for **paired** endpoints (`System.Devices.Aep.IsPaired`, pid 16) of the
    Bluetooth and Bluetooth LE protocols (`{e0cbf06c-…}`, `{bb7bb05e-…}`). Microsoft's docs say
    asking for unpaired devices is what makes Windows scan.
  - The endpoints are matched to nodes by MAC address: `System.Devices.Aep.DeviceAddress` (pid
    12), or else the end of the endpoint's ID.
  - Rejected: WinRT `BluetoothDevice.ConnectionStatus` (needs the heavy `windows` crate's WinRT
    projection and async calls per device); the community-known node property
    `{83DA6326-97A6-4088-9453-A1923F573B29}, 15` (not in the SDK headers, undocumented);
    `DEVPKEY_DeviceContainer_IsConnected` (one more lookup per device, through container IDs).
  - **Fail-open:** a device is hidden only when its endpoint says "not connected". If the endpoint
    query fails, an endpoint has no `IsConnected` value, or no endpoint matches the MAC, the device
    stays visible with its level. A stale level is better than a device that silently vanishes.
    The failure is logged once.
- **Names:** the endpoint's `System.ItemNameDisplay` (the same key as `DEVPKEY_NAME`), which is the
  name Settings shows, including the user's rename. The fallback is the shortest node name
  ("WH-1000XM4", not "WH-1000XM4 Hands-Free AG"), then the MAC.
- **MAC from instance IDs:** the last 12-hex-digit token outside `{GUID}`s. Service GUIDs contain
  the Bluetooth base UUID, whose last group `00805F9B34FB` is also 12 hex digits. The all-zero
  address of the PC's own adapter services is ignored. Covered by tests for the classic profile,
  classic device, LE device and LE GATT-service ID formats.
- **No change events:** the plan marks them optional. A read is two in-process calls, and the
  interval poll plus *Refresh now* is enough. A `DevCreateObjectQuery` watcher can be added later
  if needed.
- **No console window:** the backend starts no processes. The release build already uses
  `windows_subsystem = "windows"`.
- **How the Windows build was checked on macOS:** `cargo check` and `cargo clippy -- -D warnings`
  for `x86_64-pc-windows-msvc` (`scripts/check-windows.sh`). Tauri's build script embeds the icon
  and manifest with a resource compiler; `RC` points it at a stub that claims to be windres and
  writes an empty file. This type-checks the FFI but links and runs nothing. I confirmed the script
  fails (exit 101) on an error planted in the Windows-only code, which the macOS build doesn't
  compile.

## Phase 8: macOS backend

- **IOKit matches on the property, not a class.** The plan suggested matching
  `AppleDeviceManagementHIDEventService` and flagged the class list for checking. Scripts and forums
  show the class name changing between macOS versions (`AppleDeviceManagementHIDEventService`,
  `AppleHSBluetoothDevice`, older `AppleBluetoothHIDKeyboard`/`BNBMouseDevice`). So the matching
  dictionary is `{ IOPropertyExistsMatch: "BatteryPercent" }`, a documented key in `IOKitKeys.h`:
  every service that has the property, whatever its class.
  - Checked on this Mac: matching on `Product` returned the same 170 services as
    `ioreg -r -k Product`.
  - `Product` and `DeviceAddress` are read with `IORegistryEntrySearchCFProperty`, from the service
    or else its parents. `BatteryPercent` is read from the service itself.
- **No leaks:** registry entries and iterators are released through a small RAII wrapper. CF values
  are wrapped under the Create rule, and the matching dictionary is handed to
  `IOServiceGetMatchingServices`, which consumes it.
  - `leaks --atExit` over the IOKit test found 0 leaks.
  - 1000 IOKit queries left the process's Mach port count unchanged (14 → 14). A leaked iterator
    would add a port per query.
- **Crates:** `io-kit-sys` 0.5 (new, with its dependency `mach2`; both are thin declaration crates)
  and `core-foundation` 0.10 (already in the tree via tao), as the plan suggested.
- **`system_profiler` runs inside the read, not on a background thread.** It took 0.06–0.16 s here.
  The read already runs on a blocking thread, so this never blocks the UI. That is simpler than a
  separate thread plus a change channel. A 20 s timeout kills it if it hangs. Its output is drained
  on its own thread so a large result can't stall it. It's called by absolute path
  (`/usr/sbin/system_profiler`), so a minimal `PATH` in a bundled app doesn't matter.
- **`ReadRequest` added to `Backend::read`** (an extension of the plan's trait). The plan needs
  `system_profiler` to run on *Refresh now* and to follow a Settings toggle, so a read now carries
  `{ user, system_profiler }`.
  - *Refresh now* (tray and window) sets a flag that the next read takes.
  - A settings save still triggers a plain re-read, so changing a threshold doesn't run
    `system_profiler`.
  - The other backends ignore the request.
  - The schedule rule `profiler_due` is pure and tested: first read, every 10 min, on *Refresh
    now*, never while turned off.
- **Turning the setting off clears the cache**, so AirPods vanish at once, and turning it back on
  runs `system_profiler` at the next read. If it fails, its devices are dropped until the next run,
  and the error is logged.
- **Merging:** by normalized address (IOKit's `aa-bb-…` and the profiler's `AA:BB:…` both become
  `AA:BB:…`). IOKit's main level wins, and the profiler's components are added. A device without an
  address gets the id `iokit:<product>` or `system_profiler:<name>`. `normalize_mac` moved to
  `backends/mod.rs`, shared by Windows and macOS.
- **Level keys:** any `device_batteryLevel<Suffix>` key. `Main` or no suffix is the device's own
  level; any other suffix becomes a component of that name (`Left`, `Right`, `Case`). Values are
  parsed leniently ("85%", "85 %", 85).
- **VERIFY, partly open:** the key names `device_batteryLevelMain/Left/Right/Case` match the plan
  and community scripts. On this Mac (macOS 26), the output has the expected
  `SPBluetoothDataType[].device_connected` / `device_not_connected` structure, but no device with a
  battery was connected, so the key names themselves still need a check with real AirPods or a Magic
  device (docs/TESTING.md).
- **Known limitation:** a `system_profiler` device can stay listed for up to 10 minutes after it
  disconnects (until the next run or *Refresh now*). Checking that cheaply would need IOBluetooth,
  which can trigger the Bluetooth permission prompt. The README says so.
- **Cost:** a read without `system_profiler` took 7–9 ms in a debug build during startup. Most of
  that is the kernel walking the registry for the match, every poll interval (120 s by default).
  Release-build measurements come in phase 10 (PERFORMANCE.md).
- **Setting label:** renamed from "Read AirPods and Beats levels" to "Read headphone and AirPods
  levels" (at the user's request), since `system_profiler` reports other devices' levels too. The
  README now says that a device without a % in the macOS Bluetooth menu can't be shown. A
  Bluetooth keyboard connected here reported no level in either source.

## Phase 9: polish

- **Start at login: `tauri-plugin-autostart` 2.7**, a tray checkbox ("Start at login"), off by
  default.
  - macOS uses the plugin's default, a Launch Agent. Checking it is a file-exists check, cheap
    enough to re-read on every tray update. The AppleScript mode would run `osascript` on every
    check and ask for Automation permission.
  - The entry is named "Plug Me Maybe" on every OS.
  - On Windows, `auto-launch` defaults to `Dynamic`: it tries the machine-wide `Run` key first,
    which only succeeds when the app runs as administrator, then falls back to the current user's.
    The Tauri plugin doesn't expose the mode. A tray app normally runs unelevated, so in practice
    it's per user. The README says so.
  - The checkbox is re-synced from `is_enabled()` on every tray update and right after a toggle,
    so it follows changes made in the OS settings, and a failed toggle shows as the box flipping
    back. Failures are logged.
  - The plugin's own frontend commands (`enable`, `disable`, `is_enabled`) are **not** granted to
    any window; only the tray toggles it.
  - Not exercised here: enabling would add a real login item to this Mac and trigger macOS's
    "Background Items Added" notice. Only the read path ran (no errors, box unticked). The toggle is
    in docs/TESTING.md.
- **Single instance: `tauri-plugin-single-instance` 2.5**, registered first. A second launch passes
  control to the first copy, which opens its main window (on the main thread), then exits.
  - The lock is named after the app identifier, so debug, release and bundled builds count as one
    app, and so does `--demo`.
  - Checked here: the second launch exited with 0 in 0.07 s while the first logged the handover. A
    lock socket left behind by a force-killed copy didn't block the next start.
- **New crates:** the two plugins plus `auto-launch`, `smappservice-rs`,
  `objc2-service-management`, `objc2-security`, `windows-registry`, `dirs`, `nix`, `os_info`,
  `cfg_aliases` and `android_system_properties` (most are only compiled on one OS).
- **Pause alerts** already existed (tray checkbox, phase 3/4). Nothing to add.
- **No tray, no crash:** if the tray icon can't be created (on Linux without an AppIndicator
  library, for example), startup used to fail with an unhelpful panic. Now the app logs why, opens
  the main window instead and quits when it closes, so it never runs invisibly. Checked with an
  injected failure: no crash, the window fallback appeared.
- **Accessibility:**
  - **The level isn't shown by color alone:** low and critical rows show a "Low" / "Critical" tag
    next to the %. The progress bar's `aria-valuetext` says "18 %, low".
  - **Contrast, computed with the WCAG formula:**
    - Every existing text/background pair passes AA; the lowest is 5.14:1.
    - The bar colors fail as text (amber 2.27:1, red 4.39:1 on white), so the tags use darker
      variants: light `#8a5a00` 5.93:1 and `#b3261e` 6.54:1; dark `#f0c050` 9.37:1 and `#ff8a80`
      6.97:1.
    - Number input borders were 1.35:1. They now use `--input-border`, at least 3:1 (WCAG 1.4.11)
      in both themes.
  - **Keyboard:** native controls with labels, a visible `:focus-visible` ring. Esc and ⌘W /
    Ctrl+W close the main window, since a tray-only macOS app has no menu bar providing ⌘W. That
    needs `core:window:allow-close`, granted to the main window only.
  - **Screen readers:** the status live region is only written when its text changes, so it isn't
    re-announced on every update. Truncated device names have the full name as a tooltip.
  - **The alert card stays out of reach by design.** The plan requires it never to take focus,
    so keyboard and screen-reader users can't reach its buttons. The same alert always arrives as a
    system notification (when enabled). The tray's *Pause alerts for 1 h* silences everything, and
    the card closes itself once the device charges.

## Release builds

- **Why:** people who aren't developers should get the app without installing Rust and build tools.
  The goal is "clone → start" (option A). This first step makes ready-made installers on GitHub.
  The start scripts that download them come after the installers are confirmed to run.
- **A workflow that runs only on request, not CI:** `.github/workflows/release.yml` runs in two
  cases:
  - "Run workflow" on the Actions tab: a trial build. The installers are kept as run artifacts for
    14 days, and nothing is published.
  - Pushing a `v*` tag: the same build, then a **draft** GitHub Release. A person presses Publish.
  - Nothing runs on ordinary pushes or pull requests.
  - A first job checks that `tauri.conf.json` and `Cargo.toml` agree on the version, and that the
    tag matches it, before spending ~20 minutes on builds.
  - A release is only drafted if all three systems built. A trial run keeps whatever did build
    (`fail-fast: false`).
- **What gets built:**
  - **macOS:** one universal `.dmg` for Apple Silicon and Intel.
  - **Windows x64:** the NSIS `setup.exe`. Tauri's default installs it for the current user, with
    no administrator rights, and fetches WebView2 if it's missing.
  - **Linux x64:** an AppImage plus a `.deb`. They're built on `ubuntu-24.04`, so they need glibc
    2.39: Ubuntu 24.04, Debian 13, Fedora 40 or newer. The `ubuntu-22.04` runners would have
    covered older systems, but GitHub retires them in April 2027.
  - ARM Windows and Linux can be added later; GitHub has free ARM runners for public repos.
- **File names are fixed** (`plug-me-maybe-macos-universal.dmg` and so on), so
  `releases/latest/download/<name>` always points at the newest version. The start scripts will
  rely on that.
- **The Tauri CLI comes through `npx`, pinned to the `tauri` crate's version (2.13.1).** GitHub's
  runners all have Node, and it fetches a prebuilt CLI in seconds, where `cargo install tauri-cli`
  would compile for minutes on every machine. Developers still need neither Node nor the CLI to
  run the app.
- **No paid signing:**
  - **macOS:** `bundle.macOS.signingIdentity` is `"-"`, an ad-hoc signature. Apple Silicon refuses
    to run downloaded code with no signature at all; with an ad-hoc one, Privacy & Security offers
    "Open Anyway".
  - **Windows:** SmartScreen warns once ("More info → Run anyway").
  - **Linux:** nothing to sign.
  - The release notes (`.github/release-notes.md`) walk people through all three.
  - Removing the warnings would take Apple's Developer Program ($99 a year) for notarization, and
    a Windows code-signing certificate.
- **Not verified yet:** the workflow hasn't run. Its first run will be the first time the Windows
  and Linux versions are linked and bundled, and the first bundling on any system: the Tauri CLI
  isn't installed on the development Mac, so nothing has been bundled locally. Expect a round of
  fixes.

## The hedgehog-case flow: HyperX dongle on Windows

- **Name:** the flow is called hedgehog-case in the code (`backends/hedgehog_case.rs`, source
  `hedgehog-case`), as the user asked.
- **Why:** the HyperX Pulsefire Haste 2 Core Wireless will be used on Windows with its 2.4 GHz
  dongle. Over the dongle, Windows never learns the mouse's level, so the Bluetooth read can't see
  it. Only HyperX NGENUITY (Legacy) shows it, and HyperX has no app for macOS.
- **A deliberate exception to "only read what the OS knows":** the Windows backend writes two
  queries to the dongle. They are read-only (link state, battery) and change no setting. The plan
  lists talking to devices as a non-goal; the user asked for this one.
- **The protocol is reverse-engineered, not documented:** it comes from
  `krisgfx9/Wireless-Device-Battery-Monitor` (`src/drivers/hyperx.cpp`; its author tested the
  Core on Windows 11 and saw the same level as NGENUITY) and `PMarinov1994/ngenuity-linux-cli`
  (`docs/protocol`). Both are GPL-3.0, so only the facts were used and the code is new. In short:
  - USB `03F0:0AB5`, the vendor-defined collection (usage page `FF00`, interface 2).
  - Numbered reports, where the report ID is the command byte. A request is the two bytes
    zero-padded to `OutputReportByteLength`.
  - `52 01` → `53 01 xx`: the mouse is linked when `xx != 0`. `50 02` → `51 02 <level>`.
  - The level is trusted only 6 s after the link was first seen: for 2–5 s after power-on the
    mouse reports 40 %.
  - A firmware update could change any of this.
- **Additive, so nothing changes without the dongle:** every Windows read first does the
  Bluetooth read as before. Then one more `DevGetObjects` call looks for the dongle's HID
  interfaces by USB ID (plus `GUID_DEVINTERFACE_HID`, enabled). The filter uses the same
  properties as WinRT's `HidDevice.GetDeviceSelector`. With no dongle, that call finds nothing and
  the read is exactly the old one. With it, the mouse is added to the list:
  - **id** `hedgehog-case:03F0:0AB5`, **name** `ej-tvoiu-mati` (the user chose it), **source**
    `hedgehog-case`.
  - **The dongle says the mouse isn't linked** (off, or switched to Bluetooth): the mouse is hidden.
    This matches how Bluetooth devices that aren't connected are hidden. In Bluetooth mode the
    Bluetooth read shows it if Windows has its level, so it never appears twice.
  - **While the level settles,** after the mouse comes on, the dongle is plugged in, or the app
    starts, the mouse shows with no level. A one-shot timer thread asks the service for a re-read
    through `Backend::subscribe` once the level is trusted, so it shows up about 6 s later instead
    of at the next interval.
  - **Dongle found but can't be opened, or no reply:** the mouse shows with no level and the
    problem is logged. A dongle problem never fails the read, so the Bluetooth devices always show.
- **A first read waits too.** The reference driver trusts the first reading after the app starts.
  This app is likely to start at login, just when the dongle and mouse are reconnecting, so a
  first reading could be the bogus 40 %. The cost is about 6 s without a level after each start.
- **Known gap:** if the mouse is switched off and on between two reads, the app never sees the
  link drop. A read in the next 2–5 s can then still get 40 %, which the following read corrects.
  With the default thresholds (20 % and 10 %), 40 % raises no alert. With a low threshold of
  40 % or more, it could raise a false one.
- **I/O:** the dongle is opened for each read and closed after it, which also handles unplugging.
  It's opened shared for reading and writing with overlapped I/O, so it coexists with NGENUITY. A
  vendor collection needs no administrator rights. A query writes, then reads input reports until
  its reply arrives (others are skipped) or 400 ms pass. The battery query gets 3 tries, since a
  waking mouse may miss the first. The worst case, with a dongle that never answers, is about
  1.6 s per read. A timed-out read is cancelled and waited for before its buffer is freed.
- **Diagnostics in a file, because release builds have no console:** the app logs to
  `%TEMP%\plug-me-maybe-hedgehog-case.log` and to stderr (`cargo run`). It logs "dongle found"
  (with its interfaces and report lengths) and "no dongle", each once per change, every problem
  once until it changes, and every report sent and received with a one-line result per read.
  - The trace is how the protocol gets checked against the real mouse from a build made by GitHub
    Actions.
  - Each app start begins the file afresh, and it stops growing at 1 MiB. That's a few days at
    the default interval.
  - It holds only device paths and report bytes.
  - It goes in `%TEMP%` because the backend has no Tauri handle for the app's own folders.
  - It can be dropped once the protocol is confirmed.
- **Not verified:** none of this has run on Windows or against the mouse. `scripts/check-windows.sh`
  type-checks and lints the FFI, and the protocol logic is unit-tested with a scripted transport
  on every OS.

## Fix: the Windows Bluetooth read failed

- **What happened:** on the first real Windows machine, every read failed with "Couldn't read
  Bluetooth devices from Windows (DevGetObjects failed: 0x80070057)". 0x80070057 is
  `E_INVALIDARG`: Windows rejected an argument of the device-node query. That query filtered on
  `IsPresent`, plus an OR group of three ignore-case comparisons on the enumerator name, and asked
  for the name and the Bluetooth battery property.
- **Cause not pinned down:** every piece of that query matches a pattern known to work on real
  Windows:
  - Wine's `DevGetObjects` tests, which run against real Windows, accept boolean comparisons, OR
    groups next to other clauses, and ignore-case string comparisons.
  - System Informer runs an ignore-case string filter on device nodes.
  - The sizes and constants match the Windows headers.
  - One thing the tests do show: Windows 11 checks that a value's size matches its type exactly,
    which Windows 10 didn't. Ours do match.
- **The fix doesn't depend on finding the cause:**
  - **Levels and names come from the Configuration Manager (CfgMgr32).** It lists the device IDs
    per enumerator (`CM_Get_Device_ID_List`), locates each one, which skips devices that aren't
    present, and reads `DEVPKEY_NAME` (falling back to the friendly name) and the battery property
    (`CM_Get_DevNode_Property`). It's the long-standing API Device Manager-style tools use, with no
    filter expressions to get wrong.
    - An enumerator that can't be listed is skipped; one that never had a device may not exist.
      Only all three failing is an error.
  - **The connection-state query makes one call per protocol** (classic, LE) instead of using an OR
    group. That leaves only plain ANDed comparisons, the shape Wine's tests show Windows accepts.
    It still fails open: if it fails, every device with a level is shown.
  - **The dongle is read even when the Bluetooth part fails.** Before, the failure ended the read
    before the dongle check, so the mouse couldn't show either. If Bluetooth fails and the mouse is
    there, the mouse is shown and the error is only logged; with no mouse, the error is shown as
    before.
  - **Bluetooth problems are logged too**, each one once, in the same file as the dongle's trace:
    `%TEMP%\plug-me-maybe-hedgehog-case.log`, lines starting with `bluetooth:`.
- **Still unverified:** like the first version, this is type-checked and linted for Windows but
  hasn't run there yet.

## The dongle log: the voltage, and one line per read
- **Why:** the first hardware log had the level at 100 % for all 93 reads (3.5 h, a freshly
  charged NiMH cell). That fits the rated life (up to 100 h at 2.4 GHz on alkaline), but the
  percent alone can't show the cell draining.
- **The voltage is logged:** the protocol notes (ngenuity-linux-cli, written for the Haste 2
  Wireless) give the battery reply's bytes 6–7 as the cell voltage in mV, low byte first. The
  summary line now reads `level 100 %, 1308 mV`, or `no voltage in the reply` when those bytes are
  0 or missing, since the Core may not fill them. The app still shows only the percent.
- **The file gets one line per read:** the dongle sends many unrelated reports around each answer,
  so logging each one took about 1.3 KB a read and filled the 1 MiB cap in about 27 h. The reports
  now go to stderr only (`cargo run`); the file keeps the summary line, problems and plug/unplug
  events. At about 50 bytes a read and the default 2 min interval, that's about four weeks.
  - Each app start still begins the file afresh, so it only covers the time since the last start.
  - **A read with a new problem writes its reports to the file too**, just before the problem
    line, so a release build's log shows what led to it (e.g. the `FF 01`/`45 02` flood that
    crowded out a battery reply). It's tied to the problem line's own rule: once per problem,
    until it changes or clears, so a problem that lasts is written once, not every read.
  - It costs room: a failing read writes up to about 130 report lines (about 9 KB). In the first
    log 2 reads of 93 failed, which would be about 15 a day. At that rate the file lasts about one
    to two weeks instead of four.

## Device list, phase 1: model and sources
- **The v1 baseline was measured first**, on the development Mac (`docs/PERFORMANCE.md`): a 14.2 MB
  physical footprint at idle, 0.02 s of CPU in 5 minutes, no child processes, 15 threads. Windows
  and Linux are for the user to measure.
- **Kinds serialize in camelCase** (`penTablet`, `networkAdapter`), not all lowercase as §3.1
  says, so the names of several words stay readable. `ui/shared.js` has `KIND_LABELS` keyed by
  these names, and a test pins them.
- **Levels reported only as a word (`Coarse`):**
  - `State::apply` turns the word into a % with the user's thresholds
    (`Device::resolve_coarse`). A device that reports both keeps the % and drops the word.
  - The monitor keeps no history for them, so they never get a time-left estimate.
  - Their alerts leave the number out, since it would only be the threshold: "MX Keys: the
    battery is getting low." and "MX Keys: the battery is almost empty — plug it in now." The
    card says "The battery is almost empty. It will switch off soon. Plug it in now." `Alert`
    gained a `coarse` field for this; the plan didn't give the wording.
- **Order:** `sort_for_display`, as in §3.1 (the user chose the lowest battery first, inside the
  USB and Bluetooth sections). Only one level of nesting: a device behind a device that is itself
  behind a receiver is listed on its own.
- **Sources:**
  - Each source runs on its own named thread (`read-usb`, `read-bluetooth`, `read-demo`), even
    when it's the only one. A panic (debug builds) becomes that source's problem, "The device
    reader stopped unexpectedly." If no thread can be started, the source is read on the calling
    thread.
  - If the blocking task itself fails, every source gets the same problem (`Reading::failed`).
  - `Sources::subscribe` passes a single source's channel through as is. With several, small
    tasks on the async runtime forward into one channel of capacity 1, and stop once the service
    has gone.
  - The backends were converted mechanically: an error is one problem with no devices. On
    Windows, a failed Bluetooth read now shows the problem *and* keeps the HyperX mouse; v1 showed
    the mouse and only logged the error. A failed macOS `system_profiler` run is still only
    printed; phase 8 makes it a problem.
- **Tray, until phase 4:** problem lines follow the device lines. A device without a level is
  just its name (v1's "— no battery level" would now be on most lines), and a level reported as a
  word shows the word. With no devices and no problems the menu says "No devices found". The icon
  follows the lowest level whatever the problems, so it's grey only when no device has a level.
- **The old window, until phase 2:**
  - problems are listed in the banner, one per line;
  - the list is labelled "Devices", and the empty text is "No devices found.";
  - names carry their kinds, e.g. "HD Webcam (webcam, microphone)" and "USB Receiver (mouse or
    keyboard)", and receivers say "Wireless receiver" in the detail line;
  - devices behind a receiver are indented under it;
  - a level reported as a word shows as the tag, with no % or bar, and a device without a level
    has no bar.
- **Demo ids:** the USB devices use the plan's USB form with a made-up vendor DE00
  (`usb:DE00:0002@1-2`), and the devices behind the receiver use the Linux form
  (`usb:DE00:0003@1-3/1:4082`). The webcam has a microphone too, to show a device with two kinds.
- `monitor.rs` now cites `docs/PLAN-v1.md` §1 for the alert rules.

## Device list, phase 2: the island window
- **One state machine.** The island keeps the label `main`. The menu's *Open*, the
  single-instance handover and the no-tray fallback call `open_main`, and a tray left-click
  calls the new `toggle_island`. Both go through `island::Island`, a pure state machine
  (Closed, Opening, Open, Closing) tested on every OS. Each open gets a number (its epoch),
  so a late fallback timer or page load from an earlier island is ignored. The window glue
  is in `windows_ui.rs`, the macOS calls in the new `island_macos.rs`.
- **Double-clicks, a deviation.** A focus loss within 500 ms of an open is ignored, like a
  second tray click within that time. A second click on an island that is already shown
  gives it the focus back. On Windows, the second click of a double-click lands on the
  taskbar and takes the focus from an island that opened quickly; without this rule, a
  double-click would open the island and close it again.
- **Sizes:**
  - The panel is 420 px wide, with 24 px of transparent padding on its left, right and
    bottom (none on top, which is flush with the screen). The plan's "~24 px of shadow
    padding" is read as per side, so the open window is 468 px wide. `island.css` repeats
    both values.
  - The page asks for its header plus its content plus the bottom padding. Rust clamps
    that between the collapsed window's height and `max_h`.
  - `max_h`: on macOS, from the top of the screen down to the Dock, less 40 px, because
    the island covers the menu bar; on Windows and X11, the work area's height less 40 px.
- **`IslandInfo.notch_w` and `notch_h`** hold the shape the island grows out of: the
  notch, or the pill when there is none. The pill is 200 px × the menu bar's height on a
  Mac, and 200 × 32 px elsewhere. That gives the page one size to start from; `has_notch`
  tells the two apart.
- **Opening** first requests a user refresh (§2, rule 8), so on macOS each open may run
  `system_profiler`, as §2's rule 2 allows.
- **Reopening** after a close (an *Open* that arrived while the island was closing)
  happens in a fresh main-thread task after `Destroyed`. Tauri calls window listeners
  before it has finished with the window.
- **If the window disappears without a `Destroyed` event,** the 800 ms fallback resets the
  state machine, so the island can't get stuck in Closing.
- **Pulled forward from phase 3:**
  - The page saves a valid pending settings edit on `island-close`. Closing on focus loss
    would otherwise lose a number typed without leaving its field.
  - A plain *Close* button in the header. It is one of §5.1's dismissal triggers, and on
    X11 a window manager may refuse the island the focus, which would leave Esc and focus
    loss with nothing to act on.
- **The plain page:**
  - It is always black, with the dark tokens in both system themes.
  - The summary line names the lowest low or critical device, e.g. "6 devices · Mouse is
    critical".
  - The USB and Bluetooth sections each appear only when they have devices or a problem.
    Until phase 6 there is no USB source on a real OS, so "No USB devices connected" would
    mislead. Phase 3 designs the empty states.
  - A device behind a receiver stays in its receiver's section, whatever its own transport.
    A problem from the demo source shows above the sections.
  - `island.css` holds the island's rules. `styles.css` keeps the shared base and the alert
    card, whose look is unchanged.
- **macOS:**
  - Transparency needs no Cargo feature or config in Tauri 2.13.1. wry 0.58.2 clears the
    webview's background (`drawsBackground`) for any transparent webview, and
    tauri-runtime's `macos-private-api` feature is empty. v1's phase 5 note that
    transparency needs the private API is outdated.
  - The window level is 27 (`NSMainMenuWindowLevel + 3`), set natively along with the
    Spaces behaviour; tao's always-on-top isn't used.
  - Clicks on the transparent padding go through to the app behind, because the window
    isn't opaque. The global mouse-down monitor catches them and closes the island. On
    Windows and X11 the padding catches the click, and the page closes the island itself.
  - The development Mac has one 1920 × 1200 display with no notch and a 30 pt menu bar,
    so here the island grows out of a 200 × 30 pill. The notch path is untested.
- **Cargo:** `objc2`, `block2`, `objc2-foundation` and `objc2-app-kit` with only the
  features used; `Cargo.lock` gains no crate. `objc2-foundation` also needs its
  `objc2-core-foundation` feature, which defines `NSRect` and `NSEdgeInsets`; the plan's
  list lacked it, and tao already enables it.
- **Measured (§2).** On the development Mac (`docs/PERFORMANCE.md`):
  - Idle, with the island never opened, the release build matches v1: a 14.4 MB physical
    footprint (v1: 14.2 MB), 0.02 s of CPU in 5 minutes, no child processes.
  - With the island open, the app's footprint is 22.5–23 MB. WebKit adds its GPU, Networking
    and WebContent helper processes (about 33, 15 and 38 MB RSS).
  - **Over budget:** 60 s after a close, the app is still 7.6 MB above idle, more than §2's
    ~5 MB. It doesn't grow with more opens: it's what WebKit keeps in the app once it has been
    loaded (about 2.2 MB of live allocations, 3.8 MB of freed memory in partly used pages that
    the allocators keep, 0.9 MB of framework data). `malloc_zone_pressure_relief` returned
    nothing, so that experiment was dropped. Getting under 5 MB would mean hosting the webview
    in a separate process. The user accepted the 7.6 MB instead (2026-12-25).
  - **A non-persistent data store.** With WebKit's shared default data store, the Networking
    helper (~15 MB) kept running until the app quit. The island now gets its own
    non-persistent store (`incognito(true)`, macOS only so far), and all of WebKit's helpers
    exit within about a minute of a close. The page keeps nothing in the webview; settings go
    through Rust. Windows and Linux should be measured with and without it.
  - Opening, release build: the first open showed the island 152–162 ms after it was asked
    for, and its content was sized at 205–215 ms. Later opens took 75–87 ms (sized at
    97–139 ms). That answers §10's open question 4 for macOS: cold opens are fast, so no
    keep-alive is needed.
- **Open timings, macOS:** a debug build in demo mode showed the island 283 ms after it
  was asked for: 122 ms to build the window, 152 ms to load the page, 8 ms to show it. Its
  content was sized at 355 ms. The next open, with WebKit's helper processes still running,
  took 67 ms (sized at 78 ms). The release build's numbers are in `docs/PERFORMANCE.md`.
- **Still to VERIFY:** the Wayland detection; the menu bar height when it auto-hides (0,
  then 24 pt); no taskbar button or Alt+Tab entry on Windows; the focus going back to the
  previous app after a close on macOS; the island over full-screen apps and on other
  Spaces; X11 without a compositor (the padding shows black); a Mac with a notch.

## Device list, phase 3: the island's design
- **The shape.** One black element hangs from the top centre of the window.
  - Collapsed, it is the notch, with 9 px corners, or a pill with round ends (its radius is
    half its height).
  - Open, it is the 420 px panel with 26 px bottom corners. Two pseudo-elements draw the
    concave "ears" (14 px) that join its sides to the top edge of the screen; they grow with
    it.
  - The content is clipped to the shape and laid out at the open size all along, so nothing
    reflows while it animates.
  - The radii, the ears, the durations and the curves are variables at the top of
    `island.css`, for the user to tune by eye.
- **The morph** animates the shape's width and height (the plan's second option). A
  `clip-path` would also have clipped the ears.
  - Opening takes 400 ms on a spring: a `linear()` curve, a damped oscillator with ζ 0.8 that
    overshoots by 1.5 %, which stays inside the window's padding. Engines without `linear()`
    (`@supports`) get a cubic-bezier with no overshoot. The content fades in from 150 ms.
  - Closing takes 300 ms with an ease; the content fades out in 100 ms.
  - With reduced motion there is no morph, only a 150 ms fade at the open size.
- **Resizing.** The page grows the window before the shape grows, and shrinks it once the
  shape has shrunk (on `transitionend`), one change at a time. The window never changes size
  during an animation, and the shape never reaches past its edge.
- **A deviation: the window is built at the open width** (468 px) and the collapsed height,
  not at the collapsed width (`IslandInfo::window_width`, with a test). Resizing then only
  moves its bottom edge, so a frame drawn before the webview catches up can't shift the
  shape sideways. On Windows and X11 the transparent sides catch clicks for the ~50 ms
  before the shape opens and during the 300 ms close.
- **On a notch Mac** the content starts below the notch (`--top-inset`, the notch's height),
  because the notch has no pixels.
- **The shape stays hidden until the page knows the real notch or pill size,** so a notch
  Mac never sees the default 200 px pill around its notch.
- **Rows:**
  - A kind icon in a tile, amber or red when the battery is low or critical; the name in
    bold, the kinds in grey; the tag and %, a 4 px bar, the detail line.
  - Each section's rows sit in one rounded group, with separators that start at the text.
  - Devices behind a receiver are indented, with a line from the receiver's icon to theirs,
    drawn with pseudo-elements. The page marks rows `parent`, `child` and `more`.
- **Icons** are SVG `<symbol>`s at the top of `index.html`, used through `<use>` by the row
  template and the buttons. That is one copy of each, where the plan said "inline SVG in the
  HTML templates".
  - 12 row icons, one per kind group: mouse (mouse, touchpad, pen tablet), keyboard
    (keyboard, keypad), game controller (gamepad, joystick), headphones (headset,
    headphones, earbuds), speaker (speaker, audio), microphone, camera (webcam, camera),
    storage (storage, card reader), phone (phone, watch), computer (computer, display),
    printer (printer, scanner), and a receiver for every receiver, whatever it carries.
  - The plug for the rest: remote, network adapter, security key, serial device, and
    devices with no kind.
  - A row takes its first kind's icon, so a webcam that is also a microphone shows the
    camera.
  - Drawn by hand on a 24 px grid; the gear (8 teeth) is generated. The user judges them by
    eye.
- **Empty states need to know what is read.** A section says "No USB devices connected" or
  "No Bluetooth devices connected" only when a source reads it.
  - The snapshot now carries `sources`, the kinds of the registered sources: `["bluetooth"]`
    on a real OS until phase 6, `["demo"]` in demo mode, which reads both sections.
  - A section that no source reads and that has no devices or problems is hidden. On a real
    OS the USB section stays hidden until phase 6, as in phase 2.
  - Before the first read the empty line says "Checking…". A failed read shows its problem
    instead of the empty line.
- **Settings** are a view behind the gear button (`aria-pressed`), like a tab; the gear again,
  or Back, returns to the devices, and Back moves the focus to the gear. Each open starts on
  the device list, because each open is a new page.
  - The toggles are switches: checkboxes with `role="switch"`, drawn with CSS.
  - The macOS-only profiler toggle stays until phase 8. *Show built-in devices* comes with
    phase 6.
- **Header:** Refresh, Settings and Close are round icon buttons, each with a label for
  screen readers and a tooltip.
  - Refresh spins once (800 ms; not with reduced motion). While it waits it is
    `aria-disabled`, not `disabled`, so a keyboard user keeps the focus on it.
  - The summary line shows its full text as a tooltip when it is cut off.
- **Keyboard and focus:**
  - The island (`role="dialog"`, named "Plug Me Maybe") takes the focus when it opens.
  - Tab goes through the header, then the rows (each can take the focus) or Settings.
  - Esc and ⌘W / Ctrl+W close the island, from Settings too.
  - When the list is redrawn, the focus stays on the same device's row. The page maps rows
    to device ids itself, so the ids stay out of the DOM.
  - The problem banners, like the status line, are only rewritten when their text changes.
- **Contrast on black** (§6), computed with the WCAG formula. Backgrounds: black `#000`, the
  row surface `#1c1c1e`, controls `#2c2c2e`, the problem banner `#3a1f1d`.
  - Every text pair passes AA. The lowest is the grey `#98989f` on a control, 4.86:1 (7.33
    on black, 5.94 on the surface).
  - The level text: amber `#f0c050` 12.36:1 on black and 10.01:1 on the surface; red
    `#ff8a80` 9.20:1 and 7.45:1. v1's 9.37:1 and 6.97:1 were on its dark grey backgrounds.
  - The bars on their `#2c2c2e` track: green 4.09:1, amber above 5:1, red 3.18:1, so all
    meet WCAG 1.4.11's 3:1.
  - The number inputs' border `#8e8e93` is 5.22:1 on the surface. The focus ring `#7aa7ff`
    is 8.80:1 on black.
  - A switch that is on (`#30d158`) is 8.42:1 on the surface. When off, its track
    (`#636366`) is 2.84:1, but its white knob is 5.99:1 on the track.
- **Checked without looking at it.** A harness (outside the repo) loads the page in an
  offscreen WKWebView with a fake backend and the app's CSP, and reads back only the DOM
  and the calls the page made, never pixels.
  - Runs: island mode with a pill, with a notch, window mode, and reduced motion (emulated
    in a scratch copy of the stylesheet).
  - It confirmed:
    - the order of window resizes and shape changes;
    - the height stopping at the screen's limit;
    - the empty states, the focus, and the Settings view;
    - the close: Esc → `island-close` → the typed threshold saved → the shape shrinks → the
      window closes 313 ms later (170 ms with reduced motion), well within the 800 ms
      fallback.
  - No script errors and no CSP violations. A planted inline style showed that the harness
    catches them.
  - The real app in demo mode then opened and closed the island twice, without the
    fallback. Debug build: shown 207 ms after it was asked for the first time, 77 ms the
    second.
- **Still to VERIFY:** how it looks and moves (the shape, the ears, the curves, the icons,
  the rows); the fallback curve on WebKitGTK before 2.44; the ears and shadow on Windows and
  on X11; a Mac with a notch.

## Device list, phase 4: the tray
- **The glyph** is a plug on a 16-unit grid (`tray_icon_render.rs`): two prongs, the body, a
  neck and a short cable, each a rounded rectangle drawn from signed distances.
  - It is symmetric about x = 7.5, which leaves the lower-right corner to the badge.
  - Its edges sit on whole units, so they are sharp at 16 px (1 px per unit) and on the macOS
    canvas (2 px). At 20, 24 or 28 px each edge is rounded to a whole pixel.
- **macOS** gets a template image, set with `icon_templated` and `set_icon_templated`.
  - The canvas is 32 × 44 px (16 × 22 pt). The glyph is 30 px (15 pt) tall, and the canvas
    ends at the badge's right edge.
  - Low: a 4 pt dot beside the body's lower-right corner, with a 1 pt gap cut out of the plug
    around it.
  - Critical: a 6 pt badge at the same centre with an "!" knocked out of it. Its gap bites
    into the body and the neck, but not the cable.
  - Problem: the glyph at half alpha.
- **Windows and Linux** keep v1's colours: a white body with a `#1F2430` outline, 1 px for
  every 16 px of icon.
  - Each narrower part's white core runs into the wider part's, so the cores make one shape
    and the outline traces only the outside. Every part keeps a white core down to 16 px
    (tested from 16 to 48 px).
  - Low and critical add an amber (`#E0A100`) or red (`#D64541`) dot with a dark ring in the
    lower-right corner. A problem greys the body (`#8A8F98`).
  - Windows: `round(16 × scale)` of the primary monitor, read on every refresh. The refresh
    runs on the main thread, where tauri-runtime-wry answers the query inline. The size is
    kept between 16 and 256; a scale that can't be read gives 16.
  - Linux: 32 px.
- **The state** comes from the rows' `level`: critical, then low, else the plain plug (also
  before the first read and with nothing connected).
  - Problem means every registered source reported a problem *and* no device was read. A
    source that fails on one device (the merge's "Couldn't read one device") still read the
    others, so the icon shows their levels.
- **The cache** keys on (state, size, mode) and keeps up to 8 icons. The icon is set only
  when the key changes, so Linux writes one PNG per change of state.
  - The icon and the tooltip are remembered only once they were set, so a failed update is
    retried on the next refresh. Before, it stayed wrong until the next change.
- **The menu:**
  - The summary counts each section as the island does: a device behind a receiver counts in
    its receiver's section. The noun goes with the last count ("2 USB · 1 Bluetooth device").
    Otherwise it says "Checking devices…", "No devices connected" or "Couldn’t read devices".
  - Device lines run across both sections: `model::groups_across_sections` orders the
    island's groups by their lowest level, then the ones without a level, ties by name, then
    id.
  - The cap: low and critical devices and their receivers are always listed; the other
    lines fill what is left of the 8, in order, then "…and N more". So only urgent devices
    can take the list past 8 lines.
  - The kinds use `Kind::label`, the same words as `KIND_LABELS`; a test reads `shared.js`
    to keep them equal.
  - *Open window* is now *Open Plug Me Maybe*.
- **Sanitizing** (PLAN §5.3), in order:
  - Control characters go, tabs included.
  - A deviation: the explicit bidi controls go too (U+061C, U+200E, U+200F, U+202A–U+202E,
    U+2066–U+2069). A USB device names itself, and an override could make its line read
    differently from what it is.
  - The text is trimmed, then cut at 40 characters (39 and "…").
  - Last, `&` becomes `&&`: muda reads a single `&` as a mnemonic on every OS, and macOS
    drops it.
  - Problem lines get the same, cut at 80 characters, because they can carry an OS error.
- **The tooltip** lists the app's name, the summary, the most urgent battery ("Mouse 8 % —
  critical", or "MX Keys — low" for a level reported as a word) and, as in v1, "Alerts
  paused".
  - The most urgent battery is the lowest low or critical device, the first one on a tie, as
    in the island's summary. With none, there is no battery line.
  - It is measured in UTF-16 units: tray-icon copies at most 128 of them into Windows'
    `szTip`, so a longer text would lose its closing NUL.
  - The device's name gets the room the other lines leave, so the level always shows. As a
    last resort whole lines are dropped, and a "…" line says so.
- **A fix to phase 3: the order of kinds.** `Kind` listed `Microphone` and `Audio` before
  `Webcam` and `Camera`, as PLAN §3.1 does.
  - So the demo's webcam read "microphone, webcam" and the island gave it the microphone
    icon. Phase 3's notes said it showed the camera; its check fed the page kinds that Rust
    had not sorted.
  - `Webcam` and `Camera` now come before the audio kinds, so rows read `HD Webcam (webcam,
    microphone)`, as in PLAN §3's example.
- **Checks:** fmt, clippy (`-D warnings`), 231 tests passed (1 ignored), and the Linux and
  Windows check scripts. The debug app ran in demo mode for 12 s with no tray errors in its
  log.
- **Still to VERIFY:**
  - The glyph and badges by eye: macOS in light and dark, on Retina and 1× screens; Windows
    at 100, 125, 150 and 200 %; Linux on a light and a dark panel.
  - A name with `&` in the Windows tooltip, which isn't escaped there.
  - Windows picking up a scale change at the next refresh.

## The island stays as a pill
Asked for on 2026-12-25, outside the plan's phases: once the island has been opened, it
stays on screen until it is closed completely, and a click on a device opens Settings.
- **The behaviour** (the user's choice of three offered):
  - A click elsewhere, Esc, a click on the transparent padding or a tray click shrinks the
    open island back into the pill (the notch on a notch Mac), and the pill stays.
  - A click on the pill, Enter or Space while it has the focus, a tray click or *Open Plug
    Me Maybe* opens it again. It opens on the screen under the mouse, as a first open does,
    so a screen that changed while it was a pill is picked up there.
  - Only the close button, ⌘W / Ctrl+W or the OS close it completely. The tray opens it again.
  - Window mode (no tray, or Linux under Wayland) has no pill and is unchanged: Esc closes.
- **The state machine** (`island.rs`) gains `Collapsed`, and the steps `Expand` and
  `Collapse(turn)`.
  - The double-click and close guards carry over. A tray click within 500 ms of an open or
    expand takes the focus back. Within 300 ms of a collapse it is ignored, because on
    Windows the click's focus loss already collapsed the island.
  - A tray click while the first open is still loading still closes it. The island was never
    shown, so there is no pill to leave.
  - A turn counter tells a late "shrunk" report, or a late fallback timer, from the current
    collapse.
- **One path for every trigger**, as for the close:
  - The page asks (`island_collapse`, `island_expand`).
  - Rust decides, then answers with `island-collapse` (with its turn) or `island-expand`
    (with the screen's `IslandInfo`).
  - The page shrinks, then reports `island_shrunk(turn)`. Rust then makes the window the
    pill's size. If the page hasn't reported after 800 ms, Rust does it anyway.
  - `island_resize` is ignored while the island is collapsed.
  - A test now checks that `shared.js` uses every event name and every command in `build.rs`.
- **The pill's window keeps the open width** (468 px) and is as tall as the pill.
  - Shrinking it to the pill's width would move its left edge each time. On Windows tao sets
    the position and the size in two calls, so a frame could show the shape jump sideways.
    Phase 3 kept the width fixed for the same reason.
  - So only the transparent sides must let clicks through:
    - macOS: transparent pixels already let clicks through (phase 2).
    - Windows: a window region that is the pill's rectangle (`SetWindowRgn`, which Electron's
      `setShape` also uses). It needs windows-sys's `Win32_Graphics_Gdi` feature.
    - X11: an input shape (`gtk_widget_input_shape_combine_region`). `gtk` 0.19 becomes a
      direct Linux dependency; it was already in the tree, so no new crate.
  - Expanding clears the region first.
- **Focus.**
  - On macOS the pill takes clicks without the app being active first (`accept_first_mouse`),
    so one click opens it.
  - After Esc or a tray click on macOS, the app gives up the focus (`NSApp.deactivate`).
    The app the user was in gets it back.
  - Windows and X11 have no such call: the pill keeps the focus until the user clicks
    elsewhere.
- **The page** (`main.js`):
  - One loop (`settle`) grows, fits and shrinks the shape, one change at a time, so the
    window still never changes size during an animation.
  - A collapse that comes while the island is growing turns the shape around at once, and so
    does an expand that comes while it is shrinking. The window is still big enough in both
    cases.
  - A collapse saves a pending valid edit and drops an invalid one, as a close does. Once
    shrunk, the next open starts at the device list.
  - As the pill, the content is `inert`, and the shape becomes a button labelled "Open Plug
    Me Maybe".
  - Reduced motion: the shape now switches between the pill and the panel at once, and the
    content fades in. Before, it faded in at the open size, which would have hidden the pill.
- **Rows open Settings:**
  - A click on a row, or Enter or Space on a focused one, shows Settings and puts the focus
    on *Devices* (back).
  - Rows get a pointer and a hover background.
  - Each row is described as "Opens Settings" (`aria-describedby`), so screen readers say
    what a row does.
- **A deviation from PLAN §2:** an island that has been opened keeps its webview alive while
  it is a pill. That is what keeps the pill on screen.
  - Phase 2 measured the open island at 22.5–23 MB for the app, plus WebKit's helper
    processes (about 86 MB RSS together) on macOS.
  - Not measured again: the pill's page does nothing between updates.
  - Closing the island still frees all of it.
- **Checks:**
  - fmt, clippy (`-D warnings`), 238 tests passed (1 ignored), and the Linux and Windows
    check scripts.
  - An offscreen WKWebView run of the page with a stub bridge, reading DOM state and calls
    only: 29 checks in island mode and 4 in window mode passed, with no script errors and no
    CSP violations. It covered the first open, rows opening Settings by click, Enter and
    Space, collapse to the pill (button role, inert content, the turn reported, no resize),
    an invalid edit dropped, a pill click and expand, turning around halfway, Esc and padding
    clicks, keys on the pill, and closing from the pill.
  - The debug app ran in demo mode for 12 s with an empty log.
- **Still to VERIFY:**
  - How it all looks and moves, by eye: the collapse and expand, turning around halfway, and
    the cursor on the pill.
  - macOS: one click on the pill when another app is active; the focus going back after Esc
    and after a tray click; clicks on the menu bar beside the pill reaching the menu bar.
  - Windows: the region lets clicks beside the pill through, and the pill's rounded corners
    still look right inside the region; the double-click and close guards.
  - X11: the input shape.
  - Over full-screen apps on a Mac without a notch, the pill shows over the top of the app.
    It stays there because of the island's Spaces settings from phase 2.
  - A screen unplugged while the island is a pill: the pill stays where macOS or Windows puts
    it until the next open re-places it.

## Device list, phase 5: platform code moved
- **Where the code went:**
  - `backends/win32.rs` (Windows):
    - the CfgMgr32 helpers: `device_ids`, `devnode_property`, and `locate_devnode`, split out
      of `present_node`;
    - the `DevGetObjects` helpers: `Objects`, `equals`, the property readers, `key`, `wide`,
      `last_error`;
    - the diagnostics log.
  - `backends/usb/hedgehog.rs`: the hedgehog-case source (HID I/O, settle timer, wake channel).
  - `backends/iokit.rs` (macOS): the IOKit query, with its test.
  - `windows.rs` keeps the Bluetooth read and its pure parsing, and `macos.rs` keeps
    `system_profiler` and its parsing.
  - The moved code was compared with the old code, function by function. The only
    differences are the ones listed in this section, plus `pub` where another module now
    calls a helper.
- **The hedgehog-case source** is registered on Windows as `SourceKind::Usb`, ahead of
  Bluetooth.
  - The mouse keeps its id, name and source, so its alert state carries over.
  - It gains `.usb()`, `.kind(Mouse)` and the parent hint `usb:03F0:0AB5`
    (`hedgehog_case::DONGLE`), all set in `hedgehog_case::device()`. The protocol is
    unchanged.
  - The hint is set now, since §4.2 describes the source with it, but it has no effect yet.
    No source lists `usb:03F0:0AB5@…`, so the merge drops the hint, and the mouse is a
    top-level row in the USB section. Once phase 6 lists the dongle, the mouse shows under it
    with no further change to this source.
  - It never fails: problems go to the log, as before.
  - Its `subscribe()` is the old settle wake-up. `Sources::subscribe` hands it on as before,
    since the Windows Bluetooth source sends no events.
- **The diagnostics log** is one per process: `static DIAG: Mutex<Log>` and `diag_line(&str)`.
  It keeps the same file, header, 1 MiB cap and `hedgehog-case:` stderr prefix.
  - Deviation: a plain `static Mutex` built by a `const fn`, not `LazyLock<Mutex<Log>>`. The
    log already opens its file at the first line, so nothing needs a lazy start.
  - The hedgehog-case state lock is still held across the dongle's I/O. The log's lock is
    taken for one line at a time, so the Bluetooth source never waits for the dongle.
- **The settle timer** (`SettleTimer`) is compiled for tests on every OS (the module is
  `cfg(any(windows, test))`), so its test runs on macOS and Linux too.
  - The test runs the real chain: a linked dongle's first poll, then the timer, then the
    channel. The link is dated almost 6 s back, so the test waits about 350 ms.
  - It checks that:
    - the read is asked for exactly `SETTLE` after the link came up;
    - the wake-up comes no earlier than that plus the 250 ms margin;
    - only one timer runs at a time;
    - a new timer can start once the last one fired.
- **`split_multi_sz`** stays in `windows.rs`: it is pure and tested on every OS there.
  `win32::device_ids` imports it.
- **What changes on Windows**, as the plan expects ("the HyperX mouse moves to the USB
  section"):
  - The island shows a USB section. Without the dongle it says "No USB devices connected",
    even with other USB devices plugged in, until phase 6 lists them all.
  - The two sources read in parallel, so a dongle that doesn't answer (about 1.6 s) no longer
    delays the Bluetooth read. Their log lines may interleave.
  - The tray's problem icon needs every source to fail with nothing listed (phase 4's rule).
    The hedgehog-case source never fails. So when Bluetooth fails completely, the island still
    shows the problem banner and the menu the problem line, but the icon stays a plain plug.
    The same will hold on every OS once phase 6 adds the USB source.
- **For phase 6:** with nusb added, Windows has two USB sources. `Sources::kinds()` then lists
  `usb` twice, and `Reading::failed` would show its message twice in the USB banner. Dedupe
  there.
- **Checks:**
  - fmt and clippy (`-D warnings`); 240 tests passed (1 ignored); the Windows and Linux check
    scripts.
  - The debug app ran in demo mode for 12 s with an empty log.
- **Still to VERIFY on Windows**, with the hedgehog-case checklist in docs/TESTING.md:
  - the mouse in the USB section, as a mouse;
  - its level about 6 s after it is switched on, without *Refresh now*;
  - one header line in the log, however long the app runs.

## The close button keeps the pill
Asked for on 2026-12-25, outside the plan's phases: the island must not disappear when × is
pressed. Once opened, it goes away only when the app quits. This replaces "Only the close
button, ⌘W / Ctrl+W or the OS close it completely" in *The island stays as a pill*.
- **The behaviour:**
  - The close button, ⌘W / Ctrl+W and the OS's close requests (Alt+F4 on Windows, a window
    manager's close on X11) shrink the open island into the pill, exactly as Esc does. A
    pending valid edit is saved and an invalid one dropped. On macOS the app the user was in
    gets the focus back.
  - On the pill they do nothing. *Quit* in the tray menu is the only way to take the island
    off the screen.
  - Window mode (no tray, or Linux under Wayland) has no pill and is unchanged: these keys and
    the button close the window. With a tray, it opens again from there; without one, closing
    it quits, as before.
  - An island whose page is still loading was never shown, so a close request still closes
    it. A tray click during a slow cold start still takes the open back, too.
- **How:** only the state machine decides it. `close_requested` puts an open island away
  (`dismiss`: the pill in island mode, a close in window mode), ignores the pill, and closes
  an island that is still loading. The page still sends every close through Rust
  (`closeWindow()`, then `CloseRequested`), so the page and the OS share one path. After a
  close request, Rust gives the focus back on macOS, as it does after Esc.
- **A page that couldn't start** (the window-mode fallback inside the island's window) closed
  itself on a collapse. Now it can't: it ignores the collapse, so Rust makes the window the
  pill's size, and the next expand asks for room for its message again.
- **A trade-off with PLAN §2:** once opened, the island's webview stays alive until the app
  quits, since × no longer frees it. Phase 2 measured the open island on macOS at
  22.5–23 MB for the app, plus WebKit's helper processes (about 86 MB RSS together). Not
  measured again.
- **Docs:** the keyboard check in docs/TESTING.md now describes this. The README's "Esc or
  ⌘W / Ctrl+W closes it" still describes v1's window. Phase 9 rewrites the README.
- **Tests:** three state-machine tests replace one: a close request shrinks the island, a
  window-mode window closes, and an island still loading closes. Three tests that closed an
  island now use a window-mode one.
- **Checks:**
  - fmt and clippy (`-D warnings`); 242 tests passed (1 ignored); the Windows and Linux check
    scripts. `node --check` parses the page's scripts.
  - The debug app ran in demo mode for 12 s with an empty log.
- **Still to VERIFY**, by hand:
  - On each OS, × and ⌘W / Ctrl+W shrink the island into the pill, and a click on the pill
    or the tray icon opens it again.
  - macOS: the focus goes back to the app you were in.
  - Windows: Alt+F4 on the open island shrinks it, and on the pill does nothing.
  - *Quit* takes the island away.

## Device list, phase 6: USB devices
- **The USB source** (`backends/usb/list.rs`) runs on every OS. It comes first, then the
  hedgehog-case source (Windows) and Bluetooth.
  - Each read lists nusb's devices (`list_devices`), once each by `id()`, and adds what the OS
    says (`Extras`, one per OS). `usb::devices` then turns them into rows.
  - No device is opened. Only the product string nusb already has is used, never
    `get_*_string()` or the serial number.
  - A failed listing is one problem, "Couldn't list USB devices (…)", shown in the island's USB
    banner.
- **Dependencies:** `nusb = "0.2.10"` and `futures-core = "0.3"`. Cargo.lock gains only nusb;
  everything it needs was already in the tree, windows-sys 0.101 included. The release size
  wasn't measured in this phase (the plan's estimate is about 50 KB).
- **Plug/unplug events:**
  - The watch is created in `UsbSource::start()` at app start, before the first listing, so no
    event is missed. It is called `start`, not `new`: it starts a thread, so it shouldn't be a
    `Default` (clippy's `new_without_default`).
  - A `usb-hotplug` thread polls the watch with a park/unpark waker. What the events say is
    ignored and never logged, since their `Debug` would print a `DeviceInfo`.
  - `Bursts` (pure, tested) asks for a re-read 500 ms after a burst's first event and once
    more 2 s after its last. Later events don't push the first re-read back, so a long burst
    can't hold the update. Each request is a `try_send` into a capacity-1 channel, and the
    thread ends when the channel closes.
  - If the watch or its thread can't start, one stderr line (`usb: no plug/unplug events (…)`),
    and the list updates on the interval.
- **Rows** (`backends/usb/mod.rs`, pure, tested on every OS):
  - Never shown: hubs (class 09), billboard devices (class 11) and Bluetooth radios (an
    E0/01/01 interface, or that device class when the OS gave no interfaces). A device with a
    Bluetooth interface is hidden as a whole, even with other interfaces (a Wi-Fi and
    Bluetooth combo).
  - Built-in devices show only with *Show built-in devices* on. "Unknown" shows.
  - Names: the product string, trimmed, so a device the OS names is never renamed. Without
    one:
    1. the receiver table: 26 entries, the HyperX dongle and the Logitech and Lenovo receivers
       that the kernel's `hid-logitech-dj.c` and Solaar name (their IDs only). Until phase 7
       it only names them.
    2. "<vendor> <kind>" from 151 short brand names, such as "Logitech keyboard";
    3. "USB device VVVV:PPPP".
  - Ids as in §3.1: `usb:VVVV:PPPP@<bus>-<ports>`. Without a port chain: `@x<hash>-<port>` on
    Windows (FNV-1a, 32 bits, of the hub's instance ID, which can hold a serial number) and
    `@addr<n>` elsewhere. Duplicates get `#2`, `#3` in listing order.
- **Kinds** (`backends/kind.rs`): the §4.1 table. Each interface's kind counts once, in
  `Kind` order.
  - Audio by whole words of the name, case ignored: headset(s), headphone(s), speaker(s),
    mic or microphone(s). "soundbar" (a speaker) and "mic" are additions.
  - Addition: an audio interface on a device that also has a video interface is a microphone
    (a webcam's), so a webcam reads "webcam, microphone".
  - A still-image device (06/01/01) is a phone when its name has the word iPhone or iPad, and
    a camera otherwise.
- **Built in, per OS:**
  - Linux (`usb/linux.rs`): the `removable` walk from §4.1, over
    `/sys/bus/usb/devices/<bus>-<ports>`, named from nusb's bus number and port chain, so no
    symlink needs resolving. Root hubs are never asked. Tested on a temp-dir fixture.
  - Windows (`usb/windows.rs`): `DEVPKEY_Device_InLocalMachineContainer`, else the container
    ID compared with the local machine's. The container ID is read only when the first answer
    is missing.
  - macOS (`usb/macos.rs`, `iokit::usb_entry`): the device is found by its registry ID. Its
    port type is `port-status & 0xF` of its port, or else its own `USBPortType`.
    - Internal (2) → built in. Captive (1) → built in at depth 1 only. The T2's virtual bus
      (nusb's `VHCI` buses) → built in. Other types → external. No type → unknown.
    - Deviation: "a root port of a built-in controller" became "depth 1": every controller a
      Mac lists counts as its own. A Thunderbolt dock's controller with a captive port would
      count too, which seems unlikely.
    - Seen on this Mac (Apple silicon): its own USB-C ports report type 5 and the ports of the
      hub on them 0. Neither is internal or captive, so both are external, as expected.
  - Deviation from §3.2 ("a failed built-in check logs one line"): a missing answer isn't
    logged. It is expected (desktops, a device unplugged during the read), and a line per read
    would repeat at every interval and every plug.
- **macOS names:** nusb looks the product string up through the device's parents too, so a
  device without one would take its hub's name. The macOS extras use the device's own
  `kUSBProductString` (or `USB Product Name`), or none.
- **The setting:** `showBuiltIn` (default off) is the "Show built-in devices" switch in the
  island's Settings, after the macOS switch. `ReadRequest` gains `show_built_in`. A change
  is saved and read at once, since `set_settings` already asks for a refresh.
- **`Sources::kinds()`** names each kind once, in source order. On Windows the USB and
  hedgehog-case sources are both `usb`: a failed reading shows its message once in the USB
  banner, and the snapshot's `sources` lists `usb` once.
- **What changes:**
  - Every OS shows a USB section, with "No USB devices connected" when there are none.
  - On Windows, the HyperX mouse shows under its dongle's row, now that the parent hint
    resolves.
  - The tray's problem icon needs both sources to fail with nothing listed.
- **Checks:**
  - fmt and clippy (`-D warnings`); 275 tests passed (2 ignored), on top of the close-button
    change; the Windows and Linux check scripts.
  - The new ignored test `the_source_lists_and_watches` ran here: the watch started and the
    listing had no problems. A one-off print of its rows, since removed, showed the G502 as a
    mouse and the USB LAN adapter as a network adapter. Both hubs were hidden and nothing was
    built in.
  - The debug app ran in demo mode for 12 s with an empty log.
- **Still to VERIFY**, with docs/TESTING.md:
  - plugging and unplugging on each OS: a hub or dock in one update, and the Windows
    follow-up for kinds;
  - built-in devices hidden on a Windows laptop, a Linux laptop, an Intel Mac and a T2 Mac;
  - on Windows, the HyperX mouse under its dongle;
  - the release size.

## Device list, phase 7: receivers
- **What it adds:** HID usages on every OS, wireless receivers, the devices the Linux kernel
  finds behind a receiver, and the batteries the Linux kernel reads for USB HID devices.
- **HID usages → kinds** (`kind.rs`):
  - `kinds_from_hid_usages` maps §4.2's table. System Control, Consumer Control and vendor
    pages never decide a kind. Telephony only refines audio.
  - `kinds_of_usb_device` combines a device's interfaces and usages.
  - Deviation: a boot keyboard or mouse interface outweighs the keyboard, mouse and keypad
    usages on the device's other interfaces; receivers keep everything. Read literally, §4.2
    would show every wired gaming mouse (the G502 here) as "mouse, keyboard": they declare a
    keyboard collection for macros, as gaming keyboards declare a mouse. A device without a
    boot interface still gets them.
  - Deviation: a FIDO collection makes a device a security key and nothing else. A YubiKey's
    boot keyboard (it types one-time codes) and smart card are the key's own functions;
    otherwise it would show "keyboard, security key, card reader", with a keyboard icon (the
    icon follows the first kind).
  - Telephony turns plain audio into a headset. Audio whose name says speaker, headphones or
    microphone keeps that kind: the name says what it is.
- **Where the usages come from:**
  - Linux: `usb/descriptor.rs`, the item walker §4.2 describes, pure. Fixtures: HID 1.11's boot
    mouse and keyboard, a FIDO key, several top-level collections, nested collections, a page
    declared after its usage, 4-byte usages and pages, Push/Pop, locals ending at each main
    item, long items, truncated input and every byte value as a prefix.
  - Windows: one `DevGetObjects` query per listing over the enabled HID interfaces, with
    UsagePage, UsageId and InstanceId. Each collection goes to the first listed device among
    its device node's parents, at most three levels up, case ignored (`first_listed`, pure and
    tested). Never through the container.
  - macOS: one IOHIDDevice match per listing. Entries that are `Built-In` or whose `Transport`
    isn't USB are skipped. The usages are `DeviceUsagePairs`, or else the primary usage. The
    IOService parents are walked up to the IOUSBHostDevice (or IOUSBDevice), whose registry
    entry ID is nusb's `registry_entry_id`. Only named properties are read.
  - Each OS's `Extras::new` now takes the listing: Windows needs the instance IDs to stop at.
- **Receivers** (`usb/mod.rs`):
  - The table has §4.2's full list, 36 entries: phase 6's 26, plus C543 and C54D (named
    "Logitech Lightspeed Receiver" when the OS has no name) and the older HID++ and Bluetooth
    receivers C70A, C70E, C713, C714, C71B, C71C, C71E and C71F ("Logitech Receiver"). Phase 6
    had left them out because their names were uncertain; detection needs them, and their
    fallback names are generic. A test checks every ID in §4.2 is there.
  - The "carries" column: 03F0:0AB5 and 046D:C52F carry a mouse. Other receivers show every
    kind they declare, which the UI joins with "or".
  - Words: the product string is split on anything but letters, digits and `.`, so "2.4G" is
    one word. "2.4GHz" isn't "2.4g", as §4.2 lists it. `nano` and `bolt` count from 046D and
    17EF only. The fixtures from §4.2 are there, plus a few more.
  - On Linux, a device the kernel split into children is a receiver, whatever its VID:PID.
- **Devices behind a receiver, on Linux** (`usb/linux.rs`):
  - From each listed device's sysfs folder (nusb's `sysfs_path`): its interfaces (`1-2:1.0`…),
    the USB HID devices on them (`0003:VVVV:PPPP.NNNN`), and in each one its report descriptor,
    its power_supply and the HID devices inside it, which are the children.
  - Deviation in method: §4.2 scans `/sys/class/power_supply` and attaches each entry by sysfs
    ancestry. Walking down from each device reaches the same entries under the same rows,
    since a power_supply sits in its HID device's folder, without matching ancestry. A driver
    that put its power_supply elsewhere would be missed. **VERIFY** on Linux.
  - Bus `0003` only; Bluetooth HID devices (`0005`) are left to the Bluetooth source.
  - A power_supply counts when its `scope` is "Device". Deviation: also when it has no `scope`
    file, since one in a HID device's folder can't be the system's battery. Addition: one whose
    `present` is 0 doesn't count.
  - Children: only `HID_ID`, `HID_PHYS` and `HID_NAME` are read from the `uevent`; `HID_UNIQ`
    never is. The slot is the trailing `:N` of `HID_PHYS`. A child without a product ID or slot
    can't have a stable id and doesn't show, though it still makes its receiver a receiver.
    They are listed by slot.
  - Name: `HID_NAME`. If it ends in ` PID:xxxx`, "Logitech " + the power_supply's `model_name`,
    unless that already starts with "Logitech". **VERIFY** whether `model_name` ever differs
    there: in the kernel sources as I remember them, it is the same name without "Logitech ".
  - Shown only while the power_supply's `online` is 1 (**VERIFY**); never without a
    power_supply. Ids: `<receiver id>/<slot>:<PID>`, with `#2` if two are equal; never
    `HID_UNIQ` or the `.NNNN` counter. Their parent is the receiver.
  - A child's kinds come from its own report descriptor alone. A Logitech mouse that declares a
    keyboard too would show "mouse, keyboard". **VERIFY** on Linux how often that happens.
  - The devices behind a hidden built-in receiver still show, as top-level rows: merge drops a
    parent that isn't listed. Ids now count hidden built-in devices too, so the setting never
    changes an id (phase 6 counted the shown ones only).
- **Levels:** `capacity` (capped at 100), else the `capacity_level` word (Critical, Low,
  Normal, High, Full); "Unknown" gives none. Addition: a device's own battery whose power_supply
  says `online` = 0 gives no level, since the device behind the dongle is off.
- **Logging** (§3.2, "logs one line"): a failed read logs one line per distinct message for the
  whole run (`usb: couldn't read …`), on Windows into the shared diagnostics log. Messages name
  no path: a power_supply folder's name can hold a device's address. A missing file, `ENODATA`
  (a battery that hasn't reported yet) and `ENODEV` (a device leaving) are expected and not
  logged. Phase 6's built-in checks still log nothing.
- **What changes for the user:**
  - Receivers show as receivers: the receiver icon, "Wireless receiver" and "mouse or
    keyboard" ("mouse" for the HyperX dongle).
  - Game controllers, pen tablets, headsets and security keys get their kinds.
  - On Linux, the devices behind Logitech receivers show with their levels, and USB headsets and
    controllers with a battery show it.
- **Checks:**
  - fmt and clippy (`-D warnings`); 312 tests passed (2 ignored); the Windows and Linux check
    scripts.
  - The two ignored tests ran here and passed. Nothing was plugged into this Mac at the time,
    so the listing was empty and the G502 couldn't be checked. The new IOKit HID query, a
    regular test, ran (read-only) and worked.
  - The debug app ran in demo mode for 12 s with an empty log.
- **Still to VERIFY**, with docs/TESTING.md:
  - the hedgehog-case checklist on Windows (after phase 5, and again now), with the dongle as a
    receiver carrying a mouse;
  - on macOS, the G502 still "mouse";
  - on Linux, a Unifying or Lightspeed receiver's devices appearing and going with `online`,
    their names and levels, and a headset dongle's battery;
  - on Windows, a game controller as "game controller" (the HID usage join).

## Device list, phase 8: Bluetooth devices
- **What it adds:** every connected Bluetooth device on each OS, with a level or without, and
  its kind; the batteries the Linux kernel reads for Bluetooth HID devices. The macOS
  *Read headphone and AirPods levels* setting is gone, as agreed (§10).
- **Kind tables** (`kind.rs`), from §4.3: Class of Device, GAP Appearance, BlueZ's icon names,
  CoreBluetooth's `bt_type_*` keys and the 16-bit service UUIDs (`uuid16` reads the SIG's
  128-bit form). A combo peripheral is a keyboard and a mouse; imaging devices take every flag
  they set.
  - Addition: `bt_type_generic_phone` → phone and `bt_type_generic_computer` → computer. macOS
    shows them as "Phone" and "Computer", and §4.3's list has only the specific phones and
    computers.
  - Deviation: the HID UUIDs (0x1124, 0x1812) give no kind. They say "input device", and there
    is no kind that general; the audio ones do: Headset and Hands-Free → headset, an audio sink
    → audio.
- **Linux** (`linux.rs`):
  - Every connected device is listed, with `Paired`, `Bonded` or `CablePairing` true when BlueZ
    says any of them (a BlueZ that says none: connected is enough). Kind: appearance, class,
    icon, UUIDs, the first that says. `DEVICE_PROPS` has §4.3's eight more.
  - `Prop` gained `U16`, `U32` and `Strs`. `Strs` keeps an array's strings only; a byte array
    (`AdvertisingFlags`) reads as an empty list, which nothing reads.
  - Kernel batteries: `/sys/bus/hid/devices/0005:*`, only for the rows BlueZ gives no level, so
    the power_supply files are read only when needed. `HID_UNIQ` is the only `uevent` key read,
    and only to match the address; it is never logged. A power_supply whose `online` is 0 gives
    none; of two HID devices of one address, the first by name gives the level. The read runs
    on the reader thread after the D-Bus call. Failed reads log once (`bluez: …`), without
    paths.
  - Shared: the sysfs helpers moved from `usb/linux.rs` to `backends/sysfs.rs` (folders, files,
    `uevent`, power_supply, the HID device name check), and the level became
    `PowerSupply::level`. The once-per-message log moved from `usb/list.rs` to `backends/mod.rs`
    (`note_once(source, message)`), so every source logs the same way.
- **Windows** (`windows.rs`):
  - The listing rule, as §4.3: a device with a level hides only when its endpoint says it isn't
    connected; one without shows only when its endpoint says it is. An endpoint without
    IsConnected now still gives its name and kind (v1 skipped it, which also meant "unknown").
  - Kind: the endpoint's appearance, then its class (`(major << 8) | (minor << 2)`), then the
    node's `DEVPKEY_Bluetooth_ClassOfDevice`; a class that gives no kind falls through to the
    next. The keys are only requested; if that query fails, it runs again with the first three.
    Integers are read whatever their type (`int_value`, pure); the FFI checks the type numbers
    against windows-sys at compile time.
  - When the endpoints can't be read, each node's container ID is read and one
    `DevObjectTypeDeviceContainer` query says which containers are connected (`guid_from_text`
    reads their `{GUID}` ids). If that fails too, only devices with a level show, and the
    reading says "Couldn't tell which Bluetooth devices are connected". Which step answered is
    logged as a `bluetooth:` line when it changes.
  - `Objects::query` passes a null filter when there is none, as the container query needs.
    `guid()` moved here from `usb/windows.rs`, beside `guid_from_text`.
  - Logs for VERIFY: each distinct raw Cod.Major/Cod.Minor pair and ClassOfDevice value, with
    its type number, once (not just the first); and the endpoint miss, with counts only.
- **macOS** (`macos.rs`, `iokit.rs`):
  - IOKit: every IOHIDDevice whose `Transport` is Bluetooth or BluetoothLowEnergy, not built in,
    with its own `Product` (a parent's could be an Intel Mac's USB Bluetooth controller), its
    `DeviceAddress` (from it or its parents, as the battery match reads it) and its usages. It
    adds kinds to the battery services and lists the devices that report no level. It shares
    the IOHIDDevice walk with the USB usages query.
  - The profiler lists every connected device, parses `device_minorType` and never reads
    `device_rssi`. It runs when the last run is 60 s old, on *Refresh now* and when the island
    opens (that already refreshes). A failure is logged once and cached: until a run works, the
    reading says "Couldn't read Bluetooth audio devices", and IOKit's devices still show.
  - `CBLocalizable.loctable` is read once per run with core-foundation and inverted: English
    first, then the other languages by code, names lowercased, the first key keeps a name.
    Across the 41 languages, six names belong to two keys: headphones/headset (twice),
    display/video display (twice) and gamepad/toy controller, which give alike kinds, and
    laptop/wearable computer: in that one language a laptop's type reads as a wearable
    computer, which has no kind. The English names are the fallback table, and a regular test
    checks that they agree with the file.
  - Deviation: when IOKit and the profiler both know a device, the profiler's name wins (the
    one System Settings shows, a rename included), as Settings' names do on Windows and
    BlueZ's alias on Linux, and as the user asked ("name the same as OS sees"). IOKit's main
    level still wins, and the profiler's components and type are added.
  - Deviation: an IOKit failure no longer empties the source: the reading says so and keeps the
    profiler's devices (v1 failed the whole source).
  - A profiler device with neither an address nor a name is skipped (it has nothing to be known
    by).
  - Not done: the optional IOKit matching notification. A new HID device shows at the next
    poll, at *Refresh now* or when the island opens, like the audio devices.
  - **Why not IOBluetooth**, from research and not reproduced: `pairedDevices` misses BLE-only
    devices on some macOS versions, and `isConnected` is reported to be unreliable; under
    `cargo run` the terminal is the responsible process, it has no Bluetooth usage string, and
    macOS kills the process. If it's ever needed: `objc2-io-bluetooth` 0.3.2 with minimal
    features; a `src-tauri/Info.plist` with `NSBluetoothAlwaysUsageDescription` (Tauri embeds it
    in dev binaries and merges it into the bundle; not `-sectcreate`); call it only when
    `CBManager.authorization` is AllowedAlways (or, in the bundled app, on purpose when it is
    NotDetermined, to raise the prompt); never call `name()` (the binding's return type is
    non-optional, so a nil name panics); and expect a new prompt after every ad-hoc-signed
    update.
- **Settings:** `macosSystemProfiler` is gone from `Settings`, `ReadRequest`, the service, the
  island's form and the typedef. An old settings file's key is ignored on load and dropped at
  the next save. README and PERFORMANCE.md still mention the setting and the 10-minute run;
  they change with the other docs in phase 9.
- **The demo** already has Bluetooth devices without a level (the speaker) and with kinds, so
  it is unchanged.
- **Resolved VERIFY:**
  - CoreBluetooth's table loads with core-foundation on this Mac (macOS 26.6.2), and its English
    names match the fallback; "Clavier" reads as a keyboard.
  - The IOKit Bluetooth HID query runs read-only (a regular test); its results aren't printed.
- **Checks:**
  - fmt and clippy (`-D warnings`); 337 tests passed (2 ignored); the Windows and Linux check
    scripts.
  - The two ignored tests ran here (read-only) and passed: `system_profiler` ran and its output
    parsed (it wasn't printed); the USB listing worked.
  - The debug app ran in demo mode for 12 s with an empty log.
- **Still to VERIFY**, with docs/TESTING.md:
  - Windows: the raw class values in the log (Cod.Minor as the 6-bit minor), that endpoints
    match the devices with a level, and the container fallback reporting Connected;
  - macOS: that BLE HID entries carry `DeviceAddress` (one row, not two), and the kinds on a Mac
    set to another language;
  - Linux: the paired filter, kinds, and the kernel batteries of PlayStation, Switch and Magic
    devices;
  - still from earlier phases: the hedgehog-case checklist on Windows, the G502 as "mouse" on
    macOS, the Linux receiver checks, and a Windows game controller as "game controller".

## Device list, phase 9: docs
- **What it changes:** text, plus one test fix (below); nothing the app does changes.
  - **README:** rewritten for the device list. It says what the app shows (USB devices with the
    devices behind a receiver, Bluetooth devices, their kinds and levels) and how the island and
    its pill behave: Esc, a click elsewhere, × and ⌘W / Ctrl+W shrink it, only *Quit* removes
    it, and it is a normal window under Wayland or without a tray. It covers Settings behind the
    gear or a device row (with *Show built-in devices*), the tray menu, alerts and start at
    login. "Where the devices and levels come from" goes per OS, for USB and for Bluetooth. The
    status line no longer says "phase 9 of 10", and the 10-minute `system_profiler` run and its
    setting are gone.
  - **Release notes:** the first line and "After starting it" describe the device list, the
    island and its pill, and the one permission macOS asks for (notifications, at the first
    warning).
  - **TESTING.md:** *Tray* and *Main window* still described v1 (a battery icon, *Open window*,
    a window whose webview goes away on close). They now check the plug and its states, the
    counts in the tooltip and the menu, and *The island*: its sections and rows, the header, the
    pill and Settings. The single-instance check opens the island, and the Linux release check
    expects the device list. The intro says what the automated tests cover now.
  - **Code comments and metadata:** the Cargo description, and the module docs of `lib.rs`
    (windows were "destroyed on close") and `island.rs` (the island lived "until the user closes
    it"; it now lives until the app quits, or until its window closes in window mode).
- **Checked against the code while writing,** where the old text or a first draft was wrong:
  - the receiver table is Logitech's (34 IDs) plus one HyperX and one Lenovo ID;
  - the problem icon needs every source to have failed with no device listed;
  - a row shows its time left whenever the estimator has one (3 samples over 2 min while it
    drains), not only once the device is low;
  - the app asks for one permission, for notifications, the first time it has a warning.
- **Measurements** (PERFORMANCE.md, "At the end (phase 9)"), on the development Mac:
  - idle 15.2 MB (1.0 MB above v1) and 0.02 s CPU in 5 min; open 23.7 MB; the first open shown
    in 151 ms and sized in 209 ms; the binary 164 KiB above v1's.
  - **Resolved, the pill's cost** ("The island stays as a pill" left it unmeasured): about 9 MB
    above idle, plus WebKit's three helpers (about 90 MB RSS together) until *Quit*, and no CPU
    between reads.
  - **Resolved, the release size** (phase 6 left it unmeasured): 3,841,376 bytes against v1's
    3,673,280, built the same way from `621cd79` in a temporary worktree.
  - **`system_profiler` runs every 2 minutes by default, not every minute.** The check runs every
    2 minutes and the profiler at most once a minute, so it runs on every check. It reaches once
    a minute only with a shorter interval or after a USB plug event. Each open and *Refresh now*
    run it too. That is PLAN §2 rule 2 as written, and the docs say "at most once a minute".
  - **How the runs were counted:** polling the app's child processes every 0.2 s caught 2 of the
    7 runs, which last about a tenth of a second. The unified log has every run, by process ID;
    only process IDs and times were printed. zsh's `log` builtin hides `/usr/bin/log`, so the
    first queries returned nothing.
  - **A refresh the script didn't make,** at +368 s: a click on the pill, the tray icon or
    *Refresh now*. The notes say so.
  - The device counts in the Machine row are counts only: `system_profiler`'s JSON parsed
    in-process and the IOUSB plane's object classes. No names or addresses were printed.
- **Not done here:** the Windows and Linux measurements, which PLAN §2 leaves to the user; the
  table has their columns.
- **Fix, a flaky test** (a deviation: this phase was to change text only). The first test run
  failed `a_receivers_children_come_with_their_names_kinds_and_power`. It and
  `a_receivers_children_become_rows_under_it` both build their sysfs tree with `receiver()`, in
  the same folder (`plug-me-maybe-sysfs-<pid>-receiver`), so when they ran at the same time one
  could remove the other's files. It came with phase 7; phase 8 moved the fixture into
  `sysfs.rs` unchanged. The module alone failed 1 run in 30. `Fixture::files` now adds a counter
  to the folder name, as the settings tests' `TempDir` does, and the module passed 60 runs in a
  row.
- **Checks:**
  - fmt and clippy (`-D warnings`); 337 tests passed (2 ignored) after the fix; the Windows and
    Linux check scripts.
  - The release app measured as PERFORMANCE.md says (read-only, as in phases 1 and 2), and the
    debug app in demo mode for 12 s, with an empty log.
- **Still to VERIFY:** phase 8's list, unchanged, and the Windows and Linux columns of
  PERFORMANCE.md.

## Charging status

Asked after the plan: show when a connected device is charging. Branch
`feature/add-charging-status`.

- **What changed:**
  - `model::Charge` (charging, full, not charging) is what a source says, on `Device::charge`
    (`None` when it says nothing; not sent to the frontend). `DeviceView::charge` is what the
    island and the tray show: `charging` or `full` as the device says, else `charging` when the
    monitor infers it, else `null`.
  - The monitor raises no alerts for a charging device, closes its critical card when charging
    starts (before its level gets past the re-arm margin), and gives it no time left.
  - The island: a green **Charging** or **Charged** tag in place of Low or Critical ("Charging ·
    High" for a level given as a word), a green bar, the icon plain; the header names the lowest
    device that isn't charging; the bar's spoken value is "45 %, charging". The tray: "— 45 %,
    charging" or "— 100 %, charged" in the menu; the icon's dot and the tooltip's battery line
    leave charging devices out.
  - Sources: on Linux the kernel's `status` for every battery it reads (USB rows, the devices
    behind a receiver, the kernel batteries of Bluetooth devices); on macOS the list of power
    sources (`IOPSCopyPowerSourcesInfo`), matched by name; on Windows nothing, so the monitor's
    guess.
  - The demo: the headphones charge back from empty without saying so; the travel mouse starts
    on its charger, says Charging, then Full for 30 s, drains to 5 % and charges again.
- **The guess, for a device that says nothing** (a deviation from what was proposed: "the last
  rise within 10 minutes"). It counts as charging after two rises in a row with no drop, more
  than 2 % in all, while its last rise is recent: 10 minutes, or 1.5 times the time between its
  last two rises when that is longer, up to 30 minutes. A rise after more than 30 minutes without
  a reading starts a new climb.
  - Two rises, not one: a level estimated from the voltage can recover a little at rest, and one
    given in steps can flip between two of them. The HyperX mouse runs on AAA batteries and must
    never show Charging.
  - The longer hold: headsets that report through the hands-free profile give 10 % steps, about
    every 10–20 minutes while charging; a fixed 10 minutes would make the tag come and go.
  - The guess never says Charged: a level that stops at 100 % loses the tag after the hold.
  - What a device says wins: "not charging" hides the tag even while its level climbs.
- **macOS power sources:** the Mac's own battery (`Type` = `InternalBattery`), sources that are
  parts of a device (`Part Identity`, such as AirPods' buds and case, whose charge isn't the
  device's) and sources not present are skipped. A name counts only when one device and one
  source have it. Only the name, `Is Charging`, `Is Charged` and `Power Source State` are read,
  and nothing is logged. "AC Power" with neither flag says nothing.
- **Colors:** the green is `#30d158`, the island's switch green: 10.39:1 on the island's black,
  8.42:1 on `#1c1c1e`, and the bar 6.89:1 against its track (`#2c2c2e`). The tag says it in
  words, so color is never the only cue.
- **Alerts and snooze:** a snooze that ends while the device charges waits until it stops, then
  alerts at whatever level it is at. A card closed when charging started isn't closed again
  when the level passes the re-arm margin.
- **Checks:**
  - fmt and clippy (`-D warnings`); 360 tests passed (2 ignored), among them the macOS
    power-source read on this Mac (names not printed); the Windows and Linux check scripts.
  - The island page offscreen (as in phase 3: DOM state and computed styles, no pixels): rows
    charging, charged, charging with a word and charging without a level have the right tag,
    classes, spoken value and colors; the header skips the critical device that is charging; no
    script errors or CSP violations. The helpers in Node.
  - The debug app in demo mode for 15 s, with an empty log.
- **Still to VERIFY:** on macOS, an Apple accessory on its cable (is it in the list, under the
  name Bluetooth shows, and do its flags follow the cable?); on Linux, the kernel's status for a
  Logitech device and a controller; on every OS, the guess with a real device on its charger.

## Settings explained, and the rows' spacing

Asked after the charging status: say what Settings are for and what the alerts do, and fix the
last device row, which looked cut off at the bottom. Branch `feature/update-settings-tab`.

- **Settings:** an intro under the title (what the app watches, "Choose when and how", saved as
  you go), the settings in three titled groups (*When to warn*: the two levels; *How to warn*:
  notifications and the popup; *Devices*: the interval and built-in devices), a help line under
  each, and two notes: a warning comes once and again only after the battery is charged above its
  level, never while charging; *Pause alerts for 1 h* is in the plug icon's menu. "On-screen popup
  when a battery is critical" became "On-screen popup", its help line saying when.
  - Each help line is inside its control's label, so a click on it still works the control, but
    `aria-hidden`, so the control's name stays short; `aria-describedby` makes it the control's
    description (a description may point at hidden text).
  - The texts follow the code: one notification per level, the card for critical only, re-armed
    5 points above the level (said as "charged above its level"), no alerts while charging, and
    opening the island reads at once.
  - Measured offscreen: the page is 749 px tall in the island (was 413), which fits this Mac's
    1,200 px tall screen; on a shorter screen it scrolls.
- **The rows** (measured offscreen, as layout numbers): a row ending in a bar had 9 px below the
  bar but about 13 px above the name's capitals, and the icon of a row without a level sat 5.5 px
  from its top and 4.5 px from its bottom. Rows without a level sort last, so the last row of a
  section usually showed the smaller gap against the card's rounded bottom. The island itself was
  sized right: its height equals the content's, and nothing scrolled.
  - Now every row has 10 px of padding (was 9) around an 18 px name line, set in px so the icon
    and the receiver's lines line up in every engine; the icon is centred on that line (6 px from
    the top and bottom of a row without a level); a bar or a detail line keeps 3 or 2 px more
    below it, so it ends about 13 px from the bottom, as the name starts about 14 px from the top.
  - The receiver's connector lines are worked out from the same padding (`--row-pad`,
    `--name-mid`) instead of fixed numbers.
  - The tag and the % are on the name's baseline with `line-height: 1`: on the 18 px line the
    smaller tag sat half a pixel low and made rows with a tag a pixel taller.
  - Rows are 2 to 5 px taller: the demo list grew from 572 to 608 px.

## A device's page

Proposed after the Settings work ("what would be a better UX when the user presses a device?")
and approved as proposed. Branch `feature/add-device-page`, committed and pushed without a review
stop, as asked.

- **A row opens its device's page** in the island, in place of the list, like Settings: before,
  a click on a row opened Settings (asked in phase 4). Settings stays behind the gear button. The
  page opens with its details already fetched, so it doesn't grow as they arrive, and they are
  fetched again after each reading. *‹ Devices* goes back with the focus on the row; the page's
  title takes the focus when it opens, so a screen reader says which device it is. Shrinking into
  the pill goes back to the list, as it did from Settings.
- **The history** is a new log per device in the monitor, apart from the estimator's samples
  (which charging resets, and which keep 240): at most one level a minute, for a day, so at most
  1,440 points, about 23 KB a device. Charging doesn't reset it, a level given as a word isn't
  logged, and it is kept in memory only: it starts empty when the app starts, and goes with the
  device's other state after a day unseen. `device_details` adds the latest reading when it came
  less than a minute after the last one logged. Times are the monitor's, so 60× faster in demo
  mode, like the estimate.
- **The chart** follows the dataviz method, except its "render it and look" step (no screenshots
  in this project): checked as layout numbers offscreen instead.
  - One series, so no legend; the section's title says the span: the shortest of 30 min, 1, 2, 3,
    6, 12 or 24 h that holds the readings. The y axis is fixed at 0–100 %, with hairline
    gridlines at 0, 50 and 100.
  - The line is the island's accent blue (`--accent`), not a status colour; a 10 % wash under it;
    the latest reading a dot ringed in the card's colour. It breaks where readings stop for more
    than 3 typical steps, and at least 10 minutes (the device was away), instead of drawing
    across the gap.
  - The warning levels are dashed reference lines in the secondary text colour, with one label
    for both ("Warnings at 20 % and 10 %"): at the defaults they are 11 px apart, too close for
    a label each. The label goes above the low line, or below the critical one when the low line
    is near the top.
  - Hover shows a crosshair at the nearest reading and a tooltip, the level first; focusing the
    chart shows the latest, and the arrow keys, Home and End step through them. The chart's
    accessible name sums it up ("from 62 % to 22 %, lowest 22 %"), and *Show readings* lists up
    to 12 readings, evenly spread, the oldest and the latest included.
- **Warn me about this device** saves the device's id in a new `mutedDevices` list in
  settings.json (at most 256 ids, each at most 256 characters), through a new command,
  `set_device_muted`. The settings form never changes it: `set_settings` keeps the saved list,
  whatever the form sends.
  - A muted device raises no notification or card, an open card for it closes (the monitor
    reports it resolved, as when charging starts), and the tray icon, its tooltip and the header
    leave it out. It is still followed: its level, estimate and history go on.
  - Turned back on, it doesn't repeat a warning it already gave at its current level; one it
    missed while muted comes with the next reading, because muting skips the alert steps rather
    than marking them done.
  - A Bluetooth device's id is its address, so the list holds addresses. They stay in the local
    settings file; the page never shows them and nothing logs them.
- **About:**
  - where the level is read from, in words;
  - "Last read", the time of the last reading, which reads every device at once (a new
    `checked_at` in the state);
  - for a USB device, its vendor and product IDs and its port, parsed from its id
    (`usb:VVVV:PPPP@<bus>-<ports>`). The bus is shown only when it is a number: on Windows it is
    a location path. A device behind a receiver gets neither, because its IDs are the
    receiver's: it gets a link to the receiver instead. A receiver lists the devices behind it,
    as rows that open their own pages.
- **Parts** (Left, Right, Case) each have a bar coloured by their own level, so a nearly empty
  case is red; a note says the case doesn't count for warnings, which follow the buds.
- **Skipped:** *Hide this device* (proposed as optional), to keep the scope tight.
- Measured offscreen, the earbuds' page is 850 px tall in the island, a receiver's 523 px, the
  webcam's 397 px: they fit this Mac's 1,200 px tall screen, and scroll on a shorter one.

## The pill's reading

Asked after the device page ("when the app is opened and the island is mounted but not
expanded, can we display something in there?"), proposed and approved: a reading in the pill,
and short moments with their own setting. Branch `feature/add-pill-status`, committed and pushed
without a review stop, as asked.

- **What it shows at rest:**
  - the device that needs charging most (as the header picks it), its icon and level amber or
    red;
  - else the lowest one charging, with a green bolt;
  - else the lowest battery, in plain white;
  - else the plug and how many devices there are.

  Devices whose warnings are off are left out, as in the header and the tray. The pill's label
  says it for screen readers ("Open Plug Me Maybe, Mouse 18 %, low"); the text itself is hidden
  from them.
- **Its size.** Without a notch (this Mac, Windows, Linux) the pill keeps its 200 px, and a long
  name is cut short. Around a notch, 44 px of black each side of it hold the icon (left) and the
  level (right), with round ends; the notch alone keeps its tighter corners. The first open
  still grows out of the notch itself: the pill only takes its width once the island has shrunk
  into it.
- **Moments:** when a battery turns low or critical, or a device starts charging, the pill grows
  for 4 seconds to say so ("Mouse is critical · 8 %"; beside a notch "Mouse" left of it and
  "Critical · 8 %" right of it), then goes back to its reading.
  - It grows to fit its text: up to 360 px wide, or 130 px each side of a notch. A longer name is
    cut short.
  - Moments from one reading are said one after the other, three at most waiting.
  - Opening the island stops them, and an open island ignores them: it shows everything already.
  - The text fades out and in (110 ms) as it changes; with reduced motion it changes at once.
  - Low and critical moments are the alerts, so the same rules apply: none while alerts are
    paused, for a muted device, or for a snoozed one.
  - Charging that starts is new: the monitor now reports it (`charging_started`), but not while
    alerts are paused or for a muted device (a snooze doesn't hold it back: the snooze is about
    the critical level). It reports it only for a device that was there at the last reading, so
    one connected already charging says nothing, as connecting never notifies. Put on power
    already full, a device "is charged".
  - Rust sends them to the island after the snapshot, as `pill-moment`, only when the island
    exists and the new **Say it in the pill** setting (`pillMoments`, on by default) is on. The
    setting is hidden in window mode, which has no pill.
- **Clicks follow the pill's width.** The page reports the width it draws (`island_pill_width`):
  a wider pill at once, a narrower one once it has shrunk, and the rest width at once when the
  island shrinks into the pill, since Rust sizes the window right after. While the window is the
  pill, Rust makes only that much of it take clicks: a window region on Windows, an input shape
  on X11. macOS lets clicks through transparent pixels by itself. The window keeps the open width
  (468 px), wider than any pill, so it never needs resizing.
- Checked offscreen as DOM state and layout numbers: the reading, the tones, the label, the
  widths sent to Rust (200, then 347 for a long name, then back), the notch layout (273 px at
  rest, the sides 44 px each, a long name cut at 130), a moment cut short by an open, and the
  setting turned off. Settings is 819 px tall with the new switch (749 before).
