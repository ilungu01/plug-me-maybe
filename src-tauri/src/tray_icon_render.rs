//! Draws the tray's plug glyph into an RGBA buffer, without image crates.
//!
//! The plug (two prongs, a body, a neck and a short cable) sits on a 16-unit grid and is
//! drawn from signed distances, so its edges are anti-aliased at any size. Its edges lie
//! on whole units, which keeps them sharp at 16 px and on the macOS canvas.
//! - macOS gets a template image: only its alpha counts, and the menu bar tints it for
//!   light and dark mode. Low cuts a dot into the lower-right corner and critical an
//!   exclamation badge; a problem halves the alpha.
//! - Windows and Linux get colours that read on light and dark bars: a white body with a
//!   dark outline. Low and critical add an amber or red dot; a problem greys the body.

/// What the icon says; [`IconKey`] adds how it is drawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum IconState {
    /// Nothing to report: all fine, nothing connected, or nothing read yet.
    Ok,
    Low,
    Critical,
    /// Every source failed, so nothing is known.
    Problem,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum IconMode {
    /// Alpha only; the system colours it (macOS).
    Template,
    /// Readable on light and dark bars (Windows, Linux).
    Color,
}

impl IconMode {
    /// This OS's mode.
    pub const NATIVE: Self = if cfg!(target_os = "macos") {
        Self::Template
    } else {
        Self::Color
    };
}

/// Everything that changes the drawn icon: the tray redraws only when it changes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct IconKey {
    pub state: IconState,
    /// The canvas height in px; a colour icon is square.
    pub size: u32,
    pub mode: IconMode,
}

/// The macOS canvas height. Tauri hands the image over at 1 px per pt and tray-icon
/// shows it 22 pt tall, so 44 px stays sharp on Retina screens.
pub const TEMPLATE_HEIGHT: u32 = 44;
/// Linux tray icons; the tray host scales them.
pub const LINUX_SIZE: u32 = 32;

/// Windows' small-icon size at a monitor `scale`: 16 px at 100 %, 20 at 125 %, …
pub fn windows_size(scale: f64) -> u32 {
    // A NaN or negative scale becomes 0 here, then 16.
    ((16.0 * scale).round() as u32).clamp(16, 256)
}

/// The side where a part joins a wider one. Its white core runs on into that part's,
/// so the outline traces only the outside of the plug.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Join {
    None,
    Top,
    Bottom,
}

/// A rounded rectangle in grid units, y down.
#[derive(Debug, Clone, Copy)]
struct Part {
    x0: f32,
    y0: f32,
    x1: f32,
    y1: f32,
    r: f32,
    join: Join,
}

const fn part(x0: f32, y0: f32, x1: f32, y1: f32, r: f32, join: Join) -> Part {
    Part {
        x0,
        y0,
        x1,
        y1,
        r,
        join,
    }
}

/// The plug, symmetric about x = 7.5 so the lower-right corner is left to the badge.
const PLUG: [Part; 5] = [
    part(3.0, 1.0, 6.0, 6.0, 1.0, Join::Bottom), // left prong
    part(9.0, 1.0, 12.0, 6.0, 1.0, Join::Bottom), // right prong
    part(2.0, 5.0, 13.0, 11.0, 2.0, Join::None), // body
    part(5.0, 10.0, 10.0, 13.0, 1.0, Join::Top), // neck
    part(6.0, 12.0, 9.0, 16.0, 1.0, Join::Top),  // cable
];

/// A circle in grid units.
#[derive(Debug, Clone, Copy)]
struct Disc {
    cx: f32,
    cy: f32,
    r: f32,
}

