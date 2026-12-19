//! The web app's icons (`components/Icons.tsx`): the same SVG shapes,
//! with the same path data, drawn by egui. No icon font, no image files.
//!
//! An [`Icon`] is a view box, the size it is shown at, how it is drawn
//! (stroked 1.8 wide with round ends, or filled) and its parts. To add
//! one, copy the SVG's parts as they are.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use eframe::egui::{Color32, ColorImage, Id, Painter, Pos2, Rect, TextureFilter, TextureHandle, TextureOptions, TextureWrapMode, Vec2, pos2, vec2};

#[derive(Clone, Copy, Debug)]
pub enum Part {
    /// An SVG path's `d`.
    Path(&'static str),
    /// `cx`, `cy`, `r`: stroked on stroked icons, filled on filled icons.
    Circle(f32, f32, f32),
    /// `cx`, `cy`, `r`: always a solid filled dot (e.g. gamepad face buttons).
    Dot(f32, f32, f32),
    /// `x`, `y`, `width`, `height`, `rx`.
    Rect(f32, f32, f32, f32, f32),
}

#[derive(Clone, Copy, Debug)]
pub struct Icon {
    /// The side of the square view box.
    pub view: f32,
    /// The side it is shown at, in points.
    pub size: f32,
    /// The stroke's width in view-box units; `None` for a filled icon.
    pub stroke: Option<f32>,
    pub parts: &'static [Part],
}

const fn line(parts: &'static [Part]) -> Icon {
    Icon { view: 24.0, size: 20.0, stroke: Some(1.8), parts }
}

use Part::{Circle, Dot, Path, Rect as Box};

pub const GRID: Icon = line(&[Box(3.0, 3.0, 7.5, 7.5, 2.0), Box(13.5, 3.0, 7.5, 7.5, 2.0), Box(3.0, 13.5, 7.5, 7.5, 2.0), Box(13.5, 13.5, 7.5, 7.5, 2.0)]);
/// Two stacked units with their lights: this computer's own server.
pub const SERVER: Icon = line(&[Box(3.0, 4.0, 18.0, 7.0, 2.0), Box(3.0, 13.0, 18.0, 7.0, 2.0), Path("M7 7.5h.01M7 16.5h.01M11 7.5h6M11 16.5h6")]);
pub const IMPORT: Icon = line(&[Path("M12 3v12M7 10l5 5 5-5"), Path("M4 17v2a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2v-2")]);
pub const INBOX_TRAY: Icon = line(&[Path("M3 13h5l1.5 2.5h5L16 13h5"), Path("M5 5h14l2 8v6a1 1 0 0 1-1 1H4a1 1 0 0 1-1-1v-6z")]);
pub const ARCHIVE_BOX: Icon = line(&[Box(3.0, 4.0, 18.0, 4.0, 1.0), Path("M5 8v11a1 1 0 0 0 1 1h12a1 1 0 0 0 1-1V8M10 12h4")]);
pub const TRASH_CAN: Icon = line(&[Path("M4 7h16M10 11v6M14 11v6M6 7l1 13h10l1-13M9 7V4h6v3")]);
/// The trash with a cross on it: deleted for good.
pub const TRASH_GONE: Icon = line(&[Path("M4 7h16M6 7l1 13h10l1-13M9 7V4h6v3M10 11.5l4 4M14 11.5l-4 4")]);
pub const REFRESH: Icon = line(&[Path("M20 12a8 8 0 1 1-2.3-5.7"), Path("M20 4v5h-5")]);
/// A flask: the Experiments page, features being tried out.
pub const BEAKER: Icon = line(&[Path("M9 3h6M10 3v6.2L4.6 18.6A1.6 1.6 0 0 0 6 21h12a1.6 1.6 0 0 0 1.4-2.4L14 9.2V3"), Path("M7.2 15h9.6")]);
/// A plug: leaving a server without signing out of it.
pub const PLUG: Icon = line(&[Path("M9 2v6M15 2v6M6 8h12v3a6 6 0 0 1-12 0zM12 17v5")]);
pub const LOGOUT: Icon = line(&[Path("M10 4H6a2 2 0 0 0-2 2v12a2 2 0 0 0 2 2h4M15 8l5 4-5 4M20 12H9")]);
pub const PLUS: Icon = Icon { view: 24.0, size: 16.0, stroke: Some(2.2), parts: &[Path("M12 5v14M5 12h14")] };
pub const SUN: Icon = Icon { size: 16.0, ..line(&[Circle(12.0, 12.0, 4.0), Path("M12 2v2M12 20v2M2 12h2M20 12h2M4.9 4.9l1.4 1.4M17.7 17.7l1.4 1.4M4.9 19.1l1.4-1.4M17.7 6.3l1.4-1.4")]) };
pub const MOON: Icon = Icon { size: 16.0, ..line(&[Path("M20 14.5A8 8 0 0 1 9.5 4a8 8 0 1 0 10.5 10.5z")]) };
pub const CHART: Icon = line(&[Path("M4 20V10M10 20V4M16 20v-7M22 20H2")]);
pub const KEY: Icon = line(&[Circle(8.0, 14.0, 4.0), Path("M11 11l9-9M16 4l3 3M13 7l3 3")]);
pub const HOME: Icon = line(&[Path("M3 11l9-7 9 7"), Path("M5 9.5V20h14V9.5"), Path("M10 20v-6h4v6")]);
/// A symmetric heart outline (24×24 viewBox).
pub const HEART: Icon = line(&[Path("M12 20.3C12 20.3 3.4 15.1 3.4 9.1C3.4 5.9 5.9 3.8 8.6 3.8C10.3 3.8 11.4 4.7 12 6.0C12.6 4.7 13.7 3.8 15.4 3.8C18.1 3.8 20.6 5.9 20.6 9.1C20.6 15.1 12 20.3 12 20.3Z")]);
/// A solid filled heart.
pub const HEART_FILLED: Icon = Icon {
    view: 24.0,
    size: 16.0,
    stroke: None,
    parts: &[Path("M12 20.3C12 20.3 3.4 15.1 3.4 9.1C3.4 5.9 5.9 3.8 8.6 3.8C10.3 3.8 11.4 4.7 12 6.0C12.6 4.7 13.7 3.8 15.4 3.8C18.1 3.8 20.6 5.9 20.6 9.1C20.6 15.1 12 20.3 12 20.3Z")],
};
/// A crisp five-point filled star for game ratings.
pub const STAR_FILLED: Icon = Icon {
    view: 24.0,
    size: 13.0,
    stroke: None,
    parts: &[Path("M12 2.8L14.85 8.55L21.2 9.48L16.6 13.95L17.68 20.28L12 17.3L6.32 20.28L7.4 13.95L2.8 9.48L9.15 8.55Z")],
};
/// A pencil: edit mode on a game page.
pub const EDIT: Icon = Icon {
    view: 24.0,
    size: 14.0,
    stroke: Some(2.0),
    parts: &[Path("M16.5 3.5a2.1 2.1 0 0 1 3 3L7 19l-4 1 1-4Z")],
};
/// An external link arrow: jumping to a game's page on itch.io, DLsite, F95zone…
pub const EXTERNAL: Icon = Icon {
    view: 24.0,
    size: 12.0,
    stroke: Some(2.0),
    parts: &[Path("M14 4h6v6M10 14L20 4M18 13v5a2 2 0 0 1-2 2H6a2 2 0 0 1-2-2V8a2 2 0 0 1 2-2h5")],
};
/// A game pad: games, someone's game library.
pub const GAMEPAD: Icon = line(&[Path("M7 7h10a5 5 0 0 1 4.6 7l-1 2.3a2.6 2.6 0 0 1-4.3.7L14.5 15h-5l-1.8 2a2.6 2.6 0 0 1-4.3-.7l-1-2.3A5 5 0 0 1 7 7z"), Path("M8 10v3M6.5 11.5h3"), Dot(15.5, 10.5, 1.05), Dot(17.5, 12.5, 1.05)]);
/// A slideshow: a picture with the next stacked behind it, and play on
/// it. Drawn in lines like the rest of the rail.
pub const SLIDESHOW: Icon = line(&[Path("M7 4h11a3 3 0 0 1 3 3v9"), Box(3.0, 8.0, 15.0, 12.0, 2.5), Path("M9 11.2v5.6l4.8-2.8z")]);
/// A video camera, for a post that moves.
pub const VIDEO: Icon = Icon { view: 24.0, size: 12.0, stroke: Some(2.2), parts: &[Box(3.0, 6.0, 12.0, 12.0, 2.0), Path("M15 10l6-3v10l-6-3")] };
/// A speaker giving out sound (the web booru's badge).
pub const SOUND: Icon = Icon { view: 24.0, size: 12.0, stroke: Some(2.2), parts: &[Path("M4 9h4l5-4v14l-5-4H4z"), Path("M16.5 8.5a5 5 0 0 1 0 7M19 6a8.5 8.5 0 0 1 0 12")] };
/// A padlock: an experiment that is locked (not built yet).
pub const LOCK: Icon = Icon { view: 24.0, size: 14.0, stroke: Some(2.2), parts: &[Box(5.0, 11.0, 14.0, 10.0, 2.0), Path("M8 11V7a4 4 0 0 1 8 0v4")] };
pub const BELL: Icon = line(&[Path("M6 16V11a6 6 0 0 1 12 0v5l2 2H4zM10 20a2 2 0 0 0 4 0")]);
pub const GEAR: Icon = line(&[Circle(12.0, 12.0, 3.0), Path("M12 2.5v3M12 18.5v3M2.5 12h3M18.5 12h3M5.3 5.3l2.1 2.1M16.6 16.6l2.1 2.1M5.3 18.7l2.1-2.1M16.6 7.4l2.1-2.1")]);
pub const CHEVRON: Icon = Icon { view: 24.0, size: 14.0, stroke: Some(2.4), parts: &[Path("M9 5l7 7-7 7")] };
/// A chevron pointing up (the rail's admin group, to fold it away).
pub const CHEVRON_UP: Icon = Icon { view: 24.0, size: 18.0, stroke: Some(2.2), parts: &[Path("M6 15l6-6 6 6")] };
/// A chevron pointing down (a scrolled list has more below).
pub const CHEVRON_DOWN: Icon = Icon { view: 24.0, size: 16.0, stroke: Some(2.2), parts: &[Path("M6 9l6 6 6-6")] };
/// Back: a page opened from another, returning to it.
pub const BACK: Icon = Icon { view: 24.0, size: 14.0, stroke: Some(2.4), parts: &[Path("M15 5l-7 7 7 7")] };
pub const CALENDAR_CHECK: Icon = line(&[
    Path("M3 20V7.5A2.5 2.5 0 0 1 5.5 5h11A2.5 2.5 0 0 1 19 7.5V11M3 20h8"),
    Path("M7 3v4M12 3v4M15 3v4"),
    Path("M7 11h2M11 11h2M15 11h2M7 15h2M11 15h2"),
    Circle(18.0, 17.0, 4.5),
    Path("M16 17l1.5 1.5 2.5-3"),
]);
pub const ROUND_KEY: Icon = line(&[Circle(15.5, 8.5, 5.0), Circle(15.5, 8.5, 1.4), Path("M12 12L4 20M4 20l1.8 1.8M7.3 18.4l1.8 1.8M10 15.7l1.8 1.8")]);
pub const USERS: Icon = line(&[Circle(9.0, 8.0, 3.5), Path("M2.5 20c.6-3.6 3.3-6 6.5-6s5.9 2.4 6.5 6"), Circle(17.0, 9.0, 2.6), Path("M16.2 14.1c2.8.3 4.8 2.4 5.3 5.4")]);
/// A label with its hole: Vellum's tags page.
pub const TAG: Icon = line(&[Path("M3 12V4a1 1 0 0 1 1-1h8l9 9-9 9z"), Circle(7.5, 7.5, 1.5)]);
/// A clock face: reading time.
pub const CLOCK: Icon = line(&[Circle(12.0, 12.0, 9.0), Path("M12 7v5l3 2")]);
/// Two stacked sheets: chapters, a collection.
pub const LAYERS: Icon = line(&[Path("m12 2 8.5 4.5-8.5 4.5L3.5 6.5 12 2z"), Path("m3.5 12 8.5 4.5 8.5-4.5")]);
/// An open book: Vellum's stories.
pub const BOOK: Icon = line(&[Path("M12 6.5C10 5 7 4.5 3 5v13c4-.5 7 0 9 1.5 2-1.5 5-2 9-1.5V5c-4-.5-7 0-9 1.5z"), Path("M12 6.5v13")]);
/// Two scripts, one becoming the other: translating.
pub const LANGUAGES: Icon = line(&[Path("m5 8 6 6"), Path("m4 14 6-6 2-3"), Path("M2 5h12"), Path("M7 2h1"), Path("m22 22-5-10-5 10"), Path("M14 18h6")]);
pub const AUDIT: Icon = line(&[Path("M11 21H6a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h9a2 2 0 0 1 2 2v5"), Path("M8 8h5M8 12h3"), Circle(16.5, 16.5, 4.5), Path("M16.5 14.5v2.2l1.4 1")]);
pub const DUPLICATES: Icon = line(&[Box(3.0, 7.0, 12.0, 12.0, 2.0), Path("M9 7V5a2 2 0 0 1 2-2h8a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2h-2"), Path("M6.5 13.5l2 2 3.5-4")]);
pub const QUALITY: Icon = line(&[Box(3.0, 4.0, 18.0, 16.0, 2.0), Path("M7 16v-3h3v-3h3V7h4")]);
pub const BAR_CHART: Icon = line(&[Path("M2 21h20"), Path("M4 21v-5h3.5v5M10.25 21v-8h3.5v8M16.5 21V10H20v11"), Path("M4 10l5-5 3 3 7-7M15.5 1H19v3.5")]);
pub const COG: Icon = line(&[
    Path("M21.9 10.4 L21.9 13.6 L19.1 14.0 L18.5 15.6 L20.1 17.9 L17.9 20.1 L15.6 18.5 L14.0 19.1 L13.6 21.9 L10.4 21.9 L10.0 19.1 L8.4 18.5 L6.1 20.1 L3.9 17.9 L5.5 15.6 L4.9 14.0 L2.1 13.6 L2.1 10.4 L4.9 10.0 L5.5 8.4 L3.9 6.1 L6.1 3.9 L8.4 5.5 L10.0 4.9 L10.4 2.1 L13.6 2.1 L14.0 4.9 L15.6 5.5 L17.9 3.9 L20.1 6.1 L18.5 8.4 L19.1 10.0Z"),
    Circle(12.0, 12.0, 3.5),
]);
/// Smooth rounded-corner play triangle (strictly convex for clean polygon fill).
pub const PLAY: Icon = Icon {
    view: 24.0,
    size: 14.0,
    stroke: None,
    parts: &[Path("M8.2 5.4C7.1 4.75 5.8 5.5 5.8 6.8V17.2C5.8 18.5 7.1 19.25 8.2 18.6L17.8 13.4C19.0 12.75 19.0 11.25 17.8 10.6Z")],
};
/// A crisp arrow down into a rounded cradle tray: download, install.
pub const DOWNLOAD: Icon = Icon {
    view: 24.0,
    size: 16.0,
    stroke: Some(2.0),
    parts: &[Path("M12 3.5v11.5M7.5 10.5L12 15l4.5-4.5M4.5 15.5v2a2.5 2.5 0 0 0 2.5 2.5h10a2.5 2.5 0 0 0 2.5-2.5v-2")],
};
/// A crisp arrow up out of a rounded cradle tray: upload to NAS.
pub const UPLOAD: Icon = Icon {
    view: 24.0,
    size: 16.0,
    stroke: Some(2.0),
    parts: &[Path("M12 15V3.5M7.5 8L12 3.5 16.5 8M4.5 15.5v2a2.5 2.5 0 0 0 2.5 2.5h10a2.5 2.5 0 0 0 2.5-2.5v-2")],
};
/// A crisp folder outline: selecting a game folder.
pub const FOLDER: Icon = Icon {
    view: 24.0,
    size: 15.0,
    stroke: Some(1.9),
    parts: &[Path("M3 7a2 2 0 0 1 2-2h4.2l2 2.2H19a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2Z")],
};
/// Rail-sized download icon (matches `GRID` / `INBOX_TRAY` 20pt / 1.8 stroke).
pub const DOWNLOAD_RAIL: Icon = Icon { size: 20.0, stroke: Some(1.8), ..DOWNLOAD };
pub const PAUSE: Icon = Icon { view: 24.0, size: 12.0, stroke: None, parts: &[Box(5.0, 4.0, 5.0, 16.0, 1.5), Box(14.0, 4.0, 5.0, 16.0, 1.5)] };
pub const DOTS: Icon = Icon { view: 24.0, size: 14.0, stroke: None, parts: &[Circle(5.0, 12.0, 2.2), Circle(12.0, 12.0, 2.2), Circle(19.0, 12.0, 2.2)] };
pub const GRIP: Icon =
    Icon { view: 24.0, size: 16.0, stroke: None, parts: &[Circle(9.0, 6.0, 1.8), Circle(15.0, 6.0, 1.8), Circle(9.0, 12.0, 1.8), Circle(15.0, 12.0, 1.8), Circle(9.0, 18.0, 1.8), Circle(15.0, 18.0, 1.8)] };
/// A tab's close cross: drawn, not the × character.
pub const CLOSE: Icon = Icon { view: 10.0, size: 8.0, stroke: Some(1.7), parts: &[Path("M1.5 1.5l7 7M8.5 1.5l-7 7")] };

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct IconKey {
    parts_ptr: usize,
    parts_len: usize,
    px: usize,
    stroke_x100: Option<u32>,
    view_x100: u32,
}

type IconCache = Arc<Mutex<HashMap<IconKey, TextureHandle>>>;

/// Draw an icon centred on `centre`, in `color` (SVG's `currentColor`).
///
/// Rasterized once per `(icon, physical pixel size)` via exact analytical
/// signed-distance fields (union of round-capped stroke capsules, rounded
/// boxes, circles, and exact convex/concave filled polygons) with 2×2
/// rotated-grid supersampling, then drawn snapped to the physical pixel grid.
/// This eliminates double-blending at corners/crossings, miter spikes, and
/// sub-pixel blurriness at every opacity and DPI.
pub fn paint(painter: &Painter, icon: &Icon, centre: Pos2, color: Color32) {
    if color.a() == 0 || icon.size <= 0.0 || icon.view <= 0.0 {
        return;
    }
    let ctx = painter.ctx();
    let ppp = ctx.pixels_per_point().max(1.0);
    let px = (icon.size * ppp).round().max(4.0) as usize;
    let key = IconKey {
        parts_ptr: icon.parts.as_ptr() as usize,
        parts_len: icon.parts.len(),
        px,
        stroke_x100: icon.stroke.map(|s| (s * 100.0).round() as u32),
        view_x100: (icon.view * 100.0).round() as u32,
    };
    let cache_id = Id::unique("hyrust_sdf_icon_cache");
    let cache: IconCache = ctx.data_mut(|d| {
        d.get_temp_mut_or_insert_with(cache_id, || Arc::new(Mutex::new(HashMap::new()))).clone()
    });
    let tex_id = {
        let mut guard = cache.lock().expect("icon cache lock");
        if let Some(h) = guard.get(&key) {
            h.id()
        } else {
            // Keep cache bounded when animated hover buttons sweep intermediate sizes.
            if guard.len() > 512 {
                guard.clear();
            }
            let img = rasterize_sdf(icon, px);
            let opts = TextureOptions {
                magnification: TextureFilter::Linear,
                minification: TextureFilter::Linear,
                wrap_mode: TextureWrapMode::ClampToEdge,
                mipmap_mode: None,
            };
            let handle = ctx.load_texture(format!("icon-{:x}-{}", key.parts_ptr, px), img, opts);
            let id = handle.id();
            guard.insert(key, handle);
            id
        }
    };
    let tex_w = px + SDF_PAD * 2;
    let dest_size = tex_w as f32 / ppp;
    // Snap to exact physical pixels so 1 texel = 1 screen pixel (zero resampling blur).
    let min_x = ((centre.x - dest_size * 0.5) * ppp).round() / ppp;
    let min_y = ((centre.y - dest_size * 0.5) * ppp).round() / ppp;
    let rect = Rect::from_min_size(pos2(min_x, min_y), Vec2::splat(dest_size));
    painter.image(tex_id, rect, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), color);
}

