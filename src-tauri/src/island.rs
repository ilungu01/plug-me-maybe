//! The island: the black panel that grows out of the top centre of the screen
//! (PLAN §5.1). This file is the pure part, tested on every OS: the open/close state
//! machine, what the page is told, and the geometry. The window glue is in
//! `windows_ui.rs`, the macOS calls in `island_macos.rs`.
//!
//! Sizes are logical px (points on macOS) unless a name says physical.

use std::time::{Duration, Instant};

use serde::Serialize;
use tauri::{PhysicalPosition, PhysicalRect, PhysicalSize};

/// The open panel's width. `ui/island.css` has the same value (`--panel-w`).
pub const PANEL_WIDTH: f64 = 420.0;
/// Transparent room left of, right of and below the panel, for its shadow and the
/// curves at its top corners. `ui/island.css`: `--pad`.
pub const PADDING: f64 = 24.0;
/// The window's width while the island is open.
pub const OPEN_WIDTH: f64 = PANEL_WIDTH + 2.0 * PADDING;
/// The pill the island grows out of when there is no notch.
pub const PILL_WIDTH: f64 = 200.0;
/// The pill's height on Windows and Linux. On a Mac it is the menu bar's height.
pub const PILL_HEIGHT: f64 = 32.0;
/// The menu bar's usual height, for a menu bar that hides itself and reports none.
pub const MENU_BAR_FALLBACK: f64 = 24.0;
/// Room the island leaves free below it at its tallest.
pub const BOTTOM_MARGIN: f64 = 40.0;

/// Window mode: v1's window size, and its minimum.
pub const WINDOW_SIZE: (f64, f64) = (420.0, 560.0);
pub const WINDOW_MIN_SIZE: (f64, f64) = (340.0, 400.0);

/// A tray click this soon after an open began is the second click of a double-click
/// (Windows' default double-click time): tray-icon reports a click on each mouse-up.
/// A focus loss this soon comes from that second click too.
pub const DOUBLE_CLICK: Duration = Duration::from_millis(500);
/// A tray click this soon after a close began caused that close: Windows delivers
/// the island's focus loss before the click.
pub const CLOSE_GUARD: Duration = Duration::from_millis(300);
/// How long the page has to save and close before the window is destroyed anyway.
pub const CLOSE_FALLBACK: Duration = Duration::from_millis(800);

/// How the page opens.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    /// Grows out of the notch, or a pill, at the top centre of the screen.
    Island,
    /// A normal window: when there is no tray, and on Linux under Wayland, where apps
    /// can't place their own windows.
    Window,
}

/// Which mode to use. `wayland_display` and `gdk_backend` are those environment
/// variables, if set.
pub fn mode_for(
    no_tray: bool,
    os: &str,
    wayland_display: Option<&str>,
    gdk_backend: Option<&str>,
) -> Mode {
    if no_tray || (os == "linux" && is_wayland(wayland_display, gdk_backend)) {
        Mode::Window
    } else {
        Mode::Island
    }
}

/// A Wayland session in which GTK uses Wayland: `WAYLAND_DISPLAY` is set and
/// `GDK_BACKEND` doesn't put `x11` first (it may list several, e.g. `x11,wayland`).
fn is_wayland(wayland_display: Option<&str>, gdk_backend: Option<&str>) -> bool {
    let wayland = wayland_display.is_some_and(|value| !value.trim().is_empty());
    let x11_first = gdk_backend
        .and_then(|value| value.split(',').next())
        .is_some_and(|first| first.trim() == "x11");
    wayland && !x11_first
}

/// What the page needs to draw the island (`get_state`).
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct IslandInfo {
    pub mode: Mode,
    /// The screen the island opens on has a camera notch (macOS 12+).
    pub has_notch: bool,
    /// The shape the island grows out of: the notch, or the pill when there is none.
    pub notch_w: f64,
    pub notch_h: f64,
    /// The menu bar's height on macOS; 0 elsewhere.
    pub menubar_h: f64,
    /// The tallest the window may get, padding included.
    pub max_h: f64,
}