/// The template's low dot and critical badge share a centre beside the body's corner,
/// clear of the cable.
const TEMPLATE_DOT: Disc = Disc {
    cx: 13.0,
    cy: 11.5,
    r: 2.0,
};
const TEMPLATE_BADGE: Disc = Disc {
    cx: 13.0,
    cy: 11.5,
    r: 3.0,
};
/// The gap cut out of the plug around either: 1 pt on the macOS canvas.
const TEMPLATE_GAP: f32 = 1.0;
/// The "!" knocked out of the badge: a bar and a dot, centred in it.
const BANG: [Part; 2] = [
    part(12.5, 9.5, 13.5, 11.5, 0.5, Join::None),
    part(12.5, 12.5, 13.5, 13.5, 0.25, Join::None),
];
/// The colour icon's dot, its outline included; whole units at 16 px.
const COLOR_DOT: Disc = Disc {
    cx: 12.5,
    cy: 12.5,
    r: 3.5,
};

type Rgb = [f32; 3];
const OUTLINE: Rgb = rgb(0x1F2430);
const BODY: Rgb = rgb(0xFFFFFF);
const PROBLEM_BODY: Rgb = rgb(0x8A8F98);
const LOW: Rgb = rgb(0xE0A100);
const CRITICAL: Rgb = rgb(0xD64541);

const fn rgb(hex: u32) -> Rgb {
    [
        ((hex >> 16) & 0xFF) as f32,
        ((hex >> 8) & 0xFF) as f32,
        (hex & 0xFF) as f32,
    ]
}

/// A drawn icon: straight (not premultiplied) RGBA, row by row.
#[derive(Debug, Clone, PartialEq)]
pub struct Icon {
    pub rgba: Vec<u8>,
    pub width: u32,
    pub height: u32,
}

/// Where the grid lands on a canvas.
struct Layout {
    width: u32,
    height: u32,
    /// Pixels per unit.
    k: f32,
    /// The glyph box's top edge, in px.
    top: f32,
}

impl Layout {
    fn new(key: IconKey) -> Self {
        let size = key.size.max(1);
        match key.mode {
            // 22 units tall: the 16-unit glyph box with 3 units above and below it, and
            // only as wide as the box (the badge reaches its right edge).
            IconMode::Template => {
                let k = size as f32 / 22.0;
                Self {
                    width: (16.0 * k).round().max(1.0) as u32,
                    height: size,
                    k,
                    top: 3.0 * k,
                }
            }
            IconMode::Color => Self {
                width: size,
                height: size,
                k: size as f32 / 16.0,
                top: 0.0,
            },
        }
    }

    /// A part's edges in px, snapped to whole pixels: `[x0, y0, x1, y1]`.
    fn edges(&self, p: &Part) -> [f32; 4] {
        [
            (p.x0 * self.k).round(),
            (self.top + p.y0 * self.k).round(),
            (p.x1 * self.k).round(),
            (self.top + p.y1 * self.k).round(),
        ]
    }

    fn rect(&self, p: &Part) -> RoundRect {
        let [x0, y0, x1, y1] = self.edges(p);
        RoundRect::new(x0, y0, x1, y1, p.r * self.k)
    }

    /// A part's white core: `stroke` px in from its edges, and as far past the side
    /// where it joins a wider part, so the cores make one shape.
    fn core(&self, p: &Part, stroke: f32) -> RoundRect {
        let [x0, y0, x1, y1] = self.edges(p);
        let (top, bottom) = match p.join {
            Join::None => (stroke, stroke),
            Join::Top => (-stroke, stroke),
            Join::Bottom => (stroke, -stroke),
        };
        RoundRect::new(
            x0 + stroke,
            y0 + top,
            x1 - stroke,
            y1 - bottom,
            (p.r * self.k - stroke).max(0.0),
        )
    }

    fn circle(&self, d: Disc) -> Circle {
        Circle {
            cx: d.cx * self.k,
            cy: self.top + d.cy * self.k,
            r: d.r * self.k,
        }
    }
}

