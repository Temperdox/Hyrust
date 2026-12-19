//! Text as the web app sets it: Segoe UI Variable (what a browser on
//! Windows resolves the app's font stack to), 13.5px body, real weights.

use std::sync::Arc;

use eframe::egui::epaint::text::VariationCoords;
use eframe::egui::text::{LayoutJob, TextFormat};
use eframe::egui::{self, Color32, Context, FontData, FontDefinitions, FontFamily, FontId, Galley};

/// The body font size (`font-size: 13.5px` on `:root`).
pub const BODY: f32 = 13.5;
/// Small text: labels, small buttons, the segmented control.
pub const SMALL: f32 = 12.0;

/// `line-height: normal` for this font: what text has where the CSS sets
/// no line height (captions, headings, paragraphs).
pub const NORMAL: f32 = 1.33;

pub const REGULAR: f32 = 400.0;
pub const SEMIBOLD: f32 = 600.0;
pub const BOLD: f32 = 700.0;

/// Paint light text on a dark fill. A browser on Windows thickens
/// light-on-dark text as it rasterises; egui does not, so the same text
/// looks thinner. Striking it a second time a fraction of a pixel along
/// thickens the stems without changing the text's width. `HYRUST_ON_DARK`
/// overrides the fraction, for tuning against the web app.
pub fn paint_on_dark(painter: &egui::Painter, at: egui::Pos2, galley: Arc<Galley>, color: Color32) {
    static SHIFT: std::sync::OnceLock<f32> = std::sync::OnceLock::new();
    let shift = *SHIFT.get_or_init(|| std::env::var("HYRUST_ON_DARK").ok().and_then(|v| v.parse().ok()).unwrap_or(0.25));
    if shift > 0.0 {
        painter.galley(at - egui::vec2(shift / 2.0, 0.0), Arc::clone(&galley), color);
        painter.galley(at + egui::vec2(shift / 2.0, 0.0), galley, color);
    } else {
        painter.galley(at, galley, color);
    }
}

/// Paint text whose colour is `colour` of where each part of it is: the
/// galley is made into its triangles (four corners a glyph) and each
/// corner given its own colour, so the colour runs through the letters.
pub fn paint_by(painter: &egui::Painter, at: egui::Pos2, galley: Arc<Galley>, colour: impl Fn(egui::Pos2) -> Color32) {
    let ctx = painter.ctx().clone();
    let shape = egui::epaint::ClippedShape { clip_rect: painter.clip_rect(), shape: egui::Shape::galley(at, galley, Color32::WHITE), transform_after_tessellation: egui::emath::TSTransform::IDENTITY };
    for part in ctx.tessellate(vec![shape], ctx.pixels_per_point()) {
        if let egui::epaint::Primitive::Mesh(mut mesh) = part.primitive {
            for v in &mut mesh.vertices {
                v.color = colour(v.pos);
            }
            painter.add(egui::Shape::mesh(mesh));
        }
    }
}

/// [`paint_by`] turned a quarter left, to read from the bottom up, its
/// middle at `centre` (the rail's sideways "admin").
pub fn paint_by_turned(painter: &egui::Painter, centre: egui::Pos2, galley: Arc<Galley>, colour: impl Fn(egui::Pos2) -> Color32) {
    let ctx = painter.ctx().clone();
    let half = galley.size() / 2.0;
    let shape = egui::epaint::ClippedShape { clip_rect: egui::Rect::EVERYTHING, shape: egui::Shape::galley(egui::Pos2::ZERO, galley, Color32::WHITE), transform_after_tessellation: egui::emath::TSTransform::IDENTITY };
    for part in ctx.tessellate(vec![shape], ctx.pixels_per_point()) {
        if let egui::epaint::Primitive::Mesh(mut mesh) = part.primitive {
            for v in &mut mesh.vertices {
                // right becomes up: (x, y) to (y, -x) about the middle
                let local = v.pos.to_vec2() - half;
                v.pos = centre + egui::vec2(local.y, -local.x);
                v.color = colour(v.pos);
            }
            painter.add(egui::Shape::mesh(mesh));
        }
    }
}

/// The optical size of "Segoe UI Variable Text".
const OPSZ: f32 = 10.5;