const SDF_PAD: usize = 2;

enum CompiledPart {
    Segments(Vec<(Pos2, Pos2)>),
    Polygon(Vec<Pos2>),
    Circle(Pos2, f32),
    Dot(Pos2, f32),
    Rect(Pos2, Vec2, f32),
}

fn compile_parts(icon: &Icon) -> Vec<CompiledPart> {
    let mut out = Vec::with_capacity(icon.parts.len());
    for part in icon.parts {
        match *part {
            Part::Circle(cx, cy, r) => out.push(CompiledPart::Circle(pos2(cx, cy), r)),
            Part::Dot(cx, cy, r) => out.push(CompiledPart::Dot(pos2(cx, cy), r)),
            Part::Rect(x, y, w, h, rx) => out.push(CompiledPart::Rect(pos2(x + w * 0.5, y + h * 0.5), vec2(w * 0.5, h * 0.5), rx.min(w * 0.5).min(h * 0.5))),
            Part::Path(d) => {
                for sub in flatten(d) {
                    if icon.stroke.is_some() {
                        let mut segs = Vec::with_capacity(sub.points.len());
                        for w in sub.points.windows(2) {
                            segs.push((w[0], w[1]));
                        }
                        if sub.closed && sub.points.len() >= 2 {
                            let first = sub.points[0];
                            let last = *sub.points.last().unwrap();
                            if (first - last).length_sq() > 1e-6 {
                                segs.push((last, first));
                            }
                        }
                        if !segs.is_empty() {
                            out.push(CompiledPart::Segments(segs));
                        }
                    } else {
                        let mut pts: Vec<Pos2> = Vec::with_capacity(sub.points.len());
                        for &p in &sub.points {
                            if pts.last().is_none_or(|prev| (*prev - p).length_sq() > 1e-6) {
                                pts.push(p);
                            }
                        }
                        if pts.len() >= 2 && (pts[0] - *pts.last().unwrap()).length_sq() <= 1e-6 {
                            pts.pop();
                        }
                        if pts.len() >= 3 {
                            out.push(CompiledPart::Polygon(pts));
                        }
                    }
                }
            }
        }
    }
    out
}

