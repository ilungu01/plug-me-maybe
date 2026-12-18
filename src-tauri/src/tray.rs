//! Tray icon, tooltip and menu.
//!
//! [`TrayModel::from_state`] turns the app state into what the tray should show
//! (pure, unit-tested). [`refresh`] applies only the parts that changed: the icon
//! is redrawn only when its bucketed level or color changes, and the menu is
//! rebuilt only when its text changes.
//!
//! All tray calls run on the main thread (see [`refresh`]), so they never wait on
//! it from a background thread while holding a lock.

use std::sync::{Mutex, PoisonError};

use tauri::image::Image;
use tauri::menu::{CheckMenuItem, IsMenuItem, Menu, MenuEvent, MenuItem, PredefinedMenuItem};
use tauri::tray::TrayIconBuilder;
use tauri::{AppHandle, Manager, Wry};

use crate::model::{DeviceView, Thresholds};
use crate::service::{AppState, State};
use crate::tray_icon_render::{IconCache, IconKey, SIZE};

/// Id of the single tray icon.
pub const TRAY_ID: &str = "main";

const MENU_REFRESH: &str = "refresh";
const MENU_PAUSE: &str = "pause";
const MENU_QUIT: &str = "quit";
/// Prefix of the (disabled) per-device menu entries.
const MENU_DEVICE_PREFIX: &str = "device:";

/// How long *Pause alerts* lasts, in monitor seconds.
pub const PAUSE_SECS: f64 = 3600.0;

/// Windows truncates tray tooltips at 127 characters.
const TOOLTIP_MAX_CHARS: usize = 127;

/// Everything the tray shows.
#[derive(Debug, Clone, PartialEq)]
pub struct TrayModel {
    pub icon: IconKey,
    pub tooltip: String,
    pub menu: MenuModel,
}

#[derive(Debug, Clone, PartialEq)]
pub struct MenuModel {
    /// One disabled line per device, or a single status line.
    pub lines: Vec<String>,
    pub paused: bool,
}

impl TrayModel {
    /// Before the first read.
    pub fn starting() -> Self {
        Self::build(
            &[],
            None,
            false,
            false,
            Thresholds {
                low: 0,
                critical: 0,
            },
        )
    }

    pub fn from_state(state: &State) -> Self {
        Self::build(
            &state.devices,
            state.error.as_deref(),
            state.has_read,
            state.monitor.paused_until().is_some(),
            state.settings.thresholds(),
        )
    }

    fn build(
        devices: &[DeviceView],
        error: Option<&str>,
        has_read: bool,
        paused: bool,
        th: Thresholds,
    ) -> Self {
        let lines: Vec<String> = if let Some(error) = error {
            vec![error.to_owned()]
        } else if !has_read {
            vec!["Checking devices…".to_owned()]
        } else if devices.is_empty() {
            vec!["No devices are reporting a battery level".to_owned()]
        } else {
            devices.iter().map(device_line).collect()
        };

        let lowest = devices.iter().filter_map(|d| d.effective).min();
        let icon = if error.is_some() {
            IconKey::UNKNOWN
        } else {
            IconKey::new(lowest, th)
        };

        let mut tooltip_lines = vec![crate::APP_NAME.to_owned()];
        if paused {
            tooltip_lines.push("Alerts paused".to_owned());
        }
        tooltip_lines.extend(lines.iter().cloned());

        Self {
            icon,
            tooltip: truncate_lines(&tooltip_lines, TOOLTIP_MAX_CHARS),
            menu: MenuModel { lines, paused },
        }
    }
}

/// "Mouse — 18 %", or "Speaker — no battery level".
fn device_line(view: &DeviceView) -> String {
    match view.effective {
        Some(level) => format!("{} — {level} %", view.device.name),
        None => format!("{} — no battery level", view.device.name),
    }
}

/// Joins lines with `\n`, dropping whole lines from the end (marked with "…") so the
/// result fits in `max` characters.
fn truncate_lines(lines: &[String], max: usize) -> String {
    let mut out = String::new();
    for (i, line) in lines.iter().enumerate() {
        let candidate = if i == 0 {
            line.clone()
        } else {
            format!("{out}\n{line}")
        };
        if candidate.chars().count() > max {
            let kept = if out.is_empty() { line } else { &out };
            if !out.is_empty() && out.chars().count() + 2 <= max {
                return out + "\n…";
            }
            return kept.chars().take(max.saturating_sub(1)).collect::<String>() + "…";
        }
        out = candidate;
    }
    out
}