/// Load the interface font. Without it (not Windows 11) egui's own font is
/// used and weights have no effect.
pub fn install(ctx: &Context) {
    let mut fonts = FontDefinitions::default();
    let file = std::path::Path::new(r"C:\Windows\Fonts\SegUIVar.ttf");
    if let Ok(bytes) = std::fs::read(file) {
        let mut data = FontData::from_owned(bytes);
        data.tweak.coords = VariationCoords::new([(b"wght", REGULAR), (b"opsz", OPSZ)]);
        fonts.font_data.insert("ui".into(), Arc::new(data));
        fonts.families.entry(FontFamily::Proportional).or_default().insert(0, "ui".into());
    }
    // The booru's font stack ends at the system's monospace font, which on
    // Windows is Consolas: a file for each of its two weights.
    let fallback = fonts.families.get(&FontFamily::Monospace).cloned().unwrap_or_default();
    for (name, file) in [("mono", "consola.ttf"), ("mono-bold", "consolab.ttf")] {
        let mut family = fallback.clone();
        if let Ok(bytes) = std::fs::read(std::path::Path::new(r"C:\Windows\Fonts").join(file)) {
            let mut data = FontData::from_owned(bytes);
            // a browser on Windows counts the font's line gap as part of
            // its ascent, so the letters sit that much lower in the line
            data.tweak.y_offset_factor = 0.1709;
            fonts.font_data.insert(name.into(), Arc::new(data));
            family.insert(0, name.into());
        }
        fonts.families.insert(FontFamily::Name(name.into()), family);
    }
    ctx.set_fonts(fonts);
    ctx.global_style_mut(|s| {
        for (style, id) in s.text_styles.iter_mut() {
            if matches!(style, egui::TextStyle::Body | egui::TextStyle::Button) {
                id.size = BODY;
            }
        }
    });
}

pub fn font(size: f32) -> FontId {
    FontId::new(size, FontFamily::Proportional)
}

fn format(size: f32, weight: f32, color: Color32, line_height: f32) -> TextFormat {
    TextFormat {
        font_id: font(size),
        line_height: Some(size * line_height),
        color,
        coords: VariationCoords::new([(b"wght", weight), (b"opsz", OPSZ)]),
        ..TextFormat::default()
    }
}

/// One line of text. `line_height` is CSS's unitless `line-height`
/// (buttons and fields use 1.2). Pass `Color32::PLACEHOLDER` to choose the
/// colour when painting.
pub fn line(ctx: &Context, text: &str, size: f32, weight: f32, color: Color32, line_height: f32) -> Arc<Galley> {
    let job = LayoutJob::single_section(text.to_string(), format(size, weight, color, line_height));
    ctx.fonts_mut(|f| f.layout_job(job))
}

/// Paint one line from `x` with its letters in the middle of `rect`, top to
/// bottom, for text in a pill. The line's own box has more room under the
/// letters than over them, so centring that leaves them off; this goes by
/// the letters as drawn, from the tallest one's top down to the baseline.
pub fn in_middle(painter: &egui::Painter, rect: egui::Rect, x: f32, galley: Arc<Galley>, color: Color32) {
    let letters = galley.rows.first().and_then(|row| {
        let base = row.pos.y + row.glyphs.first()?.pos.y;
        let top = row.pos.y + row.visuals.mesh_bounds.top();
        (top.is_finite() && top < base).then_some((top + base) / 2.0)
    });
    let y = rect.center().y - letters.unwrap_or(galley.size().y / 2.0);
    let ppp = painter.ctx().pixels_per_point();
    painter.galley(egui::pos2(x, (y * ppp).round() / ppp), galley, color);
}

/// One line with CSS `letter-spacing`, in points.
pub fn spaced(ctx: &Context, text: &str, size: f32, weight: f32, color: Color32, line_height: f32, spacing: f32) -> Arc<Galley> {
    let job = LayoutJob::single_section(text.to_string(), TextFormat { extra_letter_spacing: spacing, ..format(size, weight, color, line_height) });
    ctx.fonts_mut(|f| f.layout_job(job))
}

