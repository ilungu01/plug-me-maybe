//! Windows are created on demand and destroyed when closed, never hidden, so no
//! webview stays alive in the background (PLAN §2).
//!
//! - The island (label `main`): opened from the tray, it grows out of the top centre
//!   of the screen and closes when the user looks away (PLAN §5.1). In window mode it
//!   is a normal window instead. Its state machine and geometry are in `island.rs`.
//! - Alert cards: small frameless always-on-top windows, one per critical device,
//!   stacked in the corner of the primary screen's work area. They never take
//!   keyboard focus.
//!
//! Everything here runs on the main thread: window, tray and menu events arrive there,
//! and the rest goes through `run_on_main_thread`.

use std::time::Instant;

use tauri::webview::PageLoadEvent;
use tauri::{
    AppHandle, Manager, PhysicalPosition, PhysicalRect, Runtime, WebviewUrl, WebviewWindow,
    WebviewWindowBuilder, WindowEvent,
};

use crate::island::{self, Anchor, IslandInfo, Mode, Placement, Step};
use crate::model::Alert;
use crate::service::{AppState, Card};

pub const MAIN_LABEL: &str = "main";
/// Alert card labels are `alert-<sanitized device id>`; the capability in
/// `capabilities/alert.json` matches `alert-*`.
pub const ALERT_PREFIX: &str = "alert-";

/// Card size and spacing in logical pixels.
const CARD_WIDTH: f64 = 380.0;
const CARD_HEIGHT: f64 = 136.0;
const CARD_GAP: f64 = 10.0;
const CARD_MARGIN: f64 = 16.0;
/// Cards stack from the top-right on macOS (where its notifications appear) and
/// from the bottom-right elsewhere.
const CARDS_FROM_TOP: bool = cfg!(target_os = "macos");

// ---- the island ----

/// Opens the island, or brings it to the front if it is open: the menu's *Open*, the
/// single-instance handover and the no-tray fallback.
pub fn open_main(app: &AppHandle) {
    let step = app
        .state::<AppState>()
        .lock()
        .island
        .open_main(Instant::now());
    run(app, step, None);
}

/// A left-click on the tray icon (macOS, Windows), at `click` in physical px: opens
/// the island, or closes it.
pub fn toggle_island(app: &AppHandle, click: PhysicalPosition<f64>) {
    let step = app.state::<AppState>().lock().island.toggle(Instant::now());
    run(app, step, Some(click));
}

/// macOS: a click in another app while the island is open.
#[cfg(target_os = "macos")]
pub fn clicked_outside(app: &AppHandle) {
    let step = app
        .state::<AppState>()
        .lock()
        .island
        .focus_lost(Instant::now());
    run(app, step, None);
}

/// `island_resize`: the page wants the window `height` tall, padding included. It is
/// clamped to the screen, and the island keeps hanging from the same point. Nothing
/// happens in window mode.
pub fn resize_island(app: &AppHandle, height: f64) {
    let handle = app.clone();
    let scheduled = app.run_on_main_thread(move || {
        let (info, anchor, line) = {
            let state = handle.state::<AppState>();
            let mut st = state.lock();
            let line = st.island.sized_line(Instant::now());
            (st.island.info, st.island.anchor, line)
        };
        let (Some(info), Some(anchor)) = (info, anchor) else {
            return;
        };
        let Some(window) = handle.get_webview_window(MAIN_LABEL) else {
            return;
        };
        place_window(
            &window,
            anchor,
            info.window_width(),
            info.clamp_height(height),
        );
        if let Some(line) = line {
            eprintln!("{line}");
        }
    });
    if let Err(e) = scheduled {
        eprintln!("island: cannot resize: {e}");
    }
}

/// Carries out what the state machine decided. The state lock is never held here.
fn run(app: &AppHandle, step: Step, click: Option<PhysicalPosition<f64>>) {
    match step {
        Step::Nothing => {}
        Step::Open(epoch) => open_island(app, epoch, click),
        Step::Focus => {
            if let Some(window) = app.get_webview_window(MAIN_LABEL) {
                let _ = window.unminimize();
                let _ = window.show();
                let _ = window.set_focus();
            }
        }
        Step::Close(epoch) => begin_close(app, epoch),
    }
}

