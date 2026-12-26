//! Tray icon, tooltip and menu.
//!
//! [`TrayModel::from_state`] turns the app state into what the tray should show
//! (pure, unit-tested). [`refresh`] applies only the parts that changed: the icon is
//! redrawn only when its state or size changes. On Linux each new icon is a PNG written
//! to a temp folder, so it changes with the state and is never animated.
//!
//! The menu is built once and then edited in place (item text, checkbox, inserting
//! or removing lines). Replacing it would close it while the user has it open: on
//! macOS, dropping the old menu cancels its tracking.
//!
//! All tray calls run on the main thread (see [`refresh`]), so they never wait on
//! it from a background thread while holding a lock.

use std::sync::{Mutex, PoisonError};

use tauri::image::Image;
use tauri::menu::{CheckMenuItem, IsMenuItem, Menu, MenuEvent, MenuItem, PredefinedMenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Manager, Wry};
use tauri_plugin_autostart::{AutoLaunchManager, ManagerExt};

use crate::backends::{Problem, SourceKind};
use crate::model::{self, Charge, DeviceView, Level, Transport};
use crate::service::{AppState, State};
use crate::tray_icon_render::{self, IconCache, IconKey, IconMode, IconState};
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

/// Windows keeps 128 UTF-16 units of a tray tooltip, its closing NUL included.
const TOOLTIP_MAX_UNITS: usize = 127;
/// Device lines before "…and N more"; low and critical devices don't count against it.
const MAX_DEVICE_LINES: usize = 8;
/// Device names are cut to this many characters.
const NAME_MAX_CHARS: usize = 40;
/// Problems are cut to this many characters: they can carry an OS error.
const PROBLEM_MAX_CHARS: usize = 80;
/// What a device behind a receiver starts with, under the receiver's line.
const CHILD_PREFIX: &str = "   ↳ ";

/// Everything the tray shows.
#[derive(Debug, Clone, PartialEq)]
pub struct TrayModel {
    pub icon: IconState,
    pub tooltip: String,
    pub menu: MenuModel,
}

#[derive(Debug, Clone, PartialEq)]
pub struct MenuModel {
    /// The disabled lines at the top: the summary, the devices and the problems, already
    /// escaped for the menu.
    pub lines: Vec<String>,
    pub paused: bool,
}

impl TrayModel {
    /// Before the first read.
    pub fn starting() -> Self {
        Self::build(&[], &[], &[], false, false)
    }

    pub fn from_state(state: &State) -> Self {
        Self::build(
            &state.devices,
            &state.problems,
            &state.sources,
            state.has_read,
            state.monitor.paused_until().is_some(),
        )
    }

    /// `devices` are in display order ([`model::sort_for_display`]).
    fn build(
        devices: &[DeviceView],
        problems: &[Problem],
        sources: &[SourceKind],
        has_read: bool,
        paused: bool,
    ) -> Self {
        let summary = summary(devices, problems, has_read);

        let mut lines = vec![escape_mnemonics(&summary)];
        let (shown, hidden) = capped(&model::groups_across_sections(devices));
        lines.extend(shown.into_iter().map(device_line));
        if hidden > 0 {
            lines.push(format!("…and {hidden} more"));
        }
        // A failing source doesn't hide the devices of the others.
        lines.extend(
            problems
                .iter()
                .map(|p| escape_mnemonics(&clean(&p.message, PROBLEM_MAX_CHARS))),
        );

        Self {
            icon: icon_state(devices, problems, sources, has_read),
            tooltip: tooltip(&summary, most_urgent(devices), paused),
            menu: MenuModel { lines, paused },
        }
    }
}

/// "2 USB · 3 Bluetooth devices", counted by the section a device is listed in, or
/// what is going on instead.
fn summary(devices: &[DeviceView], problems: &[Problem], has_read: bool) -> String {
    if !has_read {
        return "Checking devices…".to_owned();
    }
    if devices.is_empty() {
        let text = if problems.is_empty() {
            "No devices connected"
        } else {
            "Couldn’t read devices"
        };
        return text.to_owned();
    }
    let (mut usb, mut bluetooth) = (0, 0);
    // A device behind a receiver is listed in its receiver's section.
    for group in devices.chunk_by(|_, next| next.depth > 0) {
        match group[0].device.transport {
            Transport::Usb => usb += group.len(),
            Transport::Bluetooth => bluetooth += group.len(),
        }
    }
    let mut counts = Vec::new();
    if usb > 0 {
        counts.push(format!("{usb} USB"));
    }
    if bluetooth > 0 {
        counts.push(format!("{bluetooth} Bluetooth"));
    }
    // The noun goes with the count next to it.
    let last = if bluetooth > 0 { bluetooth } else { usb };
    let noun = if last == 1 { "device" } else { "devices" };
    format!("{} {noun}", counts.join(" · "))
}