impl IslandInfo {
    /// macOS: from the frame and visible frame of the screen the island opens on,
    /// and its notch, if it has one.
    pub fn cocoa(frame: Rect, visible: Rect, notch: Option<(f64, f64)>) -> Self {
        let menubar_h = menu_bar_height(frame, visible);
        let (notch_w, notch_h) = notch.unwrap_or((PILL_WIDTH, menubar_h));
        Self {
            mode: Mode::Island,
            has_notch: notch.is_some(),
            notch_w,
            notch_h,
            menubar_h,
            max_h: (frame.max_y() - visible.y - BOTTOM_MARGIN).max(notch_h + PADDING),
        }
    }

    /// Windows and X11: from the work area (physical px) of the monitor the island
    /// opens on.
    pub fn physical(work_area: PhysicalRect<i32, u32>, scale: f64) -> Self {
        let height = f64::from(work_area.size.height) / scale;
        Self {
            mode: Mode::Island,
            has_notch: false,
            notch_w: PILL_WIDTH,
            notch_h: PILL_HEIGHT,
            menubar_h: 0.0,
            max_h: (height - BOTTOM_MARGIN).max(PILL_HEIGHT + PADDING),
        }
    }

    /// Window mode: nothing to grow out of, and no resizing.
    pub fn window() -> Self {
        Self {
            mode: Mode::Window,
            has_notch: false,
            notch_w: 0.0,
            notch_h: 0.0,
            menubar_h: 0.0,
            max_h: 0.0,
        }
    }

    /// The window's width, collapsed or open: the open panel's, or the notch's if
    /// that is ever wider, plus the padding.
    pub fn window_width(&self) -> f64 {
        OPEN_WIDTH.max(self.notch_w + 2.0 * PADDING)
    }

    /// The window around the collapsed shape: already the open width, and the notch
    /// or pill's height plus the padding. Growing it then only moves its bottom edge,
    /// so a frame drawn before the page catches up can't shift the shape sideways.
    pub fn collapsed_size(&self) -> (f64, f64) {
        (self.window_width(), self.notch_h + PADDING)
    }

    /// The window height for the page's `requested` one: no shorter than the
    /// collapsed window, and no taller than the screen allows.
    pub fn clamp_height(&self, requested: f64) -> f64 {
        let min = self.collapsed_size().1;
        // `max` ignores NaN, so this never gives NaN.
        requested.max(min).min(self.max_h.max(min))
    }
}

/// A rectangle in Cocoa points: the origin is the bottom-left corner, y grows upwards.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

impl Rect {
    pub fn new(x: f64, y: f64, w: f64, h: f64) -> Self {
        Self { x, y, w, h }
    }

    pub fn max_y(&self) -> f64 {
        self.y + self.h
    }

    pub fn mid_x(&self) -> f64 {
        self.x + self.w / 2.0
    }

    /// Edges included, so a mouse on the last pixel row of a screen counts.
    pub fn contains(&self, x: f64, y: f64) -> bool {
        x >= self.x && x <= self.x + self.w && y >= self.y && y <= self.max_y()
    }
}

/// Where the island hangs from, kept while it is open so `island_resize` can keep
/// its top centre in place.
#[derive(Debug, Clone, Copy)]
pub enum Anchor {
    /// macOS: the screen's frame. The island hangs from the top centre of the screen,
    /// over the menu bar.
    Cocoa { screen: Rect },
    /// Windows and X11: the monitor's work area, in physical px. The island hangs
    /// from the top centre of the work area, so below a taskbar at the top.
    Physical {
        work_area: PhysicalRect<i32, u32>,
        scale: f64,
    },
}

/// Where an island about to open goes, and what its page is told.
#[derive(Debug, Clone, Copy)]
pub struct Placement {
    pub info: IslandInfo,
    pub anchor: Anchor,
}

/// The index of the first screen whose frame contains the point, else the first
/// screen. `None` without screens.
pub fn screen_at(frames: &[Rect], x: f64, y: f64) -> Option<usize> {
    if frames.is_empty() {
        return None;
    }
    Some(
        frames
            .iter()
            .position(|frame| frame.contains(x, y))
            .unwrap_or(0),
    )
}