/// Draws the icon for `key`.
pub fn render(key: IconKey) -> Icon {
    let layout = Layout::new(key);
    let plug: Vec<RoundRect> = PLUG.iter().map(|p| layout.rect(p)).collect();
    let mut rgba = Vec::with_capacity((layout.width * layout.height * 4) as usize);

    match key.mode {
        IconMode::Template => {
            let fade = if key.state == IconState::Problem {
                0.5
            } else {
                1.0
            };
            let gap = TEMPLATE_GAP * layout.k;
            let bang: Vec<RoundRect> = BANG.iter().map(|p| layout.rect(p)).collect();
            let badge = match key.state {
                IconState::Low => Some((layout.circle(TEMPLATE_DOT), &[][..])),
                IconState::Critical => Some((layout.circle(TEMPLATE_BADGE), &bang[..])),
                IconState::Ok | IconState::Problem => None,
            };
            for_each_pixel(&layout, |x, y| {
                let mut alpha = coverage(union(&plug, x, y)) * fade;
                if let Some((circle, knockout)) = badge {
                    let d = circle.sdf(x, y);
                    // The cut: everything within the gap around the badge.
                    alpha *= 1.0 - coverage(d - gap);
                    let mark = coverage(d) * (1.0 - coverage(union(knockout, x, y)));
                    alpha = alpha.max(mark);
                }
                rgba.extend_from_slice(&[0, 0, 0, (alpha * 255.0).round() as u8]);
            });
        }
        IconMode::Color => {
            let stroke = layout.k.floor().max(1.0);
            let core: Vec<RoundRect> = PLUG.iter().map(|p| layout.core(p, stroke)).collect();
            let body = if key.state == IconState::Problem {
                PROBLEM_BODY
            } else {
                BODY
            };
            let dot = match key.state {
                IconState::Low => Some(LOW),
                IconState::Critical => Some(CRITICAL),
                IconState::Ok | IconState::Problem => None,
            }
            .map(|color| (layout.circle(COLOR_DOT), color));
            for_each_pixel(&layout, |x, y| {
                let mut pixel = Pixel::default();
                pixel.paint(OUTLINE, coverage(union(&plug, x, y)));
                pixel.paint(body, coverage(union(&core, x, y)));
                if let Some((circle, color)) = dot {
                    let d = circle.sdf(x, y);
                    pixel.paint(OUTLINE, coverage(d));
                    pixel.paint(color, coverage(d + stroke));
                }
                rgba.extend_from_slice(&pixel.to_rgba());
            });
        }
    }

    Icon {
        rgba,
        width: layout.width,
        height: layout.height,
    }
}

/// Calls `f` with the centre of every pixel, row by row.
fn for_each_pixel(layout: &Layout, mut f: impl FnMut(f32, f32)) {
    for y in 0..layout.height {
        for x in 0..layout.width {
            f(x as f32 + 0.5, y as f32 + 0.5);
        }
    }
}

/// The signed distance to the union of `shapes`: negative inside.
fn union(shapes: &[RoundRect], x: f32, y: f32) -> f32 {
    shapes
        .iter()
        .map(|s| s.sdf(x, y))
        .fold(f32::INFINITY, f32::min)
}

/// Fraction of a pixel covered by a shape, from the signed distance at its centre.
fn coverage(sdf: f32) -> f32 {
    (0.5 - sdf).clamp(0.0, 1.0)
}

/// Premultiplied colour accumulator for "paint over" compositing.
#[derive(Default)]
struct Pixel {
    rgb: Rgb,
    alpha: f32,
}

impl Pixel {
    fn paint(&mut self, color: Rgb, coverage: f32) {
        if coverage <= 0.0 {
            return;
        }
        for (dst, src) in self.rgb.iter_mut().zip(color) {
            *dst = src * coverage + *dst * (1.0 - coverage);
        }
        self.alpha = coverage + self.alpha * (1.0 - coverage);
    }

    fn to_rgba(&self) -> [u8; 4] {
        if self.alpha <= 0.0 {
            return [0; 4];
        }
        let c = |v: f32| (v / self.alpha).round().clamp(0.0, 255.0) as u8;
        [
            c(self.rgb[0]),
            c(self.rgb[1]),
            c(self.rgb[2]),
            (self.alpha * 255.0).round() as u8,
        ]
    }
}