/// The devices the menu lists, in order, and how many it leaves out: at most
/// [`MAX_DEVICE_LINES`], but a low or critical device is always listed, and so is its
/// receiver. The cap applies to the rest.
fn capped<'a>(groups: &[&'a [DeviceView]]) -> (Vec<&'a DeviceView>, usize) {
    let urgent = |v: &DeviceView| matches!(v.level, Some(Level::Low | Level::Critical));
    let lines: Vec<(&DeviceView, bool)> = groups
        .iter()
        .flat_map(|group| {
            let any = group.iter().any(urgent);
            // A group starts with its receiver (or is a lone device).
            group
                .iter()
                .enumerate()
                .map(move |(i, view)| (view, urgent(view) || (i == 0 && any)))
        })
        .collect();
    let kept = lines.iter().filter(|(_, keep)| *keep).count();
    let mut room = MAX_DEVICE_LINES.saturating_sub(kept);
    let mut shown = Vec::new();
    for &(view, keep) in &lines {
        if keep {
            shown.push(view);
        } else if room > 0 {
            room -= 1;
            shown.push(view);
        }
    }
    let hidden = lines.len() - shown.len();
    (shown, hidden)
}

/// "Travel Mouse (mouse) — 18 %"; "   ↳ MX Keys (keyboard) — Low" behind a receiver,
/// with a level reported as a word; no "— …" without a level. Escaped for the menu.
fn device_line(view: &DeviceView) -> String {
    let mut line = String::new();
    if view.depth > 0 {
        line.push_str(CHILD_PREFIX);
    }
    line.push_str(&escape_mnemonics(&clean(&view.device.name, NAME_MAX_CHARS)));
    let kinds = view.device.kinds_text();
    if !kinds.is_empty() {
        line.push_str(&format!(" ({kinds})"));
    }
    let level = match (view.device.coarse, view.effective) {
        (Some(coarse), _) => Some(coarse.word().to_owned()),
        (None, Some(level)) => Some(format!("{level} %")),
        (None, None) => None,
    };
    let charge = match view.charge {
        Some(Charge::Charging) => Some("charging"),
        Some(Charge::Full) => Some("charged"),
        Some(Charge::NotCharging) | None => None,
    };
    let reading: Vec<&str> = [level.as_deref(), charge].into_iter().flatten().collect();
    if !reading.is_empty() {
        line.push_str(&format!(" — {}", reading.join(", ")));
    }
    line
}

/// The low or critical device with the lowest battery that needs a warning (not
/// charging, not muted); the first one on a tie, as in the island's summary.
fn most_urgent(devices: &[DeviceView]) -> Option<&DeviceView> {
    devices
        .iter()
        .filter(|v| v.needs_warning())
        .min_by_key(|v| v.effective)
}

/// The app's name, the summary, the most urgent battery and whether alerts are paused,
/// in at most [`TOOLTIP_MAX_UNITS`]. The device's name gets the room the rest leaves.
fn tooltip(summary: &str, urgent: Option<&DeviceView>, paused: bool) -> String {
    const PAUSED: &str = "Alerts paused";
    let units = |s: &str| s.encode_utf16().count();
    let mut lines = vec![crate::APP_NAME.to_owned(), summary.to_owned()];
    if let Some(view) = urgent {
        // The other lines, and a line break before each line after the first.
        let taken = units(crate::APP_NAME) + 1 + units(summary) + 1;
        let taken = taken + if paused { 1 + units(PAUSED) } else { 0 };
        lines.push(urgent_line(view, TOOLTIP_MAX_UNITS.saturating_sub(taken)));
    }
    if paused {
        lines.push(PAUSED.to_owned());
    }
    fit_lines(&lines, TOOLTIP_MAX_UNITS)
}