/// The notch's size from what macOS 12+ reports for a screen: the safe area's top
/// inset is its height, and the menu-bar areas left and right of it leave its width.
/// `None` without a notch.
pub fn notch_size(frame_w: f64, safe_top: f64, left_w: f64, right_w: f64) -> Option<(f64, f64)> {
    let width = frame_w - left_w - right_w;
    (safe_top > 0.0 && left_w > 0.0 && right_w > 0.0 && width > 0.0).then_some((width, safe_top))
}

/// The menu bar's height on a screen: what its visible frame leaves free at the top.
/// A menu bar that hides itself leaves nothing; then it's the usual height.
pub fn menu_bar_height(frame: Rect, visible: Rect) -> f64 {
    let height = frame.max_y() - visible.max_y();
    if height > 0.0 {
        height
    } else {
        MENU_BAR_FALLBACK
    }
}

/// macOS: the window's frame for a `w` × `h` island on a screen: centred, touching
/// the top edge.
pub fn cocoa_frame(screen: Rect, w: f64, h: f64) -> Rect {
    Rect::new(screen.mid_x() - w / 2.0, screen.max_y() - h, w, h)
}

/// Windows and X11: the window's position and size, in physical px, for a `w` × `h`
/// island in a work area: centred, at its top.
pub fn physical_bounds(
    work_area: PhysicalRect<i32, u32>,
    scale: f64,
    w: f64,
    h: f64,
) -> (PhysicalPosition<i32>, PhysicalSize<u32>) {
    let size = PhysicalSize::new((w * scale).round() as u32, (h * scale).round() as u32);
    let spare = i64::from(work_area.size.width) - i64::from(size.width);
    let x = i64::from(work_area.position.x) + (spare / 2).max(0);
    (PhysicalPosition::new(x as i32, work_area.position.y), size)
}

/// Where the island is in its life.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Phase {
    /// No window.
    #[default]
    Closed,
    /// The window is being built, or its page is loading. It is still hidden.
    Opening,
    /// Shown.
    Open,
    /// The page was asked to close. The window goes when the page closes it, or
    /// after [`CLOSE_FALLBACK`].
    Closing,
}

/// What the window glue does after a transition.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    Nothing,
    /// Build the island for this open (its epoch).
    Open(u64),
    /// Bring the open island to the front.
    Focus,
    /// Tell the page to close (`island-close`), and destroy the window if it is still
    /// there after [`CLOSE_FALLBACK`] and this close (its epoch) is still going.
    Close(u64),
}

/// The island's state machine (PLAN §5.1 "States"), plus what the open island needs.
/// Pure: the caller passes the time, and acts on the [`Step`] it gets back.
#[derive(Debug, Clone, Default)]
pub struct Island {
    phase: Phase,
    /// Counts opens, so a late callback or timer can tell it belongs to an earlier
    /// island.
    epoch: u64,
    opened_at: Option<Instant>,
    close_began_at: Option<Instant>,
    /// Open again once the closing island is gone.
    reopen: bool,
    /// What the page is told while the island exists.
    pub info: Option<IslandInfo>,
    /// Where it hangs from (island mode only).
    pub anchor: Option<Anchor>,
    built_at: Option<Instant>,
    loaded_at: Option<Instant>,
    sized: bool,
}

impl Island {
    pub fn phase(&self) -> Phase {
        self.phase
    }

    /// A left-click on the tray icon (macOS, Windows).
    pub fn toggle(&mut self, now: Instant) -> Step {
        match self.phase {
            Phase::Opening if self.since_open(now) < DOUBLE_CLICK => Step::Nothing,
            // The second click of a double-click: it may have taken the focus away.
            Phase::Open if self.since_open(now) < DOUBLE_CLICK => Step::Focus,
            Phase::Opening | Phase::Open => self.begin_close(now),
            Phase::Closing => Step::Nothing,
            Phase::Closed
                if self
                    .close_began_at
                    .is_some_and(|began| now.saturating_duration_since(began) < CLOSE_GUARD) =>
            {
                Step::Nothing
            }
            Phase::Closed => self.begin_open(now),
        }
    }

