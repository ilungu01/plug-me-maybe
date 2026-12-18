//! Windows are created on demand and destroyed when closed, never hidden, so no
//! webview stays alive in the background (PLAN §2).
//!
//! - The main window: one at a time, brought to the front if already open.
//! - Alert cards: small frameless always-on-top windows, one per critical device,
//!   stacked in the corner of the primary screen's work area. They never take
//!   keyboard focus.

use tauri::webview::PageLoadEvent;
use tauri::{
    AppHandle, Manager, PhysicalPosition, PhysicalRect, WebviewUrl, WebviewWindowBuilder,
    WindowEvent,
};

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

/// Opens the main window, or brings it to the front if it is already open.
pub fn open_main(app: &AppHandle) {
    if let Some(window) = app.get_webview_window(MAIN_LABEL) {
        let _ = window.unminimize();
        let _ = window.show();
        let _ = window.set_focus();
        return;
    }

    let result = WebviewWindowBuilder::new(app, MAIN_LABEL, WebviewUrl::App("index.html".into()))
        .title(crate::APP_NAME)
        .inner_size(420.0, 560.0)
        .min_inner_size(340.0, 400.0)
        .resizable(true)
        .center()
        // Shown once the page has loaded, so it doesn't flash an unstyled frame.
        .visible(false)
        .on_page_load(|window, payload| {
            if payload.event() == PageLoadEvent::Finished {
                let _ = window.show();
                let _ = window.set_focus();
            }
        })
        .build();
    if let Err(e) = result {
        eprintln!("window: cannot open the main window: {e}");
    }
}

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