/// "Mouse 8 % — critical", or "MX Keys — low" for a level reported as a word, in at
/// most `max` UTF-16 units: the name is cut further to keep the level.
fn urgent_line(view: &DeviceView, max: usize) -> String {
    let word = if view.level == Some(Level::Critical) {
        "critical"
    } else {
        "low"
    };
    let level = match (view.device.coarse, view.effective) {
        (None, Some(level)) => format!(" {level} % — {word}"),
        _ => format!(" — {word}"),
    };
    let room = max.saturating_sub(level.encode_utf16().count());
    let name = clean(&view.device.name, NAME_MAX_CHARS);
    let name = if name.encode_utf16().count() <= room {
        name
    } else {
        cut_units(&name, room)
    };
    format!("{name}{level}")
}

/// What the icon shows: a problem when every source failed and nothing was read, else
/// the most urgent level among the devices (the rows' levels, so they always agree).
fn icon_state(
    devices: &[DeviceView],
    problems: &[Problem],
    sources: &[SourceKind],
    has_read: bool,
) -> IconState {
    let failed = |source: &SourceKind| problems.iter().any(|p| p.source == *source);
    if has_read && devices.is_empty() && !sources.is_empty() && sources.iter().all(failed) {
        return IconState::Problem;
    }
    // A charging device is taken care of, and a muted one the user's call.
    let levels = || {
        devices
            .iter()
            .filter(|v| v.needs_warning())
            .filter_map(|v| v.level)
    };
    if levels().any(|l| l == Level::Critical) {
        IconState::Critical
    } else if levels().any(|l| l == Level::Low) {
        IconState::Low
    } else {
        IconState::Ok
    }
}

/// Device text as the tray can show it (PLAN §5.3): without control characters (muda
/// puts an accelerator after a tab on Windows) or bidi controls (they could make a line
/// read differently from what it is), trimmed, and cut to `max` characters ending with
/// "…". Escape it for a menu afterwards: cutting after escaping could split `&&` into
/// a lone `&`.
fn clean(text: &str, max: usize) -> String {
    let kept: String = text
        .chars()
        .filter(|&c| !c.is_control() && !is_bidi_control(c))
        .collect();
    let kept = kept.trim();
    if kept.chars().count() <= max {
        return kept.to_owned();
    }
    let cut: String = kept.chars().take(max.saturating_sub(1)).collect();
    format!("{}…", cut.trim_end())
}

/// The explicit bidi marks, embeddings, overrides and isolates.
fn is_bidi_control(c: char) -> bool {
    matches!(
        c,
        '\u{061C}' | '\u{200E}' | '\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}'
    )
}

/// muda reads `&` as a mnemonic marker on every OS (macOS drops it); `&&` shows one.
fn escape_mnemonics(text: &str) -> String {
    text.replace('&', "&&")
}

/// Joins lines with `\n`, dropping whole lines from the end (a last "…" line says so)
/// so the result fits in `max` UTF-16 units, the unit Windows counts a tooltip in. Only
/// a first line too long on its own is cut.
fn fit_lines(lines: &[String], max: usize) -> String {
    let units = |s: &str| s.encode_utf16().count();
    let all = lines.join("\n");
    if units(&all) <= max {
        return all;
    }
    for kept in (1..lines.len()).rev() {
        let text = lines[..kept].join("\n") + "\n…";
        if units(&text) <= max {
            return text;
        }
    }
    cut_units(&lines[0], max)
}

/// The longest start of `text` that fits in `max` UTF-16 units with a closing "…".
fn cut_units(text: &str, max: usize) -> String {
    let mut out = String::new();
    let mut used = 1; // the "…"
    for c in text.chars() {
        used += c.len_utf16();
        if used > max {
            break;
        }
        out.push(c);
    }
    out + "…"
}

/// What the tray currently shows, so [`refresh`] can skip unchanged parts. The icon and
/// tooltip are kept only once set, so a failed update is retried on the next refresh.
#[derive(Default)]
struct TrayCache {
    icon: Option<IconKey>,
    tooltip: Option<String>,
    icons: IconCache,
    menu: Option<MenuHandles>,
}

