# Plug Me Maybe

A small tray app for Linux, macOS and Windows that watches the battery level of your connected
Bluetooth devices and warns you before one of them switches off.

> **Status:** early development (phase 9 of 10). Tray, main window, notifications, alert cards,
> start at login and real battery levels are written for Linux, Windows and macOS. They've been
> tested on macOS; the Windows and Linux versions are type-checked but not yet tried on real
> machines. Final docs and performance measurements are still to come.

## Download

Ready-made installers for macOS, Windows and Linux appear on the
[Releases page](https://github.com/ilungu01/plug-me-maybe/releases) once a version is published.
The notes there say which file to pick and how to open the app the first time. It isn't signed
with a paid certificate, so macOS and Windows warn once. To build it yourself instead, read on.

## Run it

You need Rust (install it with [rustup](https://rustup.rs)), version 1.92 or newer, plus the Tauri
system prerequisites for your OS: <https://v2.tauri.app/start/prerequisites/>.
You don't need Node or the Tauri CLI.

```sh
cargo run                   # debug build
cargo run -- --demo         # fake devices that drain quickly; time runs 60× faster
cargo run --release         # small, optimized build
```

Options: `--demo`, `--interval <secs>` (poll interval override, 1–3600) and `--version`.

The app lives in the tray (the menu bar on macOS). The icon shows the lowest device's level,
colored green, amber (low), red (critical) or grey (no data). Hover it to see every device.
Left-click it (or choose **Open window** from its menu) to open the main window, which lists the
devices lowest first and holds the settings. Closing the window frees it completely; the app keeps
running in the tray. Right-click the icon for the device list, **Open window**, **Refresh now**,
**Pause alerts for 1 h**, **Start at login** and **Quit**. In the window, **Esc** or **⌘W** / **Ctrl+W**
closes it.

**Start at login** is off until you tick it. It registers the copy of the app that is running at
that moment (under `cargo run`, the debug build in `target/`), so tick it in the build you mean to
keep. It adds a Launch Agent on macOS (System Settings → General → Login Items lists it, and macOS
shows a "Background Items Added" notice), a `Run` registry entry on Windows (Task Manager → Startup
apps; for the current user, or for all users if the app runs as administrator), and
`~/.config/autostart/Plug Me Maybe.desktop` on Linux. Unticking it
removes the entry; removing it in the OS settings unticks the box.

Only one copy runs at a time. Starting it again (also with `--demo`) just opens the running
copy's window.

When a device gets low you get one system notification; when it gets critical you also get a small
card in the corner of the screen (top-right on macOS, bottom-right elsewhere) with **Remind me in
30 min** and **Dismiss**. The card never takes keyboard focus and closes itself once the device is
charging. Both can be turned off in Settings. Under `cargo run` on macOS, notifications appear as
coming from Terminal; a bundled app shows its own name.

Manual test checklist: [docs/TESTING.md](docs/TESTING.md).

Settings are saved as JSON in the OS config folder (`com.plugmemaybe.app/settings.json`).

### Checking the other OSes' builds

There is no CI, so two scripts type-check and lint the build for another OS from the one you're
on (`cargo check` + `cargo clippy -D warnings` for that target; pass another target as the first
argument):

- `scripts/check-linux.sh`: Linux (`aarch64-unknown-linux-gnu`). Needs `rustup` and `python3`.
- `scripts/check-windows.sh`: Windows (`x86_64-pc-windows-msvc`). Needs `rustup`.

They link and run nothing, so they can't replace testing on that OS.

### Making a release

The installers are built on GitHub by `.github/workflows/release.yml`, which runs only when asked:

- **Trial build:** on the repo's Actions tab, pick **Release → Run workflow**. After about 20–30
  minutes the run page offers the installers for download (kept 14 days). Nothing is published.
- **Release:** set the new version in both `src-tauri/Cargo.toml` and `src-tauri/tauri.conf.json`,
  commit, then tag and push the tag (`git tag v0.2.0 && git push origin v0.2.0`). The workflow
  builds everything and creates a **draft** release. Check it on the Releases page and press
  **Publish**.

## Where the battery levels come from

The app only reads what the OS already knows. It never pairs with, connects to or scans for
devices.

### Linux

The app reads levels from **BlueZ** over D-Bus: connected devices that publish
`org.bluez.Battery1`. That covers most BLE devices (mice, keyboards, many earbuds) and anything
PipeWire or PulseAudio forwards to BlueZ. It updates as soon as BlueZ reports a change, and also
checks on the interval as a fallback. If BlueZ isn't running, the app shows "Bluetooth service not
available" and keeps retrying.

- **Classic headsets (HFP):** many only report their battery through the hands-free profile.
  PipeWire or PulseAudio reads those reports and hands them to BlueZ through its battery-provider
  API. Since BlueZ's late-2023 releases that API is no longer experimental, so it works out of the
  box. On **older BlueZ**, enable it in `/etc/bluetooth/main.conf`:

  ```ini
  [General]
  Experimental = true
  ```

  Then run `sudo systemctl restart bluetooth`. Some headsets still report nothing; that depends on
  the headset and the PipeWire version.
- **GNOME** shows tray icons only with the *AppIndicator and KStatusNotifierItem Support*
  extension.

### Windows

The app reads the battery level Windows itself shows in **Settings → Bluetooth & devices**. If
Windows shows no percentage for a device, the app can't either. A device that is paired but not
connected is hidden, even though Windows keeps its last level. Needs Windows 10 version 1809 or
newer (every supported Windows qualifies). Problems reading Bluetooth are also written to
`%TEMP%\plug-me-maybe-hedgehog-case.log`, on lines starting with `bluetooth:`.

**HyperX Pulsefire Haste 2 Core Wireless on its 2.4 GHz dongle (the hedgehog-case flow):**
Windows never learns this mouse's level, so when the dongle (USB `03F0:0AB5`) is plugged in, the
app asks it directly. This is the app's only exception to reading what the OS knows. The mouse is
listed as `ej-tvoiu-mati`, and after it's switched on its level takes about 6 s to appear. The
protocol is reverse-engineered, not documented by HyperX, so a firmware update could break it.
Without the dongle nothing changes. What happens is logged to
`%TEMP%\plug-me-maybe-hedgehog-case.log`.

### macOS

Two sources, merged by Bluetooth address:

- **IOKit**, on every check: any device that reports a `BatteryPercent` to the system, such as
  Magic Mouse, Magic Keyboard, Magic Trackpad and many other mice, keyboards and game controllers.
  This is cheap.
- **`system_profiler`**, for AirPods and Beats (Left / Right / Case), other headphones, and any
  other connected device that macOS has a level for but IOKit doesn't: at most every 10 minutes,
  and whenever you choose **Refresh now**. It's slower, so these levels can lag by up to 10
  minutes, and a pair you just put away can stay listed until the next check. Turn it off in
  Settings ("Read headphone and AirPods levels").

If the Bluetooth menu in the menu bar shows no battery % for a device, the app can't show one
either. That's common for keyboards and mice that don't report their level over Bluetooth, and
for anything connected through a USB receiver (e.g. Logitech Unifying or Bolt), whose level only
the maker's own app can read.

## License

[MIT](LICENSE)