/// What the tray currently shows, so [`refresh`] can skip unchanged parts.
#[derive(Default)]
struct TrayCache {
    shown: Option<TrayModel>,
    icons: IconCache,
}

fn icon_image(cache: &mut TrayCache, key: IconKey) -> Image<'static> {
    Image::new_owned(cache.icons.get(key).to_vec(), SIZE, SIZE)
}

pub fn create(app: &AppHandle) -> tauri::Result<()> {
    let model = TrayModel::starting();
    let mut cache = TrayCache::default();

    TrayIconBuilder::with_id(TRAY_ID)
        // Coloured, not a template image (the default), so macOS keeps the colours.
        .icon(icon_image(&mut cache, model.icon))
        .tooltip(&model.tooltip)
        .menu(&build_menu(app, &model.menu)?)
        .show_menu_on_left_click(false)
        .on_menu_event(on_menu_event)
        .build(app)?;

    cache.shown = Some(model);
    app.manage(Mutex::new(cache));
    Ok(())
}

/// Brings the tray in line with the app state. Safe to call from any thread: the
/// work runs on the main thread (inline when already on it).
pub fn refresh(app: &AppHandle) {
    let handle = app.clone();
    if let Err(e) = app.run_on_main_thread(move || apply(&handle)) {
        eprintln!("tray: cannot schedule update: {e}");
    }
}

fn apply(app: &AppHandle) {
    let model = TrayModel::from_state(&app.state::<AppState>().lock());
    let Some(tray) = app.tray_by_id(TRAY_ID) else {
        return;
    };
    let cache_state = app.state::<Mutex<TrayCache>>();
    let mut cache = cache_state.lock().unwrap_or_else(PoisonError::into_inner);
    let shown = cache.shown.take();

    if shown.as_ref().map(|s| s.icon) != Some(model.icon) {
        let image = icon_image(&mut cache, model.icon);
        report(tray.set_icon(Some(image)), "icon");
    }
    if shown.as_ref().map(|s| &s.tooltip) != Some(&model.tooltip) {
        report(tray.set_tooltip(Some(&model.tooltip)), "tooltip");
    }
    if shown.as_ref().map(|s| &s.menu) != Some(&model.menu) {
        report(
            build_menu(app, &model.menu).and_then(|menu| tray.set_menu(Some(menu))),
            "menu",
        );
    }
    cache.shown = Some(model);
}

fn report(result: tauri::Result<()>, what: &str) {
    if let Err(e) = result {
        eprintln!("tray: cannot update the {what}: {e}");
    }
}

fn build_menu(app: &AppHandle, model: &MenuModel) -> tauri::Result<Menu<Wry>> {
    let mut items: Vec<Box<dyn IsMenuItem<Wry>>> = Vec::new();
    for (i, line) in model.lines.iter().enumerate() {
        let id = format!("{MENU_DEVICE_PREFIX}{i}");
        items.push(Box::new(MenuItem::with_id(
            app,
            id,
            line,
            false,
            None::<&str>,
        )?));
    }
    items.push(Box::new(PredefinedMenuItem::separator(app)?));
    items.push(Box::new(MenuItem::with_id(
        app,
        MENU_REFRESH,
        "Refresh now",
        true,
        None::<&str>,
    )?));
    items.push(Box::new(CheckMenuItem::with_id(
        app,
        MENU_PAUSE,
        "Pause alerts for 1 h",
        true,
        model.paused,
        None::<&str>,
    )?));
    items.push(Box::new(PredefinedMenuItem::separator(app)?));
    items.push(Box::new(MenuItem::with_id(
        app,
        MENU_QUIT,
        "Quit",
        true,
        None::<&str>,
    )?));

    let refs: Vec<&dyn IsMenuItem<Wry>> = items.iter().map(|item| item.as_ref()).collect();
    Menu::with_items(app, &refs)
}