#[inline]
fn sd_segment(p: Pos2, a: Pos2, b: Pos2) -> f32 {
    let pa = p - a;
    let ba = b - a;
    let denom = ba.length_sq();
    let h = if denom > 1e-8 { (pa.dot(ba) / denom).clamp(0.0, 1.0) } else { 0.0 };
    (pa - ba * h).length()
}

#[inline]
fn sd_round_box(p: Pos2, center: Pos2, half: Vec2, r: f32) -> f32 {
    let q = vec2((p.x - center.x).abs() - (half.x - r), (p.y - center.y).abs() - (half.y - r));
    vec2(q.x.max(0.0), q.y.max(0.0)).length() + q.x.max(q.y).min(0.0) - r
}

/// Exact signed distance to any simple closed polygon (convex or concave).
#[inline]
fn sd_polygon(p: Pos2, pts: &[Pos2]) -> f32 {
    let n = pts.len();
    let mut d2 = (p - pts[0]).length_sq();
    let mut sign = 1.0f32;
    let mut j = n - 1;
    for i in 0..n {
        let vi = pts[i];
        let vj = pts[j];
        let e = vj - vi;
        let w = p - vi;
        let denom = e.length_sq();
        let t = if denom > 1e-8 { (w.dot(e) / denom).clamp(0.0, 1.0) } else { 0.0 };
        let b = w - e * t;
        d2 = d2.min(b.length_sq());
        let c1 = p.y >= vi.y;
        let c2 = p.y < vj.y;
        let c3 = e.x * w.y > e.y * w.x;
        if (c1 && c2 && c3) || (!c1 && !c2 && !c3) {
            sign = -sign;
        }
        j = i;
    }
    sign * d2.sqrt()
}

