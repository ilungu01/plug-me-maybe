# Plug Me Maybe

A small tray app for Linux, macOS and Windows that watches the battery level of your connected
Bluetooth devices and warns you before one of them switches off.

> **Status:** early development (phase 1 of 10, the skeleton). Right now it only shows a tray icon
> with a *Quit* entry.

## Run it

You need Rust (install it with [rustup](https://rustup.rs)), version 1.92 or newer, plus the Tauri
system prerequisites for your OS: <https://v2.tauri.app/start/prerequisites/>.
You don't need Node or the Tauri CLI.

```sh
cargo run              # debug build
cargo run --release    # small, optimized build
```

The app has no window. Look for the battery icon in the tray (the menu bar on macOS). Right-click it
and choose **Quit** to exit.

## License

To be decided.