/// Pass as a monospace line height for `line-height: normal`.
pub const MONO_NORMAL: f32 = 0.0;

/// The height of a line of the monospace font at `size` with
/// `line-height: normal`, as a browser on Windows works it out for
/// Consolas: its ascent and descent, each rounded to a whole pixel.
pub fn mono_line(size: f32) -> f32 {
    (size * 0.9199).round() + (size * 0.2510).round()
}

/// The booru's monospace font at a size; it has a regular and a bold.
pub fn mono_font(size: f32, bold: bool) -> FontId {
    FontId::new(size, FontFamily::Name(if bold { "mono-bold" } else { "mono" }.into()))
}

/// One line in the booru's monospace font. Weights of 600 and up are its
/// bold, as a browser picks for a font with only two weights.
/// `spacing` is CSS `letter-spacing` in points.
pub fn mono(ctx: &Context, text: &str, size: f32, weight: f32, color: Color32, line_height: f32, spacing: f32) -> Arc<Galley> {
    let format = TextFormat { font_id: mono_font(size, weight >= 600.0), line_height: Some(if line_height > 0.0 { size * line_height } else { mono_line(size) }), color, extra_letter_spacing: spacing, ..TextFormat::default() };
    ctx.fonts_mut(|f| f.layout_job(LayoutJob::single_section(text.to_string(), format)))
}

/// Monospace text wrapped at `width` (a path, an address, a log line):
/// broken anywhere once a word is wider than the room.
pub fn wrapped_mono(ctx: &Context, text: &str, size: f32, color: Color32, width: f32) -> Arc<Galley> {
    let format = TextFormat { font_id: mono_font(size, false), line_height: Some(mono_line(size)), color, ..TextFormat::default() };
    let mut job = LayoutJob::single_section(text.to_string(), format);
    job.wrap.max_width = width;
    job.wrap.break_anywhere = true;
    ctx.fonts_mut(|f| f.layout_job(job))
}

/// Text wrapped at `width`.
pub fn wrapped(ctx: &Context, text: &str, size: f32, weight: f32, color: Color32, line_height: f32, width: f32) -> Arc<Galley> {
    let mut job = LayoutJob::single_section(text.to_string(), format(size, weight, color, line_height));
    job.wrap.max_width = width;
    ctx.fonts_mut(|f| f.layout_job(job))
}

/// Text wrapped at `width` to at most `rows` lines, the last ending in an
/// ellipsis when there was more (CSS `text-overflow: ellipsis`, or
/// `-webkit-line-clamp` for more than one row).
#[allow(clippy::too_many_arguments)]
pub fn clipped(ctx: &Context, text: &str, size: f32, weight: f32, color: Color32, line_height: f32, width: f32, rows: usize) -> Arc<Galley> {
    let mut job = LayoutJob::single_section(text.to_string(), format(size, weight, color, line_height));
    job.wrap.max_width = width.max(1.0);
    job.wrap.max_rows = rows.max(1);
    job.wrap.break_anywhere = rows <= 1;
    job.wrap.overflow_character = Some('\u{2026}');
    ctx.fonts_mut(|f| f.layout_job(job))
}

/// Text as stream mode shows it: where its lines are, not what they say.
pub fn smudge(painter: &egui::Painter, at: egui::Pos2, galley: &Galley, color: Color32) {
    for row in &galley.rows {
        let r = row.rect().translate(at.to_vec2());
        if r.width() < 1.0 {
            continue;
        }
        let h = (r.height() * 0.52).min(22.0);
        // soft at the edges: a wide faint bar, a narrower one on it
        for (grow, k) in [(2.0, 0.10), (0.0, 0.16)] {
            let bar = egui::Rect::from_center_size(r.center(), egui::vec2(r.width(), h)).expand(grow);
            painter.rect_filled(bar, bar.height() / 2.0, color.gamma_multiply(k));
        }
    }
}

/// [`smudge`] when `veiled`, else the text itself.
pub fn put(painter: &egui::Painter, at: egui::Pos2, galley: Arc<Galley>, color: Color32, veiled: bool) {
    if veiled {
        smudge(painter, at, &galley, color);
    } else {
        painter.galley(at, galley, color);
    }
}