/// An axis-aligned rounded rectangle in pixel units.
#[derive(Debug, Clone, Copy)]
struct RoundRect {
    cx: f32,
    cy: f32,
    hw: f32,
    hh: f32,
    r: f32,
}

impl RoundRect {
    fn new(x0: f32, y0: f32, x1: f32, y1: f32, r: f32) -> Self {
        Self {
            cx: (x0 + x1) / 2.0,
            cy: (y0 + y1) / 2.0,
            hw: (x1 - x0) / 2.0,
            hh: (y1 - y0) / 2.0,
            r,
        }
    }

    /// Signed distance from the edge: negative inside. An empty rectangle (a core at a
    /// size too small for one) is outside everywhere.
    fn sdf(&self, x: f32, y: f32) -> f32 {
        if self.hw <= 0.0 || self.hh <= 0.0 {
            return f32::INFINITY;
        }
        let r = self.r.min(self.hw).min(self.hh);
        let qx = (x - self.cx).abs() - self.hw + r;
        let qy = (y - self.cy).abs() - self.hh + r;
        qx.max(0.0).hypot(qy.max(0.0)) + qx.max(qy).min(0.0) - r
    }
}

#[derive(Debug, Clone, Copy)]
struct Circle {
    cx: f32,
    cy: f32,
    r: f32,
}

impl Circle {
    fn sdf(&self, x: f32, y: f32) -> f32 {
        (x - self.cx).hypot(y - self.cy) - self.r
    }
}

/// Rendered icons kept in [`IconCache`]: four states, at one or two sizes.
const CACHE_CAP: usize = 8;

/// A small most-recently-added cache of drawn icons. Drawing is cheap, but the tray
/// only ever cycles through a handful of them.
#[derive(Default)]
pub struct IconCache {
    entries: Vec<(IconKey, Icon)>,
    renders: u32,
}

impl IconCache {
    pub fn get(&mut self, key: IconKey) -> &Icon {
        let index = match self.entries.iter().position(|(k, _)| *k == key) {
            Some(i) => i,
            None => {
                self.renders += 1;
                if self.entries.len() == CACHE_CAP {
                    self.entries.remove(0);
                }
                self.entries.push((key, render(key)));
                self.entries.len() - 1
            }
        };
        &self.entries[index].1
    }

    /// How many icons were actually drawn (cache misses).
    pub fn renders(&self) -> u32 {
        self.renders
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const STATES: [IconState; 4] = [
        IconState::Ok,
        IconState::Low,
        IconState::Critical,
        IconState::Problem,
    ];
    /// Windows at 100 % to 300 %, and Linux.
    const COLOR_SIZES: [u32; 8] = [16, 20, 24, 28, 32, 36, 40, 48];

    fn template(state: IconState) -> Icon {
        render(IconKey {
            state,
            size: TEMPLATE_HEIGHT,
            mode: IconMode::Template,
        })
    }

    fn color(state: IconState, size: u32) -> Icon {
        render(IconKey {
            state,
            size,
            mode: IconMode::Color,
        })
    }

    fn pixel(icon: &Icon, x: u32, y: u32) -> [u8; 4] {
        let i = ((y * icon.width + x) * 4) as usize;
        icon.rgba[i..i + 4].try_into().unwrap()
    }

    /// The pixel under the grid point `(u, v)`.
    fn at(icon: &Icon, mode: IconMode, u: f32, v: f32) -> [u8; 4] {
        let layout = Layout::new(IconKey {
            state: IconState::Ok,
            size: icon.height,
            mode,
        });
        pixel(
            icon,
            (u * layout.k) as u32,
            (layout.top + v * layout.k) as u32,
        )
    }

    fn alphas(icon: &Icon) -> impl Iterator<Item = u8> + '_ {
        icon.rgba.iter().skip(3).step_by(4).copied()
    }

