//! Tray icon, tooltip and menu.
//!
//! [`TrayModel::from_state`] turns the app state into what the tray should show
//! (pure, unit-tested). [`refresh`] applies only the parts that changed: the icon
//! is redrawn only when its bucketed level or color changes.
//!
//! The menu is built once and then edited in place (item text, checkbox, inserting
//! or removing device lines). Replacing it would close it while the user has it
//! open: on macOS, dropping the old menu cancels its tracking.
//!
//! All tray calls run on the main thread (see [`refresh`]), so they never wait on
//! it from a background thread while holding a lock.

use std::sync::{Mutex, PoisonError};

use tauri::image::Image;
use tauri::menu::{CheckMenuItem, IsMenuItem, Menu, MenuEvent, MenuItem, PredefinedMenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Manager, Wry};
use tauri_plugin_autostart::{AutoLaunchManager, ManagerExt};

use crate::backends::Problem;
use crate::model::{DeviceView, Thresholds};
use crate::service::{AppState, State};
use crate::tray_icon_render::{IconCache, IconKey, SIZE};
use crate::{commands, windows_ui};

/// Id of the single tray icon.
pub const TRAY_ID: &str = "main";

const MENU_OPEN: &str = "open";
const MENU_REFRESH: &str = "refresh";
const MENU_PAUSE: &str = "pause";
const MENU_AUTOSTART: &str = "autostart";
const MENU_QUIT: &str = "quit";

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
    /// One disabled line per device and one per problem, or a single status line.
    pub lines: Vec<String>,
    pub paused: bool,
}

impl TrayModel {
    /// Before the first read.
    pub fn starting() -> Self {
        Self::build(
            &[],
            &[],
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
            &state.problems,
            state.has_read,
            state.monitor.paused_until().is_some(),
            state.settings.thresholds(),
        )
    }

    fn build(
        devices: &[DeviceView],
        problems: &[Problem],
        has_read: bool,
        paused: bool,
        th: Thresholds,
    ) -> Self {
        let lines: Vec<String> = if !has_read {
            vec!["Checking devices…".to_owned()]
        } else if devices.is_empty() && problems.is_empty() {
            vec!["No devices found".to_owned()]
        } else {
            // A failing source doesn't hide the devices of the others.
            devices
                .iter()
                .map(device_line)
                .chain(problems.iter().map(|p| p.message.clone()))
                .collect()
        };

        let lowest = devices.iter().filter_map(|d| d.effective).min();
        let icon = IconKey::new(lowest, th);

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

/// "Mouse — 18 %", "MX Keys — Low" for a level reported as a word, or just the name.
fn device_line(view: &DeviceView) -> String {
    let name = &view.device.name;
    match (view.device.coarse, view.effective) {
        (Some(coarse), _) => format!("{name} — {}", coarse.word()),
        (None, Some(level)) => format!("{name} — {level} %"),
        (None, None) => name.clone(),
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
    menu: Option<MenuHandles>,
}

/// The live menu and the items [`refresh`] edits.
struct MenuHandles {
    menu: Menu<Wry>,
    /// The disabled device or status lines at the top, in order, with the text each
    /// one currently shows. Updated only after an edit succeeded, so it always
    /// matches the real menu.
    lines: Vec<(MenuItem<Wry>, String)>,
    pause: CheckMenuItem<Wry>,
    autostart: CheckMenuItem<Wry>,
}

/// One in-place edit of the menu's lines.
#[derive(Debug, Clone, PartialEq, Eq)]
enum LineOp {
    SetText(usize, String),
    Insert(usize, String),
    Remove(usize),
}

/// The edits that turn the `old` lines into the `new` ones: rename the lines both
/// have, then append or drop the rest (removing from the end so indices stay valid).
fn line_ops(old: &[String], new: &[String]) -> Vec<LineOp> {
    let mut ops: Vec<LineOp> = old
        .iter()
        .zip(new)
        .enumerate()
        .filter(|(_, (a, b))| a != b)
        .map(|(i, (_, b))| LineOp::SetText(i, b.clone()))
        .collect();
    ops.extend(
        new.iter()
            .enumerate()
            .skip(old.len())
            .map(|(i, line)| LineOp::Insert(i, line.clone())),
    );
    ops.extend((new.len()..old.len()).rev().map(LineOp::Remove));
    ops
}

fn icon_image(cache: &mut TrayCache, key: IconKey) -> Image<'static> {
    Image::new_owned(cache.icons.get(key).to_vec(), SIZE, SIZE)
}

pub fn create(app: &AppHandle) -> tauri::Result<()> {
    let model = TrayModel::starting();
    let mut cache = TrayCache::default();
    let handles = build_menu(app, &model.menu, autostart_enabled(app))?;

    TrayIconBuilder::with_id(TRAY_ID)
        // Coloured, not a template image (the default), so macOS keeps the colours.
        .icon(icon_image(&mut cache, model.icon))
        .tooltip(&model.tooltip)
        .menu(&handles.menu)
        .show_menu_on_left_click(false)
        .on_menu_event(on_menu_event)
        // Left-click opens or closes the island. Linux tray hosts don't report clicks,
        // so the menu has *Open window* too.
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                position,
                ..
            } = event
            {
                windows_ui::toggle_island(tray.app_handle(), position);
            }
        })
        .build(app)?;

    cache.shown = Some(model);
    cache.menu = Some(handles);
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
    // Read every time, so the checkbox also follows changes made in the OS settings.
    let autostart = autostart_enabled(app);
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
    // Compares against what the menu really shows, so it issues no calls when nothing
    // changed and repairs itself after a failed edit.
    if let Some(handles) = cache.menu.as_mut() {
        report(update_menu(app, handles, &model.menu, autostart), "menu");
    }
    cache.shown = Some(model);
}