/// Evaluate exact SDF in view-box units for `p` across all parts (union = min).
fn eval_icon_sdf(p: Pos2, parts: &[CompiledPart], half_stroke: Option<f32>) -> f32 {
    let mut d = f32::MAX;
    for part in parts {
        let dp = match (part, half_stroke) {
            (CompiledPart::Segments(segs), Some(hw)) => {
                let mut best = f32::MAX;
                for &(a, b) in segs {
                    best = best.min(sd_segment(p, a, b));
                }
                best - hw
            }
            (CompiledPart::Polygon(pts), None) => sd_polygon(p, pts),
            (CompiledPart::Circle(c, r), Some(hw)) => ((p - *c).length() - *r).abs() - hw,
            (CompiledPart::Circle(c, r), None) | (CompiledPart::Dot(c, r), _) => (p - *c).length() - *r,
            (CompiledPart::Rect(c, half, r), Some(hw)) => sd_round_box(p, *c, *half, *r).abs() - hw,
            (CompiledPart::Rect(c, half, r), None) => sd_round_box(p, *c, *half, *r),
            _ => f32::MAX,
        };
        if dp < d {
            d = dp;
        }
    }
    d
}

/// Rasterize `icon` into a white-alpha `ColorImage` of `(px + 2*SDF_PAD)^2`
/// pixels using exact SDF coverage on a 4×4 subpixel grid (crisp 1px edges,
/// full-opacity stroke cores, zero double-blending at corners or crossings).
pub(crate) fn rasterize_sdf(icon: &Icon, px: usize) -> ColorImage {
    let compiled = compile_parts(icon);
    let tex_w = px + SDF_PAD * 2;
    let px_to_view = icon.view / px as f32;
    let view_to_px = px as f32 / icon.view;
    // Keep thin strokes legible (~1.35 physical pixels wide minimum) at small sizes.
    let half_stroke = icon.stroke.map(|s| (s * 0.5).max(0.675 * px_to_view));
    const GRID: [f32; 4] = [-0.375, -0.125, 0.125, 0.375];
    let mut rgba = vec![0u8; tex_w * tex_w * 4];
    for iy in 0..tex_w {
        let base_y = iy as f32 + 0.5 - SDF_PAD as f32;
        for ix in 0..tex_w {
            let base_x = ix as f32 + 0.5 - SDF_PAD as f32;
            let mut cov = 0.0f32;
            for oy in GRID {
                let vy = (base_y + oy) * px_to_view;
                for ox in GRID {
                    let v = pos2((base_x + ox) * px_to_view, vy);
                    let d_px = eval_icon_sdf(v, &compiled, half_stroke) * view_to_px;
                    // Each 4x4 subpixel covers 0.25px: ramp over +-0.125px so total edge stays exact 1.0px crisp.
                    cov += ((0.125 - d_px) * 4.0).clamp(0.0, 1.0);
                }
            }
            let a = ((cov * (1.0 / 16.0)).clamp(0.0, 1.0) * 255.0).round() as u8;
            if a > 0 {
                let idx = (iy * tex_w + ix) * 4;
                rgba[idx] = 255;
                rgba[idx + 1] = 255;
                rgba[idx + 2] = 255;
                rgba[idx + 3] = a;
            }
        }
    }
    ColorImage::from_rgba_unmultiplied([tex_w, tex_w], &rgba)
}