fn open_island(app: &AppHandle, epoch: u64, click: Option<PhysicalPosition<f64>>) {
    // Read the devices now, so the read overlaps the webview's cold start (PLAN §2).
    app.state::<AppState>().request_user_refresh();

    let var = |name: &str| std::env::var(name).ok();
    let mode = island::mode_for(
        crate::no_tray(),
        std::env::consts::OS,
        var("WAYLAND_DISPLAY").as_deref(),
        var("GDK_BACKEND").as_deref(),
    );
    // Without a screen to hang from, it opens as a window.
    let placement = match mode {
        Mode::Island => place(app, click),
        Mode::Window => None,
    };
    {
        let state = app.state::<AppState>();
        let mut st = state.lock();
        st.island.info = Some(placement.map_or_else(IslandInfo::window, |p| p.info));
        st.island.anchor = placement.map(|p| p.anchor);
    }

    let handle = app.clone();
    let builder = WebviewWindowBuilder::new(app, MAIN_LABEL, WebviewUrl::App("index.html".into()))
        // tao's default title is "tao window", which screen readers and Alt+Tab show.
        .title(crate::APP_NAME)
        // Shown once the page has loaded, so it never flashes an empty frame.
        .visible(false)
        // Its own data store, gone with the window. With the shared default store,
        // WebKit keeps its networking process (~15 MB) running until the app quits;
        // with this one, all of WebKit's helper processes exit after a close. The page
        // keeps nothing in the webview (settings go through Rust). Only measured on
        // macOS so far.
        .incognito(cfg!(target_os = "macos"))
        .on_page_load(move |window, payload| {
            if payload.event() == PageLoadEvent::Finished {
                page_loaded(&handle, window, epoch);
            }
        });
    let builder = match &placement {
        Some(placement) => island_window(builder, &placement.info),
        None => {
            let ((w, h), (min_w, min_h)) = (island::WINDOW_SIZE, island::WINDOW_MIN_SIZE);
            builder
                .inner_size(w, h)
                .min_inner_size(min_w, min_h)
                .resizable(true)
                .center()
        }
    };
    let window = match builder.build() {
        Ok(window) => window,
        Err(e) => {
            eprintln!("window: cannot open the island: {e}");
            app.state::<AppState>().lock().island.failed(epoch);
            return;
        }
    };
    app.state::<AppState>()
        .lock()
        .island
        .built(epoch, Instant::now());

    if let Some(placement) = placement {
        let (w, h) = placement.info.collapsed_size();
        #[cfg(target_os = "macos")]
        if let Anchor::Cocoa { screen } = placement.anchor {
            crate::island_macos::setup(&window, island::cocoa_frame(screen, w, h));
        }
        #[cfg(not(target_os = "macos"))]
        place_window(&window, placement.anchor, w, h);
    }
    let handle = app.clone();
    let island_mode = placement.is_some();
    window.on_window_event(move |event| on_island_event(&handle, island_mode, event));
}

/// The island's window: borderless, transparent, without the system shadow (the page
/// draws its own), not in the taskbar, and built at the collapsed size (the open width,
/// the collapsed height).
fn island_window<'a, R: Runtime, M: Manager<R>>(
    builder: WebviewWindowBuilder<'a, R, M>,
    info: &IslandInfo,
) -> WebviewWindowBuilder<'a, R, M> {
    let (w, h) = info.collapsed_size();
    let builder = builder
        .inner_size(w, h)
        .decorations(false)
        .transparent(true)
        .shadow(false)
        .resizable(false)
        .skip_taskbar(true);
    // Avoids a white flash before the transparent page renders.
    #[cfg(windows)]
    let builder = builder.no_redirection_bitmap(true).always_on_top(true);
    #[cfg(target_os = "linux")]
    let builder = builder.always_on_top(true);
    // macOS gets its level from `island_macos::setup`.
    builder
}

/// Where the island goes and what its page is told; `None` without a screen.
#[cfg(target_os = "macos")]
fn place(_app: &AppHandle, _click: Option<PhysicalPosition<f64>>) -> Option<Placement> {
    crate::island_macos::placement()
}