fn on_menu_event(app: &AppHandle, event: MenuEvent) {
    match event.id().as_ref() {
        MENU_REFRESH => app.state::<AppState>().request_refresh(),
        MENU_PAUSE => {
            {
                let state = app.state::<AppState>();
                let mut state = state.lock();
                if state.monitor.paused_until().is_some() {
                    state.monitor.resume_all();
                } else {
                    state.monitor.pause_all(PAUSE_SECS);
                }
            }
            refresh(app);
        }
        MENU_QUIT => app.exit(0),
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Device;
    use crate::tray_icon_render::IconColor;

    const TH: Thresholds = Thresholds {
        low: 20,
        critical: 10,
    };

    fn view(name: &str, battery: Option<u8>) -> DeviceView {
        DeviceView::new(Device::new(name, name, battery, "test"), TH, None)
    }

    #[test]
    fn lists_devices_in_menu_and_tooltip() {
        let devices = [
            view("Mouse", Some(18)),
            view("Keyboard", Some(72)),
            view("Speaker", None),
        ];
        let model = TrayModel::build(&devices, None, true, false, TH);
        assert_eq!(
            model.menu.lines,
            [
                "Mouse — 18 %",
                "Keyboard — 72 %",
                "Speaker — no battery level"
            ]
        );
        assert_eq!(
            model.tooltip,
            "Plug Me Maybe\nMouse — 18 %\nKeyboard — 72 %\nSpeaker — no battery level"
        );
        assert_eq!(
            model.icon,
            IconKey {
                fill: 20,
                color: IconColor::Low
            }
        );
    }

    #[test]
    fn status_lines_before_first_read_and_without_devices() {
        let starting = TrayModel::starting();
        assert_eq!(starting.menu.lines, ["Checking devices…"]);
        assert_eq!(starting.icon, IconKey::UNKNOWN);

        let empty = TrayModel::build(&[], None, true, false, TH);
        assert_eq!(
            empty.menu.lines,
            ["No devices are reporting a battery level"]
        );
        assert_eq!(empty.icon, IconKey::UNKNOWN);
    }

    #[test]
    fn error_replaces_devices_and_greys_the_icon() {
        let model = TrayModel::build(
            &[view("Mouse", Some(5))],
            Some("Bluetooth service not available"),
            true,
            false,
            TH,
        );
        assert_eq!(model.menu.lines, ["Bluetooth service not available"]);
        assert_eq!(model.icon, IconKey::UNKNOWN);
        assert!(model.tooltip.ends_with("Bluetooth service not available"));
    }

    #[test]
    fn icon_uses_the_lowest_known_level() {
        let devices = [
            view("Speaker", None),
            view("Kb", Some(70)),
            view("Mouse", Some(8)),
        ];
        let model = TrayModel::build(&devices, None, true, false, TH);
        assert_eq!(
            model.icon,
            IconKey {
                fill: 10,
                color: IconColor::Critical
            }
        );
    }

    #[test]
    fn paused_state_shows_in_tooltip_and_menu() {
        let model = TrayModel::build(&[view("Mouse", Some(50))], None, true, true, TH);
        assert!(model.menu.paused);
        assert_eq!(model.tooltip, "Plug Me Maybe\nAlerts paused\nMouse — 50 %");
    }

    #[test]
    fn unchanged_state_gives_an_equal_model() {
        let a = TrayModel::build(&[view("Mouse", Some(50))], None, true, false, TH);
        let b = TrayModel::build(&[view("Mouse", Some(50))], None, true, false, TH);
        assert_eq!(a, b);
    }

    #[test]
    fn long_tooltips_are_truncated_at_line_boundaries() {
        let lines: Vec<String> = (0..20)
            .map(|i| format!("Device number {i} — 50 %"))
            .collect();
        let text = truncate_lines(&lines, TOOLTIP_MAX_CHARS);
        assert!(
            text.chars().count() <= TOOLTIP_MAX_CHARS,
            "{}",
            text.chars().count()
        );
        assert!(text.ends_with("\n…"));
        assert!(text.starts_with("Device number 0 — 50 %\n"));
    }

    #[test]
    fn a_single_overlong_line_is_cut() {
        let text = truncate_lines(&["x".repeat(200)], 10);
        assert_eq!(text.chars().count(), 10);
        assert!(text.ends_with('…'));
    }

    #[test]
    fn short_text_is_untouched() {
        let lines = ["a".to_owned(), "b".to_owned()];
        assert_eq!(truncate_lines(&lines, 127), "a\nb");
    }
}
