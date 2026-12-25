//! The island's macOS setup (PLAN §5.1 "macOS native setup"): the window level and
//! Spaces behaviour, the screen under the mouse and its notch, the frame, a monitor
//! for clicks in other apps, and giving the focus back when it shrinks into its pill.
//!
//! AppKit may only be used on the main thread. Every entry point checks for it and
//! does nothing elsewhere; the callers all run there (window events, tray events,
//! commands and `run_on_main_thread`).

use std::cell::RefCell;
use std::ptr::NonNull;

use block2::RcBlock;
use objc2::MainThreadMarker;
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2_app_kit::{
    NSApplication, NSEvent, NSEventMask, NSMainMenuWindowLevel, NSScreen, NSWindow,
    NSWindowCollectionBehavior,
};
use objc2_foundation::{NSOperatingSystemVersion, NSPoint, NSProcessInfo, NSRect, NSSize};
use tauri::{AppHandle, WebviewWindow};

use crate::island::{self, Anchor, IslandInfo, Placement, Rect};

thread_local! {
    /// The monitor for clicks in other apps, while the island is open. Its token isn't
    /// `Send`, so it stays on the main thread.
    static CLICK_MONITOR: RefCell<Option<Retained<AnyObject>>> = const { RefCell::new(None) };
}

/// Where the island goes: the screen under the mouse (else the first one), with its
/// notch and menu bar.
///
/// Never uses the tray click position or `cursor_position()`: those are scaled
/// differently from tao's monitors, so on Retina screens they pick the wrong monitor,
/// or none.
pub fn placement() -> Option<Placement> {
    let mtm = MainThreadMarker::new()?;
    let screens = NSScreen::screens(mtm);
    let frames: Vec<Rect> = screens.iter().map(|screen| rect(screen.frame())).collect();
    let mouse = NSEvent::mouseLocation();
    let index = island::screen_at(&frames, mouse.x, mouse.y)?;
    let screen = screens.objectAtIndex(index);
    let frame = frames[index];
    let visible = rect(screen.visibleFrame());
    Some(Placement {
        info: IslandInfo::cocoa(frame, visible, notch(&screen, frame)),
        anchor: Anchor::Cocoa { screen: frame },
    })
}

/// The screen's notch, if it has one. Its selectors only exist from macOS 12, and an
/// unknown selector would abort the app, so older systems never have one.
fn notch(screen: &NSScreen, frame: Rect) -> Option<(f64, f64)> {
    let monterey = NSOperatingSystemVersion {
        majorVersion: 12,
        minorVersion: 0,
        patchVersion: 0,
    };
    if !NSProcessInfo::processInfo().isOperatingSystemAtLeastVersion(monterey) {
        return None;
    }
    island::notch_size(
        frame.w,
        screen.safeAreaInsets().top,
        screen.auxiliaryTopLeftArea().size.width,
        screen.auxiliaryTopRightArea().size.width,
    )
}

/// Runs right after the window is built, while it is still hidden.
///
/// - Level: above the menu bar (24) and below pop-up menus. tao's always-on-top level
///   (5) is below the menu bar, and its `always_on_top` and
///   `visible_on_all_workspaces` would overwrite these settings, so they're never used
///   for the island.
/// - On every Space and over full-screen apps, left alone by Exposé and ⌘`.
/// - No system shadow (the page draws its own), and not draggable.
pub fn setup(window: &WebviewWindow, frame: Rect) {
    let Some(ns_window) = ns_window(window) else {
        return;
    };
    ns_window.setLevel(NSMainMenuWindowLevel + 3);
    ns_window.setCollectionBehavior(
        ns_window.collectionBehavior()
            | NSWindowCollectionBehavior::CanJoinAllSpaces
            | NSWindowCollectionBehavior::FullScreenAuxiliary
            | NSWindowCollectionBehavior::Stationary
            | NSWindowCollectionBehavior::IgnoresCycle,
    );
    ns_window.setHasShadow(false);
    ns_window.setMovable(false);
    ns_window.setFrame_display(ns_rect(frame), true);
}

/// Moves and sizes the window, in Cocoa points. tao's `set_size` keeps the bottom edge
/// where it is, and the island must keep its top.
pub fn set_frame(window: &WebviewWindow, frame: Rect) {
    if let Some(ns_window) = ns_window(window) {
        ns_window.setFrame_display(ns_rect(frame), true);
    }
}

fn ns_window(window: &WebviewWindow) -> Option<Retained<NSWindow>> {
    MainThreadMarker::new()?;
    let ptr = window.ns_window().ok()?;
    // SAFETY: Tauri returns the window's own NSWindow, alive while `window` is.
    unsafe { Retained::retain(ptr.cast::<NSWindow>()) }
}

/// Shrinks the island into its pill on a click in another app, while it is open. Such
/// clicks don't always take the focus away (a click on the desktop or the menu bar may
/// not), and mouse events need no permission. Clicks in the app's own windows don't
/// reach this monitor; the island's focus loss covers those.
pub fn install_click_monitor(app: AppHandle) {
    if MainThreadMarker::new().is_none() {
        return;
    }
    remove_click_monitor();
    let handler = RcBlock::new(move |_event: NonNull<NSEvent>| {
        crate::windows_ui::clicked_outside(&app);
    });
    let mask =
        NSEventMask::LeftMouseDown | NSEventMask::RightMouseDown | NSEventMask::OtherMouseDown;
    let token = NSEvent::addGlobalMonitorForEventsMatchingMask_handler(mask, &handler);
    if token.is_none() {
        eprintln!("island: cannot watch for clicks outside it; focus loss still collapses it");
    }
    CLICK_MONITOR.with(|monitor| *monitor.borrow_mut() = token);
}

/// Removes the click monitor, if one is installed.
pub fn remove_click_monitor() {
    if MainThreadMarker::new().is_none() {
        return;
    }
    if let Some(token) = CLICK_MONITOR.with(|monitor| monitor.borrow_mut().take()) {
        // SAFETY: the token came from addGlobalMonitorForEventsMatchingMask:handler:.
        unsafe { NSEvent::removeMonitor(&token) };
    }
}

/// Gives the focus back to the app the user was in (`windows_ui::give_focus_back`).
/// Nothing happens when another app is already active.
pub fn resign_focus() {
    let Some(mtm) = MainThreadMarker::new() else {
        return;
    };
    let app = NSApplication::sharedApplication(mtm);
    if app.isActive() {
        app.deactivate();
    }
}

fn rect(r: NSRect) -> Rect {
    Rect::new(r.origin.x, r.origin.y, r.size.width, r.size.height)
}

fn ns_rect(r: Rect) -> NSRect {
    NSRect::new(NSPoint::new(r.x, r.y), NSSize::new(r.w, r.h))
}
