# Decisions and deviations from PLAN.md

This log records where the implementation differs from PLAN.md or fills in a detail it left open.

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
