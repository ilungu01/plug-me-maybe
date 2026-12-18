# Plug Me Maybe

A small tray app for Linux, macOS and Windows that watches the battery level of your connected
Bluetooth devices and warns you before one of them switches off.

> **Status:** early development (phase 7 of 10). Tray, main window, notifications and alert cards
> work; real battery levels are read on Linux (BlueZ) and Windows. The macOS reader is still to
> come; use `--demo` there.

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
**Pause alerts for 1 h** and **Quit**.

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
newer (every supported Windows qualifies).

## License

[MIT](LICENSE)