/// One stroke of a path: its points, which of them are corners (where one
/// command ended), and whether it closes on itself.
#[derive(Debug, Default, PartialEq)]
pub struct Sub {
    pub points: Vec<Pos2>,
    pub corners: Vec<usize>,
    pub closed: bool,
}

/// Read numbers out of path data, where `-` and `.` may start one without
/// a space before it and an arc's two flags may be run together.
struct Reader<'a> {
    s: &'a [u8],
    i: usize,
}

impl Reader<'_> {
    fn skip(&mut self) {
        while self.i < self.s.len() && (self.s[self.i].is_ascii_whitespace() || self.s[self.i] == b',') {
            self.i += 1;
        }
    }

    fn command(&mut self) -> Option<u8> {
        self.skip();
        let c = *self.s.get(self.i)?;
        c.is_ascii_alphabetic().then(|| {
            self.i += 1;
            c
        })
    }

    fn number(&mut self) -> Option<f32> {
        self.skip();
        let start = self.i;
        let mut dot = false;
        if matches!(self.s.get(self.i), Some(b'-' | b'+')) {
            self.i += 1;
        }
        while let Some(&c) = self.s.get(self.i) {
            if c.is_ascii_digit() || (c == b'.' && !dot) {
                dot |= c == b'.';
                self.i += 1;
            } else {
                break;
            }
        }
        std::str::from_utf8(&self.s[start..self.i]).ok()?.parse().ok()
    }

    fn flag(&mut self) -> Option<bool> {
        self.skip();
        let c = *self.s.get(self.i)?;
        (c == b'0' || c == b'1').then(|| {
            self.i += 1;
            c == b'1'
        })
    }
}