    const fn opaque(c: Rgb) -> [u8; 4] {
        [c[0] as u8, c[1] as u8, c[2] as u8, 255]
    }

    #[test]
    fn canvases_have_the_planned_sizes() {
        for state in STATES {
            let icon = template(state);
            assert_eq!((icon.width, icon.height), (32, 44));
            assert_eq!(icon.rgba.len(), 32 * 44 * 4);
            for size in COLOR_SIZES {
                let icon = color(state, size);
                assert_eq!((icon.width, icon.height), (size, size));
                assert_eq!(icon.rgba.len(), (size * size * 4) as usize);
            }
        }
    }

    #[test]
    fn windows_sizes_follow_the_scale() {
        let sizes: Vec<u32> = [1.0, 1.25, 1.5, 1.75, 2.0, 2.5, 3.0]
            .map(windows_size)
            .to_vec();
        assert_eq!(sizes, [16, 20, 24, 28, 32, 40, 48]);
        assert_eq!(windows_size(f64::NAN), 16);
        assert_eq!(windows_size(0.0), 16);
        assert_eq!(windows_size(100.0), 256);
    }

    #[test]
    fn the_template_is_alpha_only_with_a_glyph_about_32_px_tall() {
        for state in STATES {
            let icon = template(state);
            assert!(
                icon.rgba
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .all(|p| p[..3] == [0; 3])
            );
        }
        let icon = template(IconState::Ok);
        let rows: Vec<u32> = (0..icon.height)
            .filter(|&y| (0..icon.width).any(|x| pixel(&icon, x, y)[3] > 0))
            .collect();
        let tall = rows.last().unwrap() - rows.first().unwrap() + 1;
        assert!((28..=32).contains(&tall), "{tall}");
        // The body is solid and the corners empty.
        assert_eq!(at(&icon, IconMode::Template, 7.5, 8.0)[3], 255);
        assert_eq!(pixel(&icon, 0, 0)[3], 0);
        assert_eq!(pixel(&icon, 31, 43)[3], 0);
    }

    #[test]
    fn a_problem_halves_the_template() {
        let ok = template(IconState::Ok);
        let problem = template(IconState::Problem);
        assert_eq!(at(&problem, IconMode::Template, 7.5, 8.0)[3], 128);
        for (a, b) in alphas(&ok).zip(alphas(&problem)) {
            assert!(b.abs_diff(a.div_ceil(2)) <= 1, "{a} {b}");
        }
    }

    #[test]
    fn low_cuts_a_dot_into_the_corner() {
        let ok = template(IconState::Ok);
        let low = template(IconState::Low);
        let center = at(&low, IconMode::Template, 13.0, 11.5);
        assert_eq!(center[3], 255);
        assert_eq!(at(&ok, IconMode::Template, 13.0, 11.5)[3], 0);
        // The gap takes a bite out of the plug.
        let bitten = alphas(&ok)
            .zip(alphas(&low))
            .any(|(a, b)| a == 255 && b == 0);
        assert!(bitten);
        // Away from the corner nothing changes.
        assert_eq!(at(&low, IconMode::Template, 7.5, 8.0)[3], 255);
    }

    #[test]
    fn critical_knocks_an_exclamation_mark_out_of_its_badge() {
        let critical = template(IconState::Critical);
        assert_eq!(at(&critical, IconMode::Template, 14.75, 11.5)[3], 255);
        assert_eq!(at(&critical, IconMode::Template, 13.0, 10.5)[3], 0); // the bar
        assert_eq!(at(&critical, IconMode::Template, 13.0, 13.0)[3], 0); // the dot
        let ok = template(IconState::Ok);
        assert!(
            alphas(&ok)
                .zip(alphas(&critical))
                .any(|(a, b)| a == 255 && b == 0)
        );
    }