fn update_menu(
    app: &AppHandle,
    handles: &mut MenuHandles,
    new: &MenuModel,
    autostart: bool,
) -> tauri::Result<()> {
    let current: Vec<String> = handles.lines.iter().map(|(_, text)| text.clone()).collect();
    for op in line_ops(&current, &new.lines) {
        match op {
            LineOp::SetText(i, text) => {
                handles.lines[i].0.set_text(&text)?;
                handles.lines[i].1 = text;
            }
            LineOp::Insert(i, text) => {
                let item = MenuItem::new(app, &text, false, None::<&str>)?;
                handles.menu.insert(&item, i)?;
                handles.lines.insert(i, (item, text));
            }
            LineOp::Remove(i) => {
                handles.menu.remove(&handles.lines[i].0)?;
                handles.lines.remove(i);
            }
        }
    }
    // A click toggles a checkbox by itself; make sure each matches the real state.
    if handles.pause.is_checked()? != new.paused {
        handles.pause.set_checked(new.paused)?;
    }
    if handles.autostart.is_checked()? != autostart {
        handles.autostart.set_checked(autostart)?;
    }
    Ok(())
}

/// Whether the app is registered to start at login. A file or registry check, cheap
/// enough for every tray update.
fn autostart_enabled(app: &AppHandle) -> bool {
    app.try_state::<AutoLaunchManager>()
        .is_some_and(|manager| manager.is_enabled().unwrap_or(false))
}

/// Turns start-at-login on or off. The checkbox is then re-synced from the real
/// state, so a failure shows as the box flipping back.
fn toggle_autostart(app: &AppHandle) {
    let manager = app.autolaunch();
    let result = if autostart_enabled(app) {
        manager.disable()
    } else {
        manager.enable()
    };
    if let Err(e) = result {
        eprintln!("autostart: cannot change it: {e}");
    }
    refresh(app);
}

fn report(result: tauri::Result<()>, what: &str) {
    if let Err(e) = result {
        eprintln!("tray: cannot update the {what}: {e}");
    }
}

fn build_menu(app: &AppHandle, model: &MenuModel, autostart: bool) -> tauri::Result<MenuHandles> {
    let lines = model
        .lines
        .iter()
        .map(|line| Ok((MenuItem::new(app, line, false, None::<&str>)?, line.clone())))
        .collect::<tauri::Result<Vec<_>>>()?;
    let pause = CheckMenuItem::with_id(
        app,
        MENU_PAUSE,
        "Pause alerts for 1 h",
        true,
        model.paused,
        None::<&str>,
    )?;
    let autostart = CheckMenuItem::with_id(
        app,
        MENU_AUTOSTART,
        "Start at login",
        true,
        autostart,
        None::<&str>,
    )?;

    let mut items: Vec<Box<dyn IsMenuItem<Wry>>> = Vec::new();
    for (item, _) in &lines {
        items.push(Box::new(item.clone()));
    }
    items.push(Box::new(PredefinedMenuItem::separator(app)?));
    items.push(Box::new(MenuItem::with_id(
        app,
        MENU_OPEN,
        "Open window",
        true,
        None::<&str>,
    )?));
    items.push(Box::new(MenuItem::with_id(
        app,
        MENU_REFRESH,
        "Refresh now",
        true,
        None::<&str>,
    )?));
    items.push(Box::new(pause.clone()));
    items.push(Box::new(autostart.clone()));
    items.push(Box::new(PredefinedMenuItem::separator(app)?));
    items.push(Box::new(MenuItem::with_id(
        app,
        MENU_QUIT,
        "Quit",
        true,
        None::<&str>,
    )?));

    let refs: Vec<&dyn IsMenuItem<Wry>> = items.iter().map(|item| item.as_ref()).collect();
    Ok(MenuHandles {
        menu: Menu::with_items(app, &refs)?,
        lines,
        pause,
        autostart,
    })
}

