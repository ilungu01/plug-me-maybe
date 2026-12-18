//! Draws the tray's battery glyph into an RGBA buffer, without image crates.
//!
//! A dark rounded outline with a white body (readable on light and dark bars), a
//! terminal nub, and a fill proportional to the level in the level color. Edges are
//! anti-aliased from signed distances, so any size renders cleanly.

use crate::model::{Level, Thresholds};

/// Tray icon edge in pixels. macOS draws the tray at 2× on Retina, so it gets a
/// bigger buffer; Windows and Linux tray icons are 16–32 px.
pub const SIZE: u32 = if cfg!(target_os = "macos") { 64 } else { 32 };

/// Level fill is drawn in 5 % steps so tiny changes don't redraw the icon.
const BUCKET: u8 = 5;
/// Rendered icons kept in [`IconCache`].
const CACHE_CAP: usize = 8;

type Rgb = [f32; 3];
const OUTLINE: Rgb = rgb(0x1F2430);
const BODY: Rgb = rgb(0xFFFFFF);

const fn rgb(hex: u32) -> Rgb {
    [
        ((hex >> 16) & 0xFF) as f32,
        ((hex >> 8) & 0xFF) as f32,
        (hex & 0xFF) as f32,
    ]
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum IconColor {
    Ok,
    Low,
    Critical,
    /// No data: grey, drawn full so it doesn't read as "empty".
    Unknown,
}

impl IconColor {
    fn rgb(self) -> Rgb {
        match self {
            Self::Ok => rgb(0x2E9E5B),
            Self::Low => rgb(0xE0A100),
            Self::Critical => rgb(0xD64541),
            Self::Unknown => rgb(0x8A8F98),
        }
    }
}

/// Everything that changes the rendered icon. The tray redraws only when it changes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct IconKey {
    /// Fill in percent, rounded up to a multiple of 5 (so 1 % still shows a sliver).
    pub fill: u8,
    pub color: IconColor,
}

impl IconKey {
    pub const UNKNOWN: Self = Self {
        fill: 100,
        color: IconColor::Unknown,
    };

    /// The key for the lowest device's effective level, `None` when nothing is known.
    pub fn new(level: Option<u8>, th: Thresholds) -> Self {
        let Some(level) = level else {
            return Self::UNKNOWN;
        };
        let level = level.min(100);
        let color = match th.level(level) {
            Level::Ok => IconColor::Ok,
            Level::Low => IconColor::Low,
            Level::Critical => IconColor::Critical,
        };
        Self {
            fill: level.div_ceil(BUCKET) * BUCKET,
            color,
        }
    }
}

/// Renders the glyph as straight (non-premultiplied) RGBA, `size × size × 4` bytes.
pub fn render(key: IconKey, size: u32) -> Vec<u8> {
    let s = size as f32;
    let shape = |x0: f32, y0: f32, x1: f32, y1: f32, r: f32| RoundRect {
        cx: (x0 + x1) / 2.0 * s,
        cy: (y0 + y1) / 2.0 * s,
        hw: (x1 - x0) / 2.0 * s,
        hh: (y1 - y0) / 2.0 * s,
        r: r * s,
    };

    // Geometry in fractions of the icon edge.
    let outer = shape(0.04, 0.22, 0.84, 0.78, 0.13);
    let nub = shape(0.82, 0.35, 0.97, 0.65, 0.05);
    let stroke = (0.07 * s).max(1.5);
    let body = outer.inset(stroke);
    // The nub gets a white core too, so it stays visible on dark menu bars.
    let nub_core = nub.inset(stroke * 0.6);
    let fill_area = body.inset((0.05 * s).max(1.0));
    let fill = fill_area.left_part(f32::from(key.fill) / 100.0);
    let fill_rgb = key.color.rgb();

    let mut out = Vec::with_capacity((size * size * 4) as usize);
    for y in 0..size {
        for x in 0..size {
            let (px, py) = (x as f32 + 0.5, y as f32 + 0.5);
            let mut pixel = Pixel::default();
            pixel.paint(OUTLINE, outer.coverage(px, py).max(nub.coverage(px, py)));
            pixel.paint(BODY, body.coverage(px, py).max(nub_core.coverage(px, py)));
            if let Some(fill) = &fill {
                pixel.paint(fill_rgb, fill.coverage(px, py));
            }
            out.extend_from_slice(&pixel.to_rgba());
        }
    }
    out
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
    fn inset(self, by: f32) -> Self {
        Self {
            hw: self.hw - by,
            hh: self.hh - by,
            r: (self.r - by).max(0.5),
            ..self
        }
    }

    /// The left `fraction` of this rectangle, or `None` when empty.
    fn left_part(self, fraction: f32) -> Option<Self> {
        if fraction <= 0.0 {
            return None;
        }
        let hw = self.hw * fraction.min(1.0);
        Some(Self {
            cx: self.cx - self.hw + hw,
            hw,
            r: self.r.min(hw),
            ..self
        })
    }

    /// Signed distance from the edge: negative inside.
    fn sdf(&self, x: f32, y: f32) -> f32 {
        let r = self.r.min(self.hw).min(self.hh);
        let qx = (x - self.cx).abs() - self.hw + r;
        let qy = (y - self.cy).abs() - self.hh + r;
        qx.max(0.0).hypot(qy.max(0.0)) + qx.max(qy).min(0.0) - r
    }

    /// Fraction of the pixel at `(x, y)` covered by the shape.
    fn coverage(&self, x: f32, y: f32) -> f32 {
        (0.5 - self.sdf(x, y)).clamp(0.0, 1.0)
    }
}