/// The live menu and the items [`refresh`] edits.
struct MenuHandles {
    menu: Menu<Wry>,
    /// The disabled summary, device and problem lines at the top, in order, with the
    /// text each one currently shows. Updated only after an edit succeeded, so it always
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

/// The icon for `state` at this OS's size (PLAN §5.3): the 44 px macOS canvas, Windows'
/// small-icon size at the primary monitor's scale, or 32 px on Linux.
fn icon_key(app: &AppHandle, state: IconState) -> IconKey {
    let size = match IconMode::NATIVE {
        IconMode::Template => tray_icon_render::TEMPLATE_HEIGHT,
        IconMode::Color if cfg!(windows) => {
            // Read on every refresh: tao's scale follows changes during a session.
            let scale = app
                .primary_monitor()
                .ok()
                .flatten()
                .map_or(1.0, |m| m.scale_factor());
            tray_icon_render::windows_size(scale)
        }
        IconMode::Color => tray_icon_render::LINUX_SIZE,
    };
    IconKey {
        state,
        size,
        mode: IconMode::NATIVE,
    }
}

fn icon_image(cache: &mut TrayCache, key: IconKey) -> Image<'static> {
    let icon = cache.icons.get(key);
    Image::new_owned(icon.rgba.clone(), icon.width, icon.height)
}

/// Shows `key`'s icon: on macOS as a template, which the menu bar tints for light and
/// dark mode.
fn set_icon(tray: &TrayIcon, cache: &mut TrayCache, key: IconKey) -> tauri::Result<()> {
    let image = Some(icon_image(cache, key));
    match key.mode {
        IconMode::Template => tray.set_icon_templated(image),
        IconMode::Color => tray.set_icon(image),
    }
}