fn on_menu_event(app: &AppHandle, event: MenuEvent) {
    match event.id().as_ref() {
        MENU_OPEN => windows_ui::open_main(app),
        MENU_REFRESH => app.state::<AppState>().request_user_refresh(),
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
            commands::emit_devices_updated(app);
        }
        MENU_AUTOSTART => toggle_autostart(app),
        MENU_QUIT => app.exit(0),
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backends::SourceKind;
    use crate::model::{Coarse, Device};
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
        let model = TrayModel::build(&devices, &[], true, false, TH);
        assert_eq!(
            model.menu.lines,
            ["Mouse — 18 %", "Keyboard — 72 %", "Speaker"]
        );
        assert_eq!(
            model.tooltip,
            "Plug Me Maybe\nMouse — 18 %\nKeyboard — 72 %\nSpeaker"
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

        let empty = TrayModel::build(&[], &[], true, false, TH);
        assert_eq!(empty.menu.lines, ["No devices found"]);
        assert_eq!(empty.icon, IconKey::UNKNOWN);
    }

    fn problem(message: &str) -> Problem {
        Problem {
            source: SourceKind::Bluetooth,
            message: message.into(),
        }
    }

    #[test]
    fn problems_follow_the_devices() {
        let model = TrayModel::build(
            &[view("Mouse", Some(5))],
            &[problem("Bluetooth service not available")],
            true,
            false,
            TH,
        );
        assert_eq!(
            model.menu.lines,
            ["Mouse — 5 %", "Bluetooth service not available"]
        );
        assert_eq!(
            model.icon,
            IconKey {
                fill: 5,
                color: IconColor::Critical
            }
        );
        assert!(model.tooltip.ends_with("Bluetooth service not available"));
    }

    #[test]
    fn a_failure_without_devices_greys_the_icon() {
        let model = TrayModel::build(&[], &[problem("Bluetooth is off")], true, false, TH);
        assert_eq!(model.menu.lines, ["Bluetooth is off"]);
        assert_eq!(model.icon, IconKey::UNKNOWN);
    }

    #[test]
    fn a_coarse_level_shows_its_word() {
        let device = Device::new("k", "MX Keys", None, "test")
            .coarse(Coarse::Low)
            .resolve_coarse(TH);
        let model = TrayModel::build(&[DeviceView::new(device, TH, None)], &[], true, false, TH);
        assert_eq!(model.menu.lines, ["MX Keys — Low"]);
    }

    #[test]
    fn icon_uses_the_lowest_known_level() {
        let devices = [
            view("Speaker", None),
            view("Kb", Some(70)),
            view("Mouse", Some(8)),
        ];
        let model = TrayModel::build(&devices, &[], true, false, TH);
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
        let model = TrayModel::build(&[view("Mouse", Some(50))], &[], true, true, TH);
        assert!(model.menu.paused);
        assert_eq!(model.tooltip, "Plug Me Maybe\nAlerts paused\nMouse — 50 %");
    }

    #[test]
    fn unchanged_state_gives_an_equal_model() {
        let a = TrayModel::build(&[view("Mouse", Some(50))], &[], true, false, TH);
        let b = TrayModel::build(&[view("Mouse", Some(50))], &[], true, false, TH);
        assert_eq!(a, b);
    }

    fn lines(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| (*s).to_owned()).collect()
    }

    #[test]
    fn level_changes_only_rename_lines() {
        let old = lines(&["Mouse — 10 %", "Keyboard — 72 %"]);
        let new = lines(&["Mouse — 9 %", "Keyboard — 72 %"]);
        assert_eq!(
            line_ops(&old, &new),
            [LineOp::SetText(0, "Mouse — 9 %".into())]
        );
    }

    #[test]
    fn identical_lines_need_no_edits() {
        let same = lines(&["Mouse — 10 %"]);
        assert!(line_ops(&same, &same).is_empty());
    }

    #[test]
    fn new_devices_are_inserted_after_existing_lines() {
        let old = lines(&["Checking devices…"]);
        let new = lines(&["Mouse — 18 %", "Keyboard — 72 %", "Earbuds — 22 %"]);
        assert_eq!(
            line_ops(&old, &new),
            [
                LineOp::SetText(0, "Mouse — 18 %".into()),
                LineOp::Insert(1, "Keyboard — 72 %".into()),
                LineOp::Insert(2, "Earbuds — 22 %".into()),
            ]
        );
    }

    #[test]
    fn gone_devices_are_removed_from_the_end() {
        let old = lines(&["A — 1 %", "B — 2 %", "C — 3 %"]);
        let new = lines(&["Bluetooth service not available"]);
        assert_eq!(
            line_ops(&old, &new),
            [
                LineOp::SetText(0, "Bluetooth service not available".into()),
                LineOp::Remove(2),
                LineOp::Remove(1),
            ]
        );
    }

    #[test]
    fn applying_line_ops_yields_the_new_lines() {
        let cases = [
            (lines(&["a", "b", "c"]), lines(&["x"])),
            (lines(&["a"]), lines(&["a", "b", "c"])),
            (lines(&["a", "b"]), lines(&["b", "a"])),
            (lines(&[]), lines(&["a"])),
        ];
        for (old, new) in cases {
            let mut current = old.clone();
            for op in line_ops(&old, &new) {
                match op {
                    LineOp::SetText(i, t) => current[i] = t,
                    LineOp::Insert(i, t) => current.insert(i, t),
                    LineOp::Remove(i) => {
                        current.remove(i);
                    }
                }
            }
            assert_eq!(current, new);
        }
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
