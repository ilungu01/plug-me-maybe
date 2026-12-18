# Plug Me Maybe

A small tray app for Linux, macOS and Windows that watches the battery level of your connected
Bluetooth devices and warns you before one of them switches off.

> **Status:** early development (phase 5 of 10). Tray, main window, notifications and alert cards
> work with fake devices (`--demo`); real Bluetooth backends are still to come.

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

## License

[MIT](LICENSE)
