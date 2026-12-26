//! Plug Me Maybe: a tray app that shows the USB and Bluetooth devices connected to the
//! computer and warns before their batteries run out.
//!
//! The app starts with no windows at all, and the tray icon is its only permanent UI:
//! the island is created the first time it opens (then it stays as its pill until
//! *Quit*, or until its window closes in window mode), and alert cards come and go
//! (PLAN §2, docs/DECISIONS.md, "The island stays as a pill"). So the process must
//! keep running with zero windows. See [`on_run_event`].
//!
//! If the tray icon can't be created, the island opens as a normal window instead,
//! and closing it quits: a tray app without a tray must not keep running invisibly.

pub mod backends;
mod commands;
pub mod island;
#[cfg(target_os = "macos")]
mod island_macos;
pub mod model;
pub mod monitor;
pub mod service;
pub mod settings;
mod tray;
pub mod tray_icon_render;
mod windows_ui;

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use tauri::{App, AppHandle, Manager, RunEvent};

use crate::backends::Sources;
use crate::monitor::{Monitor, ScaledClock, SystemClock};
use crate::service::{AppState, State};

/// Display name used in window titles, the tray tooltip and notifications.
pub const APP_NAME: &str = "Plug Me Maybe";

/// Set when the tray icon couldn't be created; see the module docs.
static NO_TRAY: AtomicBool = AtomicBool::new(false);

/// Whether the app runs without a tray icon (then the island opens as a window).
pub(crate) fn no_tray() -> bool {
    NO_TRAY.load(Ordering::Relaxed)
}

/// How much faster the monitor's clock runs in demo mode.
const DEMO_TIME_FACTOR: f64 = 60.0;

/// Command-line options. Parsed by hand to avoid a CLI crate.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Args {
    /// `--demo`: fake devices that drain quickly, time runs 60× faster.
    pub demo: bool,
    /// `--interval <secs>`: poll interval override (not saved).
    pub interval: Option<u32>,
    /// `--version`: print the version and exit.
    pub version: bool,
}

/// Accepted range for `--interval`. Wider than the settings range so developers
/// can poll fast.
const CLI_INTERVAL_RANGE: std::ops::RangeInclusive<u32> = 1..=3600;

impl Args {
    /// Parses the arguments after the program name. Never fails: problems become
    /// warnings, because the OS or the autostart entry may pass arguments we don't
    /// know (e.g. macOS's `-psn_…`).
    pub fn parse<I: IntoIterator<Item = String>>(args: I) -> (Self, Vec<String>) {
        let mut parsed = Self::default();
        let mut warnings = Vec::new();
        let mut args = args.into_iter();
        while let Some(arg) = args.next() {
            let (flag, inline_value) = match arg.split_once('=') {
                Some((flag, value)) => (flag.to_owned(), Some(value.to_owned())),
                None => (arg.clone(), None),
            };
            match flag.as_str() {
                "--demo" => parsed.demo = true,
                "--version" | "-V" => parsed.version = true,
                "--interval" => {
                    let value = inline_value.or_else(|| args.next());
                    match value.as_deref().map(str::parse::<u32>) {
                        Some(Ok(secs)) if CLI_INTERVAL_RANGE.contains(&secs) => {
                            parsed.interval = Some(secs);
                        }
                        _ => warnings.push(format!(
                            "ignoring --interval {}: expected seconds between {} and {}",
                            value.unwrap_or_default(),
                            CLI_INTERVAL_RANGE.start(),
                            CLI_INTERVAL_RANGE.end()
                        )),
                    }
                }
                _ => warnings.push(format!("ignoring unknown argument {arg:?}")),
            }
        }
        (parsed, warnings)
    }
}

pub fn run() {
    let (args, warnings) = Args::parse(std::env::args().skip(1));
    for warning in warnings {
        eprintln!("{warning}");
    }
    if args.version {
        println!("{APP_NAME} {}", env!("CARGO_PKG_VERSION"));
        return;
    }

    let app = tauri::Builder::default()
        // First, so a second launch hands over and exits before anything else starts.
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            // Runs in the first instance when another one starts: open the island.
            let handle = app.clone();
            let _ = app.run_on_main_thread(move || windows_ui::open_main(&handle));
        }))
        // Start at login: a Launch Agent on macOS, the Run key on Windows, an XDG
        // autostart entry on Linux. Off until the user ticks it in the tray menu.
        .plugin(
            tauri_plugin_autostart::Builder::new()
                .app_name(APP_NAME)
                .build(),
        )
        .plugin(tauri_plugin_notification::init())
        .invoke_handler(tauri::generate_handler![
            commands::get_state,
            commands::set_settings,
            commands::device_details,
            commands::set_device_muted,
            commands::refresh_now,
            commands::island_resize,
            commands::island_expand,
            commands::island_collapse,
            commands::island_shrunk,
            commands::island_pill_width,
            commands::get_alert,
            commands::snooze,
            commands::dismiss_alert,
        ])
        .setup(move |app| setup(app, &args))
        .build(tauri::generate_context!())
        .expect("error while building the Tauri application");

    app.run(on_run_event);
}