/// Where the island goes and what its page is told: the monitor under the click or
/// the cursor, else the primary one. On Windows and X11 these are all physical px.
#[cfg(not(target_os = "macos"))]
fn place(app: &AppHandle, click: Option<PhysicalPosition<f64>>) -> Option<Placement> {
    let point = click.or_else(|| app.cursor_position().ok());
    let monitor = point
        .and_then(|p| app.monitor_from_point(p.x, p.y).ok().flatten())
        .or_else(|| app.primary_monitor().ok().flatten())?;
    let (work_area, scale) = (*monitor.work_area(), monitor.scale_factor());
    Some(Placement {
        info: IslandInfo::physical(work_area, scale),
        anchor: Anchor::Physical { work_area, scale },
    })
}

/// Moves and sizes the island's window to `w` × `h`, hanging from its anchor.
fn place_window(window: &WebviewWindow, anchor: Anchor, w: f64, h: f64) {
    match anchor {
        #[cfg(target_os = "macos")]
        Anchor::Cocoa { screen } => {
            crate::island_macos::set_frame(window, island::cocoa_frame(screen, w, h));
        }
        #[cfg(not(target_os = "macos"))]
        Anchor::Cocoa { .. } => {}
        Anchor::Physical { work_area, scale } => {
            let (position, size) = island::physical_bounds(work_area, scale, w, h);
            // Position, size, then position again: on Windows 11, tao applies Windows'
            // suggested rectangle when the DPI changes, so neither order alone is safe.
            let _ = window.set_position(position);
            let _ = window.set_size(size);
            let _ = window.set_position(position);
        }
    }
}

fn page_loaded(app: &AppHandle, window: WebviewWindow, epoch: u64) {
    let handle = app.clone();
    let _ = app.run_on_main_thread(move || {
        let (show, island_mode) = {
            let state = handle.state::<AppState>();
            let mut st = state.lock();
            (
                st.island.loaded(epoch, Instant::now()),
                st.island.anchor.is_some(),
            )
        };
        if !show {
            return; // it began closing while it loaded
        }
        let _ = window.show();
        let _ = window.set_focus();
        #[cfg(target_os = "macos")]
        if island_mode {
            crate::island_macos::install_click_monitor(handle.clone());
        }
        #[cfg(not(target_os = "macos"))]
        let _ = island_mode;
        let line = handle
            .state::<AppState>()
            .lock()
            .island
            .shown_line(Instant::now());
        if let Some(line) = line {
            eprintln!("{line}");
        }
    });
}

fn on_island_event(app: &AppHandle, island_mode: bool, event: &WindowEvent) {
    let now = Instant::now();
    match event {
        // In window mode it stays open when it loses the focus, like v1's window.
        WindowEvent::Focused(false) if island_mode => {
            let step = app.state::<AppState>().lock().island.focus_lost(now);
            run(app, step, None);
        }
        // Every close goes through here: the page's own triggers call `closeWindow()`.
        WindowEvent::CloseRequested { api, .. } => {
            let (allow, step) = app.state::<AppState>().lock().island.close_requested(now);
            if !allow {
                api.prevent_close();
            }
            run(app, step, None);
        }
        WindowEvent::Destroyed => {
            #[cfg(target_os = "macos")]
            crate::island_macos::remove_click_monitor();
            let step = app.state::<AppState>().lock().island.destroyed(now);
            if step != Step::Nothing {
                // An open asked for while it closed. Built from a fresh main-thread
                // task, once Tauri has finished with this window and its label is free.
                let handle = app.clone();
                tauri::async_runtime::spawn(async move {
                    let app = handle.clone();
                    let _ = handle.run_on_main_thread(move || run(&app, step, None));
                });
            }
        }
        _ => {}
    }
}