    #[test]
    fn the_colour_icon_has_a_white_body_inside_a_dark_outline() {
        for size in COLOR_SIZES {
            let icon = color(IconState::Ok, size);
            let white = opaque(BODY);
            // Every part keeps a white core, down to the thin prongs and cable at 16 px.
            for (u, v) in [(7.5, 8.0), (4.5, 3.0), (10.5, 3.0), (7.5, 14.0)] {
                assert_eq!(
                    at(&icon, IconMode::Color, u, v),
                    white,
                    "{size} px at {u},{v}"
                );
            }
            assert_eq!(pixel(&icon, 0, 0)[3], 0, "{size} px");
        }
        let icon = color(IconState::Ok, 16);
        assert_eq!(pixel(&icon, 2, 8), opaque(OUTLINE)); // the body's left edge
        assert_eq!(pixel(&icon, 7, 15), opaque(OUTLINE)); // the cable's end
    }

    #[test]
    fn the_white_core_is_one_shape() {
        // From each prong's tip into the body, and down the middle to the cable's end,
        // so the outline only traces the outside.
        for size in [16, 32] {
            let icon = color(IconState::Ok, size);
            let k = size / 16;
            let white = opaque(BODY);
            for y in 2 * k..10 * k {
                assert_eq!(
                    pixel(&icon, 4 * k, y),
                    white,
                    "{size} px, left prong row {y}"
                );
                assert_eq!(
                    pixel(&icon, 10 * k, y),
                    white,
                    "{size} px, right prong row {y}"
                );
            }
            for y in 6 * k..15 * k {
                assert_eq!(pixel(&icon, 7 * k, y), white, "{size} px, middle row {y}");
            }
        }
    }

    #[test]
    fn states_change_the_colour_icon() {
        for size in COLOR_SIZES {
            let dot = |state| at(&color(state, size), IconMode::Color, 12.5, 12.5);
            assert_eq!(dot(IconState::Low), opaque(LOW), "{size} px");
            assert_eq!(dot(IconState::Critical), opaque(CRITICAL), "{size} px");
            let problem = color(IconState::Problem, size);
            assert_eq!(
                at(&problem, IconMode::Color, 7.5, 8.0),
                opaque(PROBLEM_BODY),
                "{size} px"
            );
        }
        // Fine draws no dot at all.
        let ok = color(IconState::Ok, 32);
        let tinted = ok
            .rgba
            .as_chunks::<4>()
            .0
            .iter()
            .any(|p| *p == opaque(LOW) || *p == opaque(CRITICAL));
        assert!(!tinted);
    }

    #[test]
    fn the_glyph_is_symmetric_at_whole_scales() {
        for icon in [color(IconState::Ok, 16), color(IconState::Ok, 32)] {
            let w = icon.width;
            for y in 0..icon.height {
                for x in 0..w {
                    // About x = 7.5 units: column x mirrors column 15k - 1 - x.
                    let mirror = 15 * w / 16 - 1;
                    if x <= mirror {
                        assert_eq!(pixel(&icon, x, y), pixel(&icon, mirror - x, y), "{x},{y}");
                    }
                }
            }
        }
    }

    #[test]
    fn cache_hits_do_not_render_again() {
        let mut cache = IconCache::default();
        let a = IconKey {
            state: IconState::Ok,
            size: 16,
            mode: IconMode::Color,
        };
        let b = IconKey {
            state: IconState::Low,
            ..a
        };
        let c = IconKey { size: 20, ..a };
        let first = cache.get(a).clone();
        assert_eq!(cache.get(a), &first);
        cache.get(b);
        cache.get(c);
        cache.get(a);
        assert_eq!(cache.renders(), 3);
    }

    #[test]
    fn cache_is_bounded() {
        let mut cache = IconCache::default();
        for size in COLOR_SIZES {
            for state in STATES {
                cache.get(IconKey {
                    state,
                    size,
                    mode: IconMode::Color,
                });
            }
        }
        assert_eq!(cache.entries.len(), CACHE_CAP);
    }
}