/// A tiny most-recently-used cache of rendered icons. Rendering is cheap, but the
/// tray only ever cycles through a handful of states.
#[derive(Default)]
pub struct IconCache {
    entries: Vec<(IconKey, Vec<u8>)>,
    renders: u32,
}

impl IconCache {
    pub fn get(&mut self, key: IconKey) -> &[u8] {
        let index = match self.entries.iter().position(|(k, _)| *k == key) {
            Some(i) => i,
            None => {
                self.renders += 1;
                if self.entries.len() == CACHE_CAP {
                    self.entries.remove(0);
                }
                self.entries.push((key, render(key, SIZE)));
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

    const TH: Thresholds = Thresholds {
        low: 20,
        critical: 10,
    };

    /// Number of fully fill-coloured pixels on the middle row.
    fn fill_width(buf: &[u8], size: u32, color: IconColor) -> usize {
        let [r, g, b] = color.rgb().map(|v| v as u8);
        let row = (size / 2) as usize;
        buf[row * size as usize * 4..(row + 1) * size as usize * 4]
            .as_chunks::<4>()
            .0
            .iter()
            .filter(|&&p| p == [r, g, b, 255])
            .count()
    }

    #[test]
    fn buffer_has_the_right_size() {
        for size in [16, 32, 64] {
            assert_eq!(
                render(IconKey::new(Some(50), TH), size).len(),
                (size * size * 4) as usize
            );
        }
    }

    #[test]
    fn corners_are_transparent_and_center_is_opaque() {
        let size = 32;
        let buf = render(IconKey::new(Some(50), TH), size);
        assert_eq!(buf[3], 0); // top-left alpha
        let center = ((size / 2 * size + size / 2) * 4 + 3) as usize;
        assert_eq!(buf[center], 255);
    }

    #[test]
    fn fill_grows_with_the_level() {
        let widths: Vec<usize> = [25, 50, 75, 100]
            .iter()
            .map(|&level| {
                fill_width(
                    &render(IconKey::new(Some(level), TH), 64),
                    64,
                    IconColor::Ok,
                )
            })
            .collect();
        assert!(widths.windows(2).all(|w| w[0] < w[1]), "{widths:?}");
        assert!(widths[0] > 0);
    }

    #[test]
    fn empty_battery_has_no_fill() {
        let key = IconKey::new(Some(0), TH);
        assert_eq!(key.fill, 0);
        assert_eq!(fill_width(&render(key, 32), 32, IconColor::Critical), 0);
    }

    #[test]
    fn keys_bucket_levels_and_pick_colors() {
        assert_eq!(
            IconKey::new(Some(1), TH),
            IconKey {
                fill: 5,
                color: IconColor::Critical
            }
        );
        assert_eq!(
            IconKey::new(Some(10), TH),
            IconKey {
                fill: 10,
                color: IconColor::Critical
            }
        );
        assert_eq!(
            IconKey::new(Some(18), TH),
            IconKey {
                fill: 20,
                color: IconColor::Low
            }
        );
        assert_eq!(
            IconKey::new(Some(21), TH),
            IconKey {
                fill: 25,
                color: IconColor::Ok
            }
        );
        assert_eq!(
            IconKey::new(Some(100), TH),
            IconKey {
                fill: 100,
                color: IconColor::Ok
            }
        );
        assert_eq!(IconKey::new(None, TH), IconKey::UNKNOWN);
        assert_eq!(IconKey::new(Some(23), TH), IconKey::new(Some(25), TH));
    }

    #[test]
    fn colors_differ_per_level() {
        let ok = render(IconKey::new(Some(50), TH), 32);
        let critical = render(
            IconKey {
                fill: 50,
                color: IconColor::Critical,
            },
            32,
        );
        assert_ne!(ok, critical);
    }

    #[test]
    fn cache_hits_do_not_render_again() {
        let mut cache = IconCache::default();
        let a = IconKey::new(Some(50), TH);
        let b = IconKey::new(Some(15), TH);
        let first = cache.get(a).to_vec();
        assert_eq!(cache.get(a), first.as_slice());
        cache.get(b);
        cache.get(a);
        assert_eq!(cache.renders(), 2);
    }

    #[test]
    fn cache_is_bounded() {
        let mut cache = IconCache::default();
        for level in (0..=100).step_by(5) {
            cache.get(IconKey::new(Some(level), TH));
        }
        assert!(cache.entries.len() <= CACHE_CAP);
    }
}