/// An SVG path as strokes of straight pieces: curves and arcs are cut
/// into short lines.
pub fn flatten(d: &str) -> Vec<Sub> {
    let mut r = Reader { s: d.as_bytes(), i: 0 };
    let mut out: Vec<Sub> = Vec::new();
    let (mut at, mut start) = (Pos2::ZERO, Pos2::ZERO);
    // the last curve's second control point, for `S`
    let mut control: Option<Pos2> = None;
    let mut command = b'M';
    loop {
        if let Some(c) = r.command() {
            command = c;
        } else if r.i >= r.s.len() || command.eq_ignore_ascii_case(&b'z') {
            // the end, or numbers after a close, which take nothing
            break;
        }
        let relative = command.is_ascii_lowercase();
        let base = if relative { at.to_vec2() } else { Vec2::ZERO };
        let point = |r: &mut Reader<'_>| -> Option<Pos2> { Some(pos2(r.number()?, r.number()?) + base) };
        let mut curve_control = None;
        match command.to_ascii_uppercase() {
            b'M' => {
                let Some(p) = point(&mut r) else { break };
                out.push(Sub { points: vec![p], corners: vec![0], closed: false });
                (at, start) = (p, p);
                // further pairs after a move are lines
                command = if relative { b'l' } else { b'L' };
            }
            b'L' => {
                let Some(p) = point(&mut r) else { break };
                push(&mut out, p, true);
                at = p;
            }
            b'H' => {
                let Some(x) = r.number() else { break };
                at = pos2(x + base.x, at.y);
                push(&mut out, at, true);
            }
            b'V' => {
                let Some(y) = r.number() else { break };
                at = pos2(at.x, y + base.y);
                push(&mut out, at, true);
            }
            b'C' | b'S' => {
                let c1 = if command.eq_ignore_ascii_case(&b'C') {
                    let Some(p) = point(&mut r) else { break };
                    p
                } else {
                    // the mirror of the last curve's second control point
                    control.map_or(at, |c| at + (at - c))
                };
                let (Some(c2), Some(end)) = (point(&mut r), point(&mut r)) else { break };
                for i in 1..=12 {
                    let t = i as f32 / 12.0;
                    let u = 1.0 - t;
                    let p = at.to_vec2() * (u * u * u) + c1.to_vec2() * (3.0 * u * u * t) + c2.to_vec2() * (3.0 * u * t * t) + end.to_vec2() * (t * t * t);
                    push(&mut out, p.to_pos2(), i == 12);
                }
                curve_control = Some(c2);
                at = end;
            }
            b'Q' => {
                let (Some(c), Some(end)) = (point(&mut r), point(&mut r)) else { break };
                for i in 1..=10 {
                    let t = i as f32 / 10.0;
                    let u = 1.0 - t;
                    let p = at.to_vec2() * (u * u) + c.to_vec2() * (2.0 * u * t) + end.to_vec2() * (t * t);
                    push(&mut out, p.to_pos2(), i == 10);
                }
                at = end;
            }
            b'A' => {
                let (Some(rx), Some(ry), Some(turn), Some(large), Some(sweep)) = (r.number(), r.number(), r.number(), r.flag(), r.flag()) else { break };
                let Some(end) = point(&mut r) else { break };
                for p in arc(at, end, rx, ry, turn.to_radians(), large, sweep).into_iter().skip(1) {
                    push(&mut out, p, false);
                }
                if let Some(sub) = out.last_mut() {
                    sub.corners.push(sub.points.len() - 1);
                }
                at = end;
            }
            b'Z' => {
                if let Some(sub) = out.last_mut() {
                    sub.closed = true;
                }
                at = start;
            }
            _ => break,
        }
        control = curve_control;
    }
    out.retain(|s| s.points.len() > 1);
    out
}