/// Starts the close: the page saves a pending settings edit, plays its animation and
/// closes its window. If the window is still there after [`island::CLOSE_FALLBACK`],
/// it is destroyed.
fn begin_close(app: &AppHandle, epoch: u64) {
    #[cfg(target_os = "macos")]
    crate::island_macos::remove_click_monitor();
    crate::commands::emit_island_close(app);

    let handle = app.clone();
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(island::CLOSE_FALLBACK).await;
        let app = handle.clone();
        let _ = handle.run_on_main_thread(move || {
            if !app.state::<AppState>().lock().island.close_overdue(epoch) {
                return;
            }
            match app.get_webview_window(MAIN_LABEL) {
                Some(window) => {
                    eprintln!("island: the page didn't close in time; destroying its window");
                    if let Err(e) = window.destroy() {
                        eprintln!("window: cannot destroy the island: {e}");
                    }
                }
                // Gone without a Destroyed event: don't stay stuck in Closing.
                None => {
                    let step = app
                        .state::<AppState>()
                        .lock()
                        .island
                        .destroyed(Instant::now());
                    run(&app, step, None);
                }
            }
        });
    });
}

// ---- alert cards ----

/// The card's window label. Labels may only contain `a-zA-Z0-9-_/:`; anything else
/// in the device id becomes `_`.
pub fn alert_label(device_id: &str) -> String {
    let sanitized: String = device_id
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' {
                c
            } else {
                '_'
            }
        })
        .collect();
    format!("{ALERT_PREFIX}{sanitized}")
}

/// Shows the card for a critical alert, or updates it if that device's card is
/// already open.
pub fn show_alert_card(app: &AppHandle, alert: &Alert) {
    let label = alert_label(&alert.device_id);
    {
        let state = app.state::<AppState>();
        let mut st = state.lock();
        match st.cards.iter_mut().find(|card| card.label == label) {
            Some(card) => card.alert = alert.clone(),
            None => st.cards.push(Card {
                label: label.clone(),
                alert: alert.clone(),
            }),
        }
    }

    if app.get_webview_window(&label).is_some() {
        crate::commands::emit_alert_updated(app, &label, &alert.into());
        return;
    }

    let built = WebviewWindowBuilder::new(app, &label, WebviewUrl::App("alert.html".into()))
        .title(alert.card_title())
        .inner_size(CARD_WIDTH, CARD_HEIGHT)
        .resizable(false)
        .decorations(false)
        .always_on_top(true)
        .skip_taskbar(true)
        .visible_on_all_workspaces(true)
        // Never take keyboard focus: it can't become the key/active window, and the
        // first click on a button acts instead of just focusing the window.
        .focused(false)
        .focusable(false)
        .accept_first_mouse(true)
        // Positioned while hidden, shown once the page has loaded.
        .visible(false)
        .on_page_load(|window, payload| {
            if payload.event() == PageLoadEvent::Finished {
                let _ = window.show();
            }
        })
        .build();

    match built {
        Ok(window) => {
            let handle = app.clone();
            let closed_label = label.clone();
            // However a card goes away (button, recovery, OS), forget it and close
            // the gap it leaves.
            window.on_window_event(move |event| {
                if matches!(event, WindowEvent::Destroyed) {
                    forget_card(&handle, &closed_label);
                }
            });
            layout_cards(app);
        }
        Err(e) => {
            eprintln!("window: cannot open the alert card: {e}");
            forget_card(app, &label);
        }
    }
}

/// Closes the card of a device, if one is open.
pub fn close_alert_card(app: &AppHandle, device_id: &str) {
    let label = alert_label(device_id);
    match app.get_webview_window(&label) {
        // `Destroyed` then removes the card and re-stacks the rest.
        Some(window) => {
            if let Err(e) = window.close() {
                eprintln!("window: cannot close the alert card: {e}");
            }
        }
        None => forget_card(app, &label),
    }
}

fn forget_card(app: &AppHandle, label: &str) {
    app.state::<AppState>()
        .lock()
        .cards
        .retain(|card| card.label != label);
    layout_cards(app);
}

/// Moves every open card to its slot in the stack.
fn layout_cards(app: &AppHandle) {
    let labels: Vec<String> = app
        .state::<AppState>()
        .lock()
        .cards
        .iter()
        .map(|card| card.label.clone())
        .collect();
    let Ok(Some(monitor)) = app.primary_monitor() else {
        return;
    };
    let positions = card_positions(
        *monitor.work_area(),
        monitor.scale_factor(),
        labels.len(),
        CARDS_FROM_TOP,
    );
    for (label, position) in labels.iter().zip(positions) {
        if let Some(window) = app.get_webview_window(label) {
            let _ = window.set_position(position);
        }
    }
}

