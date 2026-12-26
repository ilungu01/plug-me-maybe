/// Commands the frontend may call. Tauri generates an `allow-<command>` permission
/// for each (underscores become dashes), and a window can only call the commands
/// its capability grants (see `capabilities/`). Keep in sync with
/// `tauri::generate_handler!` in `src/lib.rs`.
const COMMANDS: &[&str] = &[
    // the island (the main window)
    "get_state",
    "set_settings",
    "device_details",
    "set_device_muted",
    "refresh_now",
    "island_resize",
    "island_expand",
    "island_collapse",
    "island_shrunk",
    "island_pill_width",
    // alert cards
    "get_alert",
    "snooze",
    "dismiss_alert",
];

fn main() {
    tauri_build::try_build(
        tauri_build::Attributes::new()
            .app_manifest(tauri_build::AppManifest::new().commands(COMMANDS)),
    )
    .expect("failed to run the Tauri build script");
}