    /// The menu's *Open*, the single-instance handover and the no-tray fallback.
    pub fn open_main(&mut self, now: Instant) -> Step {
        match self.phase {
            // It shows and takes the focus once its page has loaded.
            Phase::Opening => Step::Nothing,
            Phase::Open => Step::Focus,
            Phase::Closing => {
                self.reopen = true;
                Step::Nothing
            }
            Phase::Closed => self.begin_open(now),
        }
    }

    /// The island lost the focus, or macOS saw a click outside it. Ignored right after
    /// an open: that is the second click of a double-click on the tray icon.
    pub fn focus_lost(&mut self, now: Instant) -> Step {
        match self.phase {
            Phase::Opening | Phase::Open if self.since_open(now) >= DOUBLE_CLICK => {
                self.begin_close(now)
            }
            _ => Step::Nothing,
        }
    }

    /// The window was asked to close: by the page (Esc, the close button, …) or by the
    /// OS. Returns whether to let it close now, and what to do. An island that isn't
    /// closing yet starts its close instead, so the page can save and animate.
    pub fn close_requested(&mut self, now: Instant) -> (bool, Step) {
        match self.phase {
            Phase::Opening | Phase::Open => (false, self.begin_close(now)),
            Phase::Closing | Phase::Closed => (true, Step::Nothing),
        }
    }

    /// The window of this open was built.
    pub fn built(&mut self, epoch: u64, now: Instant) {
        if self.epoch == epoch {
            self.built_at = Some(now);
        }
    }

    /// Building the window of this open failed.
    pub fn failed(&mut self, epoch: u64) {
        if self.epoch == epoch && self.phase == Phase::Opening {
            self.phase = Phase::Closed;
            self.info = None;
            self.anchor = None;
        }
    }

    /// The page of this open loaded. Returns whether to show the window: not when
    /// it began closing meanwhile, or when it's a later load of a page already shown.
    pub fn loaded(&mut self, epoch: u64, now: Instant) -> bool {
        if self.epoch == epoch && self.phase == Phase::Opening {
            self.phase = Phase::Open;
            self.loaded_at = Some(now);
            true
        } else {
            false
        }
    }

    /// The window is gone. Opens again if that was asked for while it closed.
    pub fn destroyed(&mut self, now: Instant) -> Step {
        self.phase = Phase::Closed;
        self.info = None;
        self.anchor = None;
        if std::mem::take(&mut self.reopen) {
            self.begin_open(now)
        } else {
            Step::Nothing
        }
    }

    /// Whether the fallback timer of the close `epoch` should destroy the window.
    pub fn close_overdue(&self, epoch: u64) -> bool {
        self.phase == Phase::Closing && self.epoch == epoch
    }

    /// For stderr, once the window is shown: how long the open took.
    pub fn shown_line(&self, now: Instant) -> Option<String> {
        let (start, built, loaded) = (self.opened_at?, self.built_at?, self.loaded_at?);
        let ms = |from: Instant, to: Instant| to.saturating_duration_since(from).as_millis();
        Some(format!(
            "island: shown {} ms after it was asked for (window built in {} ms, page loaded \
             in {} ms, shown in {} ms)",
            ms(start, now),
            ms(start, built),
            ms(built, loaded),
            ms(loaded, now)
        ))
    }

    /// For stderr, the first time the page sizes the island to its content: when the
    /// devices became visible.
    pub fn sized_line(&mut self, now: Instant) -> Option<String> {
        // The page may size itself before its load event marks the island shown.
        if self.sized || !matches!(self.phase, Phase::Opening | Phase::Open) {
            return None;
        }
        self.sized = true;
        let start = self.opened_at?;
        Some(format!(
            "island: sized to its content {} ms after it was asked for",
            now.saturating_duration_since(start).as_millis()
        ))
    }

    fn since_open(&self, now: Instant) -> Duration {
        self.opened_at.map_or(Duration::MAX, |opened| {
            now.saturating_duration_since(opened)
        })
    }

    fn begin_open(&mut self, now: Instant) -> Step {
        self.phase = Phase::Opening;
        self.epoch += 1;
        self.opened_at = Some(now);
        self.reopen = false;
        self.built_at = None;
        self.loaded_at = None;
        self.sized = false;
        Step::Open(self.epoch)
    }