/// Top-left corners for `count` stacked cards in the right-hand corner of the work
/// area (physical pixels; card metrics are logical and scaled by `scale`). Card 0
/// sits in the corner, later ones stack away from it, never past the opposite edge.
fn card_positions(
    area: PhysicalRect<i32, u32>,
    scale: f64,
    count: usize,
    from_top: bool,
) -> Vec<PhysicalPosition<i32>> {
    let px = |logical: f64| (logical * scale).round() as i32;
    let (width, height, gap, margin) = (
        px(CARD_WIDTH),
        px(CARD_HEIGHT),
        px(CARD_GAP),
        px(CARD_MARGIN),
    );
    let (left, top) = (area.position.x, area.position.y);
    let (right, bottom) = (left + area.size.width as i32, top + area.size.height as i32);

    let x = (right - margin - width).max(left);
    (0..count)
        .map(|i| {
            let offset = i as i32 * (height + gap);
            let y = if from_top {
                (top + margin + offset).min(bottom - height)
            } else {
                (bottom - margin - height - offset).max(top)
            };
            PhysicalPosition::new(x, y)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use tauri::PhysicalSize;

    use super::*;

    fn area(x: i32, y: i32, w: u32, h: u32) -> PhysicalRect<i32, u32> {
        PhysicalRect {
            position: PhysicalPosition::new(x, y),
            size: PhysicalSize::new(w, h),
        }
    }

    fn xy(positions: &[PhysicalPosition<i32>]) -> Vec<(i32, i32)> {
        positions.iter().map(|p| (p.x, p.y)).collect()
    }

    #[test]
    fn labels_are_sanitized() {
        assert_eq!(alert_label("AA:BB:CC:00:11:22"), "alert-AA_BB_CC_00_11_22");
        assert_eq!(alert_label("hid/dev 7"), "alert-hid_dev_7");
        assert_eq!(alert_label("plain-id"), "alert-plain-id");
    }

    #[test]
    fn cards_stack_up_from_the_bottom_right() {
        // 1920×1040 work area (taskbar below), scale 1.
        let got = xy(&card_positions(area(0, 0, 1920, 1040), 1.0, 3, false));
        // x = 1920 - 16 - 380; y = 1040 - 16 - 136, then up by 136 + 10 each.
        assert_eq!(got, [(1524, 888), (1524, 742), (1524, 596)]);
    }

    #[test]
    fn cards_stack_down_from_the_top_right() {
        // macOS: work area starts under a 25 px menu bar.
        let got = xy(&card_positions(area(0, 25, 1440, 875), 1.0, 2, true));
        assert_eq!(got, [(1044, 41), (1044, 187)]);
    }

    #[test]
    fn metrics_scale_with_the_display() {
        // A 2× display: everything doubles, in physical pixels.
        let got = xy(&card_positions(area(0, 0, 2880, 1800), 2.0, 2, false));
        assert_eq!(
            got,
            [(2880 - 32 - 760, 1800 - 32 - 272), (2088, 1496 - 292)]
        );
    }

    #[test]
    fn work_area_offset_is_respected() {
        // A secondary layout where the primary screen starts at (100, 50).
        let got = xy(&card_positions(area(100, 50, 1000, 800), 1.0, 1, false));
        assert_eq!(got, [(100 + 1000 - 16 - 380, 50 + 800 - 16 - 136)]);
    }

    #[test]
    fn overflowing_stacks_stay_on_screen() {
        let small = area(0, 0, 400, 300);
        for from_top in [false, true] {
            for p in card_positions(small, 1.0, 5, from_top) {
                assert!(p.y >= 0 && p.y + 136 <= 300, "{p:?}");
                assert!(p.x >= 0);
            }
        }
    }

    #[test]
    fn no_cards_no_positions() {
        assert!(card_positions(area(0, 0, 800, 600), 1.0, 0, false).is_empty());
    }
}