fn setup(app: &mut App, args: &Args) -> Result<(), Box<dyn std::error::Error>> {
    // Run as an accessory app on macOS: no Dock icon, no app menu.
    #[cfg(target_os = "macos")]
    app.set_activation_policy(tauri::ActivationPolicy::Accessory);

    let settings_path = match app.path().app_config_dir() {
        Ok(dir) => Some(settings::path_in(&dir)),
        Err(e) => {
            eprintln!("settings: no config folder ({e}); settings won't be saved");
            None
        }
    };
    let settings = settings_path
        .as_deref()
        .map(settings::load)
        .unwrap_or_default();

    let (sources, monitor, mut interval): (Sources, Monitor, Option<Duration>) = if args.demo {
        (
            Sources::demo(),
            Monitor::new(ScaledClock::new(DEMO_TIME_FACTOR)),
            Some(service::DEMO_INTERVAL),
        )
    } else {
        (backends::platform(), Monitor::new(SystemClock), None)
    };
    if let Some(secs) = args.interval {
        interval = Some(Duration::from_secs(secs.into()));
    }

    let mut state = State::new(settings, settings_path, monitor);
    state.interval_override = interval;
    state.demo = args.demo;
    state.sources = sources.kinds().collect();
    let (app_state, refresh_rx) = AppState::new(state);
    app.manage(app_state);

    if let Err(e) = tray::create(app.handle()) {
        eprintln!(
            "tray: cannot create the tray icon ({e}); opening a window instead, and quitting \
             when it closes. On Linux, install libayatana-appindicator3 (or libappindicator3)."
        );
        NO_TRAY.store(true, Ordering::Relaxed);
        windows_ui::open_main(app.handle());
    }
    service::start(app.handle().clone(), Arc::new(sources), refresh_rx);
    Ok(())
}

fn on_run_event(_app: &AppHandle, event: RunEvent) {
    // `code == None` means the last window was closed (a user-initiated close):
    // keep running in the tray. An explicit `app.exit(n)` (tray → Quit) has `Some(n)`.
    // Without a tray, closing the window is the only way to quit, so let it.
    if let RunEvent::ExitRequested {
        code: None, api, ..
    } = event
        && !no_tray()
    {
        api.prevent_exit();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(args: &[&str]) -> (Args, Vec<String>) {
        Args::parse(args.iter().map(|s| (*s).to_owned()))
    }

    #[test]
    fn no_arguments_give_defaults() {
        assert_eq!(parse(&[]), (Args::default(), vec![]));
    }

    #[test]
    fn parses_all_flags() {
        let (args, warnings) = parse(&["--demo", "--interval", "45", "--version"]);
        assert!(warnings.is_empty());
        assert_eq!(
            args,
            Args {
                demo: true,
                interval: Some(45),
                version: true,
            }
        );
    }

    #[test]
    fn accepts_inline_interval() {
        assert_eq!(parse(&["--interval=5"]).0.interval, Some(5));
    }

    #[test]
    fn bad_interval_is_ignored_with_a_warning() {
        let cases: [&[&str]; 4] = [
            &["--interval"],
            &["--interval", "abc"],
            &["--interval", "0"],
            &["--interval=99999"],
        ];
        for bad in cases {
            let (args, warnings) = parse(bad);
            assert_eq!(args.interval, None, "{bad:?}");
            assert_eq!(warnings.len(), 1, "{bad:?}");
        }
    }

    #[test]
    fn unknown_arguments_are_ignored_with_a_warning() {
        let (args, warnings) = parse(&["-psn_0_12345", "--demo"]);
        assert!(args.demo);
        assert_eq!(warnings, ["ignoring unknown argument \"-psn_0_12345\""]);
    }
}