    /// Only called from Opening or Open, so a close starts once.
    fn begin_close(&mut self, now: Instant) -> Step {
        self.phase = Phase::Closing;
        self.close_began_at = Some(now);
        Step::Close(self.epoch)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    fn area(x: i32, y: i32, w: u32, h: u32) -> PhysicalRect<i32, u32> {
        PhysicalRect {
            position: PhysicalPosition::new(x, y),
            size: PhysicalSize::new(w, h),
        }
    }

    /// An island opened at `t0` whose page loaded, so it's shown.
    fn shown_island(t0: Instant) -> Island {
        let mut island = Island::default();
        assert_eq!(island.toggle(t0), Step::Open(1));
        island.built(1, t0 + ms(50));
        assert!(island.loaded(1, t0 + ms(200)));
        assert_eq!(island.phase(), Phase::Open);
        island
    }

    // ---- mode ----

    #[test]
    fn island_mode_unless_there_is_no_tray_or_wayland() {
        assert_eq!(mode_for(false, "macos", None, None), Mode::Island);
        assert_eq!(mode_for(false, "windows", None, None), Mode::Island);
        assert_eq!(mode_for(false, "linux", None, None), Mode::Island);
        assert_eq!(mode_for(true, "macos", None, None), Mode::Window);
        assert_eq!(mode_for(true, "linux", None, Some("x11")), Mode::Window);
    }

    #[test]
    fn wayland_means_window_mode_unless_gtk_is_told_to_use_x11() {
        let linux = |display, backend| mode_for(false, "linux", display, backend);
        assert_eq!(linux(Some("wayland-0"), None), Mode::Window);
        assert_eq!(linux(Some("wayland-0"), Some("wayland")), Mode::Window);
        assert_eq!(linux(Some("wayland-0"), Some("wayland,x11")), Mode::Window);
        assert_eq!(linux(Some("wayland-0"), Some("x11")), Mode::Island);
        assert_eq!(
            linux(Some("wayland-0"), Some(" x11 ,wayland")),
            Mode::Island
        );
        assert_eq!(linux(Some(""), None), Mode::Island);
        assert_eq!(linux(None, Some("wayland")), Mode::Island);
        // The variables only matter on Linux.
        assert_eq!(
            mode_for(false, "windows", Some("wayland-0"), None),
            Mode::Island
        );
    }

    // ---- what the page is told ----

    #[test]
    fn a_notch_mac_grows_out_of_its_notch() {
        let frame = Rect::new(0.0, 0.0, 1512.0, 982.0);
        let visible = Rect::new(0.0, 70.0, 1512.0, 875.0);
        let info = IslandInfo::cocoa(frame, visible, Some((185.0, 32.0)));
        assert!(info.has_notch);
        assert_eq!((info.notch_w, info.notch_h), (185.0, 32.0));
        assert_eq!(info.menubar_h, 37.0);
        // From the top of the screen down to the Dock, less the margin.
        assert_eq!(info.max_h, 982.0 - 70.0 - 40.0);
        assert_eq!(info.collapsed_size(), (OPEN_WIDTH, 32.0 + 24.0));
    }

    #[test]
    fn the_collapsed_window_is_never_narrower_than_the_notch() {
        let frame = Rect::new(0.0, 0.0, 1512.0, 982.0);
        let visible = Rect::new(0.0, 70.0, 1512.0, 875.0);
        let wide = IslandInfo::cocoa(frame, visible, Some((500.0, 32.0)));
        assert_eq!(wide.collapsed_size(), (500.0 + 48.0, 56.0));
    }

    #[test]
    fn a_mac_without_a_notch_grows_out_of_a_pill_as_tall_as_the_menu_bar() {
        let frame = Rect::new(0.0, 0.0, 1440.0, 900.0);
        let visible = Rect::new(0.0, 0.0, 1440.0, 876.0);
        let info = IslandInfo::cocoa(frame, visible, None);
        assert!(!info.has_notch);
        assert_eq!(
            (info.notch_w, info.notch_h, info.menubar_h),
            (200.0, 24.0, 24.0)
        );
    }

    #[test]
    fn windows_and_linux_grow_out_of_a_pill() {
        let info = IslandInfo::physical(area(0, 0, 2880, 1728), 1.5);
        assert_eq!(info.mode, Mode::Island);
        assert!(!info.has_notch);
        assert_eq!(
            (info.notch_w, info.notch_h, info.menubar_h),
            (200.0, 32.0, 0.0)
        );
        assert_eq!(info.max_h, 1728.0 / 1.5 - 40.0);
    }

    #[test]
    fn the_info_serializes_for_the_page() {
        let json = serde_json::to_value(IslandInfo::window()).unwrap();
        assert_eq!(
            json,
            serde_json::json!({
                "mode": "window", "hasNotch": false, "notchW": 0.0, "notchH": 0.0,
                "menubarH": 0.0, "maxH": 0.0
            })
        );
    }

    #[test]
    fn heights_are_clamped_to_the_screen_and_the_collapsed_window() {
        let info = IslandInfo::physical(area(0, 0, 1920, 1040), 1.0);
        assert_eq!(info.clamp_height(300.0), 300.0);
        assert_eq!(info.clamp_height(5000.0), 1000.0);
        assert_eq!(info.clamp_height(10.0), 56.0);
        assert_eq!(info.clamp_height(-1.0), 56.0);
        assert_eq!(info.clamp_height(f64::NAN), 56.0);
        // A tiny screen still gets the collapsed window.
        let tiny = IslandInfo::physical(area(0, 0, 800, 60), 1.0);
        assert_eq!(tiny.clamp_height(300.0), 56.0);
    }

    // ---- geometry ----

    #[test]
    fn notch_geometry_comes_from_the_safe_area_and_the_menu_bar_areas() {
        assert_eq!(notch_size(1512.0, 32.0, 662.0, 662.0), Some((188.0, 32.0)));
        assert_eq!(notch_size(1440.0, 0.0, 0.0, 0.0), None);
        // A top inset without menu-bar areas beside it isn't a notch.
        assert_eq!(notch_size(1440.0, 24.0, 0.0, 0.0), None);
        assert_eq!(notch_size(1440.0, 24.0, 800.0, 800.0), None);
    }

    #[test]
    fn a_hidden_menu_bar_falls_back_to_the_usual_height() {
        let frame = Rect::new(0.0, 0.0, 1440.0, 900.0);
        assert_eq!(
            menu_bar_height(frame, Rect::new(0.0, 0.0, 1440.0, 875.0)),
            25.0
        );
        assert_eq!(menu_bar_height(frame, frame), 24.0);
    }

    #[test]
    fn the_screen_under_the_mouse_is_picked_edges_included() {
        let screens = [
            Rect::new(0.0, 0.0, 1512.0, 982.0),
            Rect::new(1512.0, 0.0, 1920.0, 1080.0),
        ];
        assert_eq!(screen_at(&screens, 100.0, 100.0), Some(0));
        assert_eq!(screen_at(&screens, 2000.0, 1080.0), Some(1));
        // On the shared edge, the first screen wins.
        assert_eq!(screen_at(&screens, 1512.0, 500.0), Some(0));
        // Nowhere (e.g. in a gap between screens): the first screen.
        assert_eq!(screen_at(&screens, 9000.0, 9000.0), Some(0));
        assert_eq!(screen_at(&[], 0.0, 0.0), None);
    }

    #[test]
    fn the_cocoa_frame_hangs_from_the_top_centre_of_the_screen() {
        let main = Rect::new(0.0, 0.0, 1512.0, 982.0);
        assert_eq!(
            cocoa_frame(main, 468.0, 300.0),
            Rect::new(522.0, 682.0, 468.0, 300.0)
        );
        // A screen above and to the left of the main one.
        let above = Rect::new(-400.0, 982.0, 1920.0, 1080.0);
        assert_eq!(
            cocoa_frame(above, 468.0, 300.0),
            Rect::new(326.0, 1762.0, 468.0, 300.0)
        );
    }

    #[test]
    fn physical_bounds_hang_from_the_top_centre_of_the_work_area() {
        let (pos, size) = physical_bounds(area(0, 0, 1920, 1040), 1.0, 468.0, 300.0);
        assert_eq!((pos.x, pos.y, size.width, size.height), (726, 0, 468, 300));
        // 150 %: the size scales, and it stays centred.
        let (pos, size) = physical_bounds(area(0, 0, 1920, 1040), 1.5, 468.0, 300.0);
        assert_eq!((pos.x, pos.y, size.width, size.height), (609, 0, 702, 450));
        // A taskbar at the top: the work area starts below it.
        let (pos, _) = physical_bounds(area(0, 48, 1920, 1032), 1.0, 468.0, 300.0);
        assert_eq!((pos.x, pos.y), (726, 48));
        // A monitor left of the primary one.
        let (pos, _) = physical_bounds(area(-1920, 0, 1920, 1080), 1.0, 468.0, 300.0);
        assert_eq!(pos.x, -1920 + 726);
        // Wider than the work area: it starts at its left edge.
        let (pos, _) = physical_bounds(area(100, 0, 400, 600), 1.0, 468.0, 300.0);
        assert_eq!(pos.x, 100);
    }

    // ---- states ----

    #[test]
    fn a_tray_click_opens_and_a_later_one_closes() {
        let t0 = Instant::now();
        let mut island = shown_island(t0);
        assert_eq!(island.toggle(t0 + ms(2000)), Step::Close(1));
        assert_eq!(island.phase(), Phase::Closing);
        assert!(island.close_overdue(1));
        assert_eq!(island.destroyed(t0 + ms(2300)), Step::Nothing);
        assert_eq!(island.phase(), Phase::Closed);
        assert!(!island.close_overdue(1));
    }

    #[test]
    fn the_second_click_of_a_double_click_is_ignored() {
        let t0 = Instant::now();
        let mut island = Island::default();
        assert_eq!(island.toggle(t0), Step::Open(1));
        // Still loading: nothing to do, it shows and takes the focus once loaded.
        assert_eq!(island.toggle(t0 + ms(150)), Step::Nothing);
        assert_eq!(island.phase(), Phase::Opening);

        // Already shown: the second click took the focus away, so take it back.
        let mut island = shown_island(t0);
        assert_eq!(island.toggle(t0 + ms(499)), Step::Focus);
        assert_eq!(island.phase(), Phase::Open);
        assert_eq!(island.toggle(t0 + ms(500)), Step::Close(1));
    }

    #[test]
    fn a_click_that_already_closed_the_island_doesnt_reopen_it() {
        let t0 = Instant::now();
        let mut island = shown_island(t0);
        // Windows: the click on the tray icon takes the focus first…
        assert_eq!(island.focus_lost(t0 + ms(5000)), Step::Close(1));
        // …then reports the click, while the island is closing or already gone.
        assert_eq!(island.toggle(t0 + ms(5100)), Step::Nothing);
        island.destroyed(t0 + ms(5150));
        assert_eq!(island.toggle(t0 + ms(5299)), Step::Nothing);
        // A later click opens it again.
        assert_eq!(island.toggle(t0 + ms(5300)), Step::Open(2));
    }

    #[test]
    fn losing_the_focus_closes_it_once() {
        let t0 = Instant::now();
        let mut island = shown_island(t0);
        // Right after the open: the second click of a double-click.
        assert_eq!(island.focus_lost(t0 + ms(300)), Step::Nothing);
        assert_eq!(island.phase(), Phase::Open);
        assert_eq!(island.focus_lost(t0 + ms(800)), Step::Close(1));
        // Idempotent: a second trigger doesn't start another close.
        assert_eq!(island.focus_lost(t0 + ms(850)), Step::Nothing);
        assert_eq!(island.toggle(t0 + ms(2000)), Step::Nothing);
        assert_eq!(island.close_requested(t0 + ms(900)), (true, Step::Nothing));
    }

    #[test]
    fn a_close_request_starts_the_close_and_the_second_one_closes() {
        let t0 = Instant::now();
        let mut island = shown_island(t0);
        // Esc in the page: prevent the close, let the page save and animate.
        assert_eq!(
            island.close_requested(t0 + ms(100)),
            (false, Step::Close(1))
        );
        // The page closes its window when it's done.
        assert_eq!(island.close_requested(t0 + ms(400)), (true, Step::Nothing));
        // No island known: let it close.
        let mut closed = Island::default();
        assert_eq!(closed.close_requested(t0), (true, Step::Nothing));
    }

    #[test]
    fn open_from_the_menu_focuses_or_opens_or_waits_for_the_close() {
        let t0 = Instant::now();
        let mut island = Island::default();
        assert_eq!(island.open_main(t0), Step::Open(1));
        assert_eq!(island.open_main(t0 + ms(10)), Step::Nothing);
        assert!(island.loaded(1, t0 + ms(200)));
        assert_eq!(island.open_main(t0 + ms(300)), Step::Focus);

        // While closing: open again once the window is gone.
        assert_eq!(island.focus_lost(t0 + ms(1000)), Step::Close(1));
        assert_eq!(island.open_main(t0 + ms(1010)), Step::Nothing);
        assert_eq!(island.destroyed(t0 + ms(1300)), Step::Open(2));
        assert_eq!(island.phase(), Phase::Opening);
        // The menu ignores the tray's close guard.
        let mut island = shown_island(t0);
        island.toggle(t0 + ms(1000));
        island.destroyed(t0 + ms(1050));
        assert_eq!(island.open_main(t0 + ms(1100)), Step::Open(2));
    }

    #[test]
    fn a_page_that_loads_while_closing_stays_hidden() {
        let t0 = Instant::now();
        let mut island = Island::default();
        assert_eq!(island.toggle(t0), Step::Open(1));
        // A slow cold start: the user clicks again before the page loaded.
        assert_eq!(island.toggle(t0 + ms(900)), Step::Close(1));
        assert!(!island.loaded(1, t0 + ms(1000)));
        assert_eq!(island.phase(), Phase::Closing);
    }

    #[test]
    fn late_callbacks_of_an_earlier_island_are_ignored() {
        let t0 = Instant::now();
        let mut island = shown_island(t0);
        island.toggle(t0 + ms(1000));
        island.destroyed(t0 + ms(1100));
        assert_eq!(island.toggle(t0 + ms(1500)), Step::Open(2));
        // The first island's fallback timer and page load must not touch the second.
        assert!(!island.close_overdue(1));
        assert!(!island.loaded(1, t0 + ms(1600)));
        assert!(island.loaded(2, t0 + ms(1700)));
        // A reload of a page already shown doesn't show it again.
        assert!(!island.loaded(2, t0 + ms(1800)));
    }

    #[test]
    fn a_failed_build_returns_to_closed() {
        let t0 = Instant::now();
        let mut island = Island::default();
        assert_eq!(island.toggle(t0), Step::Open(1));
        island.info = Some(IslandInfo::window());
        island.failed(1);
        assert_eq!(island.phase(), Phase::Closed);
        assert_eq!(island.info, None);
        assert_eq!(island.toggle(t0 + ms(10)), Step::Open(2));
    }

    #[test]
    fn the_window_going_away_clears_what_the_page_was_told() {
        let t0 = Instant::now();
        let mut island = shown_island(t0);
        island.info = Some(IslandInfo::window());
        island.anchor = Some(Anchor::Cocoa {
            screen: Rect::new(0.0, 0.0, 10.0, 10.0),
        });
        // The OS closed it without asking.
        island.destroyed(t0 + ms(1000));
        assert_eq!(island.info, None);
        assert!(island.anchor.is_none());
    }

    #[test]
    fn opens_are_timed() {
        let t0 = Instant::now();
        let mut island = shown_island(t0);
        assert_eq!(
            island.shown_line(t0 + ms(210)).unwrap(),
            "island: shown 210 ms after it was asked for (window built in 50 ms, page loaded \
             in 150 ms, shown in 10 ms)"
        );
        assert_eq!(
            island.sized_line(t0 + ms(320)).unwrap(),
            "island: sized to its content 320 ms after it was asked for"
        );
        // Only the first resize of each open.
        assert_eq!(island.sized_line(t0 + ms(900)), None);
    }
}
