# Plug Me Maybe

A small tray app for Linux, macOS and Windows that watches the battery level of your connected
Bluetooth devices and warns you before one of them switches off.

> **Status:** early development (phase 3 of 10). The tray works with fake devices (`--demo`);
> real Bluetooth backends, the main window and alert popups are still to come.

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

The app has no window. Look for the battery icon in the tray (the menu bar on macOS). It shows the
lowest device's level, colored green, amber (low), red (critical) or grey (no data). Hover it to
see every device. Right-click it for the device list, **Refresh now**, **Pause alerts for 1 h** and
**Quit**.

## License

[MIT](LICENSE)