fn push(out: &mut Vec<Sub>, p: Pos2, corner: bool) {
    if out.is_empty() {
        out.push(Sub::default());
    }
    let sub = out.last_mut().expect("just made");
    sub.points.push(p);
    if corner {
        sub.corners.push(sub.points.len() - 1);
    }
}

/// An SVG elliptical arc from `from` to `to` as points (the first is
/// `from`), by the conversion in the SVG specification (F.6.5).
fn arc(from: Pos2, to: Pos2, rx: f32, ry: f32, turn: f32, large: bool, sweep: bool) -> Vec<Pos2> {
    let (mut rx, mut ry) = (rx.abs(), ry.abs());
    if rx < 1e-6 || ry < 1e-6 || from == to {
        return vec![from, to];
    }
    let (sin, cos) = turn.sin_cos();
    let half = (from - to) / 2.0;
    let (x1, y1) = (cos * half.x + sin * half.y, -sin * half.x + cos * half.y);
    // radii too small to reach are scaled up
    let reach = (x1 * x1) / (rx * rx) + (y1 * y1) / (ry * ry);
    if reach > 1.0 {
        rx *= reach.sqrt();
        ry *= reach.sqrt();
    }
    let top = (rx * rx * ry * ry - rx * rx * y1 * y1 - ry * ry * x1 * x1).max(0.0);
    let bottom = rx * rx * y1 * y1 + ry * ry * x1 * x1;
    let k = (top / bottom).sqrt() * if large == sweep { -1.0 } else { 1.0 };
    let (cx1, cy1) = (k * rx * y1 / ry, -k * ry * x1 / rx);
    let mid = (from.to_vec2() + to.to_vec2()) / 2.0;
    let centre = vec2(cos * cx1 - sin * cy1 + mid.x, sin * cx1 + cos * cy1 + mid.y);
    let angle = |x: f32, y: f32| y.atan2(x);
    let a0 = angle((x1 - cx1) / rx, (y1 - cy1) / ry);
    let mut sweep_by = angle((-x1 - cx1) / rx, (-y1 - cy1) / ry) - a0;
    if sweep && sweep_by < 0.0 {
        sweep_by += std::f32::consts::TAU;
    } else if !sweep && sweep_by > 0.0 {
        sweep_by -= std::f32::consts::TAU;
    }
    let steps = ((sweep_by.abs() / (std::f32::consts::PI / 16.0)).ceil() as usize).max(2);
    (0..=steps)
        .map(|i| {
            let a = a0 + sweep_by * i as f32 / steps as f32;
            let (x, y) = (rx * a.cos(), ry * a.sin());
            pos2(cos * x - sin * y + centre.x, sin * x + cos * y + centre.y)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn near(a: Pos2, b: Pos2) -> bool {
        (a - b).length() < 0.01
    }

    #[test]
    fn lines_and_relative_moves() {
        // the import icon's arrow: a stem and a chevron
        let subs = flatten("M12 3v12M7 10l5 5 5-5");
        assert_eq!(subs.len(), 2);
        assert_eq!(subs[0].points, vec![pos2(12.0, 3.0), pos2(12.0, 15.0)]);
        assert_eq!(subs[1].points, vec![pos2(7.0, 10.0), pos2(12.0, 15.0), pos2(17.0, 10.0)]);
    }

    #[test]
    fn numbers_run_together() {
        // "2.3-5.7" is two numbers, ".6-3.6" starts with a dot
        let subs = flatten("M2.5 20c.6-3.6 3.3-6 6.5-6");
        assert!(near(*subs[0].points.last().unwrap(), pos2(9.0, 14.0)));
    }

    #[test]
    fn an_arc_ends_where_it_says_and_stays_on_its_circle() {
        // a quarter turn of radius 2 from (4, 17+2) to (6, 21)
        let subs = flatten("M4 19a2 2 0 0 0 2 2");
        let pts = &subs[0].points;
        assert!(near(*pts.last().unwrap(), pos2(6.0, 21.0)));
        assert!(pts.iter().all(|p| ((*p - pos2(6.0, 19.0)).length() - 2.0).abs() < 0.01));
    }

    #[test]
    fn closing_marks_the_stroke_closed() {
        assert!(flatten("M7 4.5v15l12-7.5z")[0].closed);
    }

    #[test]
    fn every_icon_reads() {
        for icon in [
            GRID, IMPORT, INBOX_TRAY, ARCHIVE_BOX, TRASH_CAN, REFRESH, LOGOUT, PLUS, SUN, MOON, CHART, KEY, BELL, GEAR, CHEVRON, CALENDAR_CHECK, ROUND_KEY, USERS, AUDIT, DUPLICATES, QUALITY,
            BAR_CHART, COG, PLAY, DOWNLOAD, DOWNLOAD_RAIL, UPLOAD, FOLDER, HEART, HEART_FILLED, STAR_FILLED, EDIT, EXTERNAL, GAMEPAD, CLOSE,
        ] {
            for part in icon.parts {
                let Part::Path(d) = part else { continue };
                let subs = flatten(d);
                assert!(!subs.is_empty(), "{d}");
                assert!(subs.iter().flat_map(|s| &s.points).all(|p| p.x >= -0.5 && p.x <= icon.view + 0.5 && p.y >= -0.5 && p.y <= icon.view + 0.5), "{d}");
            }
        }
    }

    #[test]
    fn play_icon_is_strictly_convex() {
        let Part::Path(d) = PLAY.parts[0] else { panic!("expected path") };
        let subs = flatten(d);
        let mut pts: Vec<Pos2> = Vec::new();
        for &p in &subs[0].points {
            if pts.last().is_none_or(|prev| (*prev - p).length_sq() > 1e-4) {
                pts.push(p);
            }
        }
        if pts.len() >= 2 && (pts[0] - *pts.last().unwrap()).length_sq() <= 1e-4 {
            pts.pop();
        }
        let mut sign = 0.0f32;
        for i in 0..pts.len() {
            let a = pts[i];
            let b = pts[(i + 1) % pts.len()];
            let c = pts[(i + 2) % pts.len()];
            let cross = (b.x - a.x) * (c.y - b.y) - (b.y - a.y) * (c.x - b.x);
            if cross.abs() > 1e-4 {
                if sign == 0.0 {
                    sign = cross.signum();
                } else {
                    assert_eq!(sign, cross.signum(), "non-convex vertex at {b:?}");
                }
            }
        }
        assert_ne!(sign, 0.0);
    }

    #[test]
    fn sdf_rasterizer_produces_crisp_icons() {
        for icon in [PLAY, DOWNLOAD, HEART, HEART_FILLED, STAR_FILLED, GAMEPAD, EXTERNAL] {
            let img = rasterize_sdf(&icon, 24);
            assert_eq!(img.resolution(), [24 + SDF_PAD * 2, 24 + SDF_PAD * 2]);
            let solid = img.pixels().iter().filter(|p| p.a() == 255).count();
            let empty = img.pixels().iter().filter(|p| p.a() == 0).count();
            assert!(solid > 8, "expected solid pixels for icon");
            assert!(empty > 100, "expected empty background pixels for icon");
        }
    }
}