pub fn create(app: &AppHandle) -> tauri::Result<()> {
    let model = TrayModel::starting();
    let mut cache = TrayCache::default();
    let handles = build_menu(app, &model.menu, autostart_enabled(app))?;
    let key = icon_key(app, model.icon);
    let image = icon_image(&mut cache, key);
    let builder = match key.mode {
        IconMode::Template => TrayIconBuilder::with_id(TRAY_ID).icon_templated(image),
        IconMode::Color => TrayIconBuilder::with_id(TRAY_ID).icon(image),
    };

    builder
        .tooltip(&model.tooltip)
        .menu(&handles.menu)
        .show_menu_on_left_click(false)
        .on_menu_event(on_menu_event)
        // Left-click opens or closes the island. Linux tray hosts don't report clicks,
        // so the menu starts with *Open Plug Me Maybe*.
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

    cache.icon = Some(key);
    cache.tooltip = Some(model.tooltip);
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
    let key = icon_key(app, model.icon);
    let cache_state = app.state::<Mutex<TrayCache>>();
    let mut cache = cache_state.lock().unwrap_or_else(PoisonError::into_inner);

    if cache.icon != Some(key) {
        let result = set_icon(&tray, &mut cache, key);
        if result.is_ok() {
            cache.icon = Some(key);
        }
        report(result, "icon");
    }
    if cache.tooltip.as_ref() != Some(&model.tooltip) {
        let result = tray.set_tooltip(Some(&model.tooltip));
        if result.is_ok() {
            cache.tooltip = Some(model.tooltip);
        }
        report(result, "tooltip");
    }
    // Compares against what the menu really shows, so it issues no calls when nothing
    // changed and repairs itself after a failed edit.
    if let Some(handles) = cache.menu.as_mut() {
        report(update_menu(app, handles, &model.menu, autostart), "menu");
    }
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
        format!("Open {}", crate::APP_NAME),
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
    use crate::model::{Coarse, Device, Kind, Thresholds};

    const TH: Thresholds = Thresholds {
        low: 20,
        critical: 10,
    };

    fn bt(name: &str, battery: Option<u8>) -> Device {
        Device::new(name, name, battery, "test")
    }

    fn usb(name: &str, battery: Option<u8>) -> Device {
        bt(name, battery).usb()
    }

    /// The devices in display order, as the state keeps them.
    fn views(devices: Vec<Device>) -> Vec<DeviceView> {
        model::sort_for_display(
            devices
                .into_iter()
                .map(|d| DeviceView::new(d.resolve_coarse(TH), TH, None, false))
                .collect(),
        )
    }

    fn read(devices: &[DeviceView]) -> TrayModel {
        TrayModel::build(devices, &[], &[SourceKind::Bluetooth], true, false)
    }

    fn problem(source: SourceKind, message: &str) -> Problem {
        Problem {
            source,
            message: message.into(),
        }
    }

    #[test]
    fn the_menu_lists_a_summary_then_every_device_lowest_first_across_sections() {
        let devices = views(vec![
            usb("Webcam", None).kinds([Kind::Webcam, Kind::Microphone]),
            usb("Receiver", None)
                .receiver()
                .kinds([Kind::Mouse, Kind::Keyboard]),
            bt("Travel Mouse", Some(30))
                .kind(Kind::Mouse)
                .parent("Receiver"),
            usb("MX Keys", None)
                .kind(Kind::Keyboard)
                .coarse(Coarse::Normal)
                .parent("Receiver"),
            bt("Earbuds", Some(12)).kind(Kind::Earbuds),
            bt("Speaker", None).kind(Kind::Speaker),
        ]);
        assert_eq!(
            read(&devices).menu.lines,
            [
                "4 USB · 2 Bluetooth devices",
                "Earbuds (earbuds) — 12 %",
                "Receiver (mouse or keyboard)",
                "   ↳ Travel Mouse (mouse) — 30 %",
                "   ↳ MX Keys (keyboard) — Normal",
                "Speaker (speaker)",
                "Webcam (webcam, microphone)",
            ]
        );
    }

    #[test]
    fn status_lines_before_the_first_read_and_without_devices() {
        let starting = TrayModel::starting();
        assert_eq!(starting.menu.lines, ["Checking devices…"]);
        assert_eq!(starting.icon, IconState::Ok);
        assert_eq!(starting.tooltip, "Plug Me Maybe\nChecking devices…");

        let empty = read(&[]);
        assert_eq!(empty.menu.lines, ["No devices connected"]);
        assert_eq!(empty.icon, IconState::Ok);
    }

    #[test]
    fn the_summary_counts_each_section() {
        let summary = |devices: Vec<Device>| read(&views(devices)).menu.lines[0].clone();
        assert_eq!(summary(vec![usb("Webcam", None)]), "1 USB device");
        assert_eq!(
            summary(vec![bt("A", None), bt("B", None), bt("C", None)]),
            "3 Bluetooth devices"
        );
        assert_eq!(
            summary(vec![usb("A", None), usb("B", None), bt("C", None)]),
            "2 USB · 1 Bluetooth device"
        );
    }

    #[test]
    fn problems_follow_the_devices() {
        let devices = views(vec![bt("Mouse", Some(5))]);
        let failed = problem(SourceKind::Usb, "Couldn't list USB devices");
        let model = TrayModel::build(
            &devices,
            &[failed],
            &[SourceKind::Usb, SourceKind::Bluetooth],
            true,
            false,
        );
        assert_eq!(
            model.menu.lines,
            [
                "1 Bluetooth device",
                "Mouse — 5 %",
                "Couldn't list USB devices"
            ]
        );
        assert_eq!(model.icon, IconState::Critical);
    }

    #[test]
    fn the_icon_follows_the_rows_levels() {
        let state = |devices: Vec<Device>| read(&views(devices)).icon;
        assert_eq!(state(vec![bt("A", Some(50)), bt("B", None)]), IconState::Ok);
        assert_eq!(
            state(vec![bt("A", Some(50)), bt("B", Some(18))]),
            IconState::Low
        );
        assert_eq!(
            state(vec![bt("A", Some(15)), bt("B", Some(8))]),
            IconState::Critical
        );
        // A level reported as a word counts as the level it stands for.
        assert_eq!(
            state(vec![bt("Keys", None).coarse(Coarse::Low)]),
            IconState::Low
        );
    }

    #[test]
    fn a_charging_device_needs_no_warning() {
        let devices = views(vec![
            bt("Mouse", Some(8)).charge(Charge::Charging),
            bt("Keyboard", Some(15)),
            bt("Trackpad", Some(100)).charge(Charge::Full),
            bt("Pad", None)
                .coarse(Coarse::High)
                .charge(Charge::Charging),
        ]);
        let tray = read(&devices);
        // The keyboard is the most urgent: the critical mouse is charging.
        assert_eq!(tray.icon, IconState::Low);
        assert_eq!(
            tray.tooltip,
            "Plug Me Maybe\n4 Bluetooth devices\nKeyboard 15 % — low"
        );
        assert_eq!(
            tray.menu.lines,
            [
                "4 Bluetooth devices",
                "Mouse — 8 %, charging",
                "Keyboard — 15 %",
                // "High" counts as 100 %: a tie, broken by name.
                "Pad — High, charging",
                "Trackpad — 100 %, charged",
            ]
        );
        let only = views(vec![bt("Mouse", Some(8)).charge(Charge::Charging)]);
        assert_eq!(read(&only).icon, IconState::Ok);
        assert_eq!(read(&only).tooltip, "Plug Me Maybe\n1 Bluetooth device");
    }

    #[test]
    fn a_muted_device_needs_no_warning() {
        let mut devices = views(vec![bt("Mouse", Some(8)), bt("Keyboard", Some(15))]);
        for view in &mut devices {
            view.muted = view.device.name == "Mouse";
        }
        let tray = read(&devices);
        // The keyboard is the most urgent: the critical mouse is muted. Its line keeps
        // its level.
        assert_eq!(tray.icon, IconState::Low);
        assert_eq!(
            tray.tooltip,
            "Plug Me Maybe\n2 Bluetooth devices\nKeyboard 15 % — low"
        );
        assert!(tray.menu.lines.contains(&"Mouse — 8 %".to_owned()));
        devices.retain(|view| view.muted);
        assert_eq!(read(&devices).icon, IconState::Ok);
    }

    #[test]
    fn a_problem_shows_only_when_every_source_failed() {
        let sources = [SourceKind::Usb, SourceKind::Bluetooth];
        let usb_failed = problem(SourceKind::Usb, "Couldn't list USB devices");
        let bt_failed = problem(SourceKind::Bluetooth, "Bluetooth is off");
        let both = [usb_failed.clone(), bt_failed];

        let all_failed = TrayModel::build(&[], &both, &sources, true, false);
        assert_eq!(all_failed.icon, IconState::Problem);
        assert_eq!(
            all_failed.menu.lines,
            [
                "Couldn’t read devices",
                "Couldn't list USB devices",
                "Bluetooth is off"
            ]
        );
        // Bluetooth read fine and found nothing.
        let one_failed = TrayModel::build(&[], &[usb_failed], &sources, true, false);
        assert_eq!(one_failed.icon, IconState::Ok);
        // A source that failed on one device still read the others.
        let devices = views(vec![bt("Mouse", Some(50))]);
        let partly = TrayModel::build(&devices, &both, &sources, true, false);
        assert_eq!(partly.icon, IconState::Ok);
    }

    #[test]
    fn the_cap_keeps_low_and_critical_devices_and_their_receivers() {
        let mut devices = vec![
            usb("Receiver", None).receiver(),
            bt("Mouse", Some(5)).parent("Receiver"),
            bt("Keyboard", Some(80)).parent("Receiver"),
            bt("Headset", Some(9)),
            bt("Pen", Some(15)),
        ];
        devices.extend((0..10).map(|i| bt(&format!("Speaker {i}"), Some(50 + i))));
        let lines = read(&views(devices)).menu.lines;
        assert_eq!(
            lines,
            [
                "3 USB · 12 Bluetooth devices",
                "Receiver",
                "   ↳ Mouse — 5 %",
                "   ↳ Keyboard — 80 %",
                "Headset — 9 %",
                "Pen — 15 %",
                "Speaker 0 — 50 %",
                "Speaker 1 — 51 %",
                "Speaker 2 — 52 %",
                "…and 7 more",
            ]
        );
    }

    #[test]
    fn urgent_devices_are_listed_even_past_the_cap() {
        let devices: Vec<Device> = (0..10)
            .map(|i| bt(&format!("Mouse {i}"), Some(i)))
            .collect();
        let lines = read(&views(devices)).menu.lines;
        assert_eq!(lines.len(), 1 + 10);
        assert!(!lines.iter().any(|l| l.contains("more")));
    }

    #[test]
    fn the_cap_trims_the_rest_from_the_end() {
        let full: Vec<Device> = (0..8)
            .map(|i| bt(&format!("Speaker {i}"), Some(50)))
            .collect();
        assert_eq!(read(&views(full.clone())).menu.lines.len(), 1 + 8);

        let mut over = full;
        over.push(bt("Speaker 8", None));
        let lines = read(&views(over)).menu.lines;
        assert_eq!(lines.len(), 1 + 8 + 1);
        assert_eq!(lines.last().unwrap(), "…and 1 more");
    }

    #[test]
    fn the_tooltip_names_the_counts_and_the_most_urgent_battery() {
        let devices = views(vec![
            bt("Mouse", Some(8)),
            bt("Keyboard", Some(15)),
            usb("Webcam", None),
        ]);
        assert_eq!(
            read(&devices).tooltip,
            "Plug Me Maybe\n1 USB · 2 Bluetooth devices\nMouse 8 % — critical"
        );
        let calm = views(vec![bt("Mouse", Some(80))]);
        assert_eq!(read(&calm).tooltip, "Plug Me Maybe\n1 Bluetooth device");
        let coarse = views(vec![bt("MX Keys", None).coarse(Coarse::Low)]);
        assert_eq!(
            read(&coarse).tooltip,
            "Plug Me Maybe\n1 Bluetooth device\nMX Keys — low"
        );
        let paused = TrayModel::build(&calm, &[], &[], true, true);
        assert!(paused.menu.paused);
        assert_eq!(
            paused.tooltip,
            "Plug Me Maybe\n1 Bluetooth device\nAlerts paused"
        );
    }

    #[test]
    fn the_tooltip_fits_in_127_utf16_units() {
        // Each emoji is two UTF-16 units; the name is cut at 40 characters.
        let name = "🔋".repeat(60);
        let devices = views(vec![bt(&name, Some(5))]);
        let tooltip = TrayModel::build(&devices, &[], &[], true, true).tooltip;
        assert_eq!(tooltip.encode_utf16().count(), TOOLTIP_MAX_UNITS);
        // The name gives way, so the level and the paused line still show.
        let short = format!("{}…", "🔋".repeat(32));
        assert_eq!(
            tooltip,
            format!("Plug Me Maybe\n1 Bluetooth device\n{short} 5 % — critical\nAlerts paused")
        );
    }

    #[test]
    fn device_text_is_cleaned_then_cut_then_escaped() {
        let line = |name: &str| device_line(&views(vec![bt(name, Some(50))])[0]);
        // Control characters (a tab would start an accelerator on Windows) and bidi
        // overrides go; the ends are trimmed.
        assert_eq!(line(" Mouse\tPro\u{202E}\n "), "MousePro — 50 %");
        assert_eq!(line("AT&T Remote"), "AT&&T Remote — 50 %");
        // Cut at 40 characters with "…", before escaping: the `&` at the cut survives
        // whole.
        let long = format!("{}&{}", "a".repeat(38), "b".repeat(10));
        assert_eq!(line(&long), format!("{}&&…{}", "a".repeat(38), " — 50 %"));
        let exact = "x".repeat(40);
        assert_eq!(line(&exact), format!("{exact} — 50 %"));
        assert_eq!(
            clean(&format!("{} {}", "a".repeat(38), "b"), 40),
            format!("{} b", "a".repeat(38))
        );
        assert_eq!(
            clean(&format!("{} bc", "a".repeat(38)), 40),
            format!("{}…", "a".repeat(38))
        );
    }

    #[test]
    fn problems_are_cleaned_and_escaped_for_the_menu() {
        let failed = problem(
            SourceKind::Usb,
            &format!("Couldn't read devices (R&D\t{})", "e".repeat(100)),
        );
        let model = TrayModel::build(&[], &[failed], &[SourceKind::Usb], true, false);
        let line = &model.menu.lines[1];
        assert!(line.starts_with("Couldn't read devices (R&&De"), "{line}");
        assert_eq!(line.replace("&&", "&").chars().count(), PROBLEM_MAX_CHARS);
    }

    #[test]
    fn unchanged_state_gives_an_equal_model() {
        let a = read(&views(vec![bt("Mouse", Some(50))]));
        let b = read(&views(vec![bt("Mouse", Some(50))]));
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
    fn long_tooltips_drop_whole_lines() {
        let lines: Vec<String> = (0..20)
            .map(|i| format!("Device number {i} — 50 %"))
            .collect();
        let text = fit_lines(&lines, TOOLTIP_MAX_UNITS);
        assert!(text.encode_utf16().count() <= TOOLTIP_MAX_UNITS);
        assert!(text.ends_with("\n…"));
        assert!(text.starts_with("Device number 0 — 50 %\n"));
    }

    #[test]
    fn a_single_overlong_line_is_cut_on_a_character() {
        let text = fit_lines(&["x".repeat(200)], 10);
        assert_eq!(text.encode_utf16().count(), 10);
        assert!(text.ends_with('…'));
        // A two-unit character that doesn't fit whole is left out, not split.
        let text = fit_lines(&["ab🔋c".to_owned()], 4);
        assert_eq!(text, "ab…");
    }

    #[test]
    fn short_text_is_untouched() {
        let lines = ["a".to_owned(), "b".to_owned()];
        assert_eq!(fit_lines(&lines, 127), "a\nb");
    }
}
