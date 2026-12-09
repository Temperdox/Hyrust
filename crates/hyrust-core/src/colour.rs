//! Ambient colour: what colour a picture leans to, and what colour a screen
//! of pictures gives the booru's ground.
//!
//! Worked in OKLab / OKLCH (Björn Ottosson's perceptual colour space), not
//! in RGB: there lightness, colourfulness (chroma) and hue are apart, so
//! "dark, but recognisably blue" can be asked for directly, and averaging
//! two colours does not turn them grey.
//!
//! The steps, each one function:
//!
//! 1. [`sample`]: one picture's signature, worked out once (by the server
//!    from the thumbnail it keeps, or by the app from the thumbnail it
//!    fetched). Black, white and greys are left out; what is left votes, by
//!    its chroma, for one of 36 slices of the hue circle. Skin, fur and warm
//!    light (light, mildly coloured oranges) count for half. Kept: how much
//!    of the picture has colour at all, and its two strongest hues.
//! 2. [`ColourSig::encode`] / [`ColourSig::decode`]: ten bytes, sent with
//!    each post as twenty hex digits.
//! 3. [`choose`]: the colour of a screen. The signatures of the posts on
//!    screen vote again, each by how much of it is in sight; the hue most
//!    of them lean to wins, with how sure that is (a screen of every colour
//!    gives a faint tint, not a random one) and a second hue for the glow.
//! 4. [`tint`]: a surface of the theme moved towards that hue, keeping its
//!    own lightness: the page stays as dark as the theme made it, cards
//!    stay lighter than the page, only the hue changes.
//!
//! The web booru (`apps/booru/index.html`) carries the same steps 3 and 4 in
//! JavaScript; keep the two in step.

/// Slices of the hue circle, 10 degrees each.
const BINS: usize = 36;
/// Lightness below which a pixel is black and above which it is white.
const BLACK: f32 = 0.15;
const WHITE: f32 = 0.92;
/// Chroma below which a pixel is grey.
const GREY: f32 = 0.035;
/// Less of a picture than this in colour: it has no colour (line art,
/// greyscale, a photo of snow).
const MIN_COVERAGE: f32 = 0.06;

/// One of a picture's colours: its hue in degrees, its chroma, and its
/// share of the picture's colour (0 to 1).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Swatch {
    pub hue: f32,
    pub chroma: f32,
    pub share: f32,
}

/// What colour a picture leans to.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ColourSig {
    /// How much of the picture has colour at all, 0 to 1.
    pub coverage: f32,
    /// Its strongest hue and, if far enough from it and strong enough, its
    /// second. None for a picture with no colour.
    pub swatches: [Option<Swatch>; 2],
}

/// sRGB (0 to 255) to linear light.
fn linear(c: u8) -> f32 {
    let c = f32::from(c) / 255.0;
    if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
}

/// Linear light to sRGB, 0 to 1 (outside it when out of gamut).
fn gamma(c: f32) -> f32 {
    if c <= 0.003_130_8 { c * 12.92 } else { 1.055 * c.powf(1.0 / 2.4) - 0.055 }
}

/// sRGB to OKLab (L, a, b).
pub fn oklab(rgb: [u8; 3]) -> [f32; 3] {
    let [r, g, b] = rgb.map(linear);
    let l = (0.412_221_47 * r + 0.536_332_55 * g + 0.051_445_995 * b).cbrt();
    let m = (0.211_903_5 * r + 0.680_699_5 * g + 0.107_396_96 * b).cbrt();
    let s = (0.088_302_46 * r + 0.281_718_85 * g + 0.629_978_7 * b).cbrt();
    [
        0.210_454_26 * l + 0.793_617_8 * m - 0.004_072_047 * s,
        1.977_998_5 * l - 2.428_592_2 * m + 0.450_593_7 * s,
        0.025_904_037 * l + 0.782_771_77 * m - 0.808_675_77 * s,
    ]
}

/// OKLab to linear sRGB (unclamped).
fn lab_to_linear([l0, a, b]: [f32; 3]) -> [f32; 3] {
    let l = (l0 + 0.396_337_78 * a + 0.215_803_76 * b).powi(3);
    let m = (l0 - 0.105_561_346 * a - 0.063_854_17 * b).powi(3);
    let s = (l0 - 0.089_484_18 * a - 1.291_485_5 * b).powi(3);
    [
        4.076_741_7 * l - 3.307_711_6 * m + 0.230_969_94 * s,
        -1.268_438 * l + 2.609_757_4 * m - 0.341_319_38 * s,
        -0.004_196_086_3 * l - 0.703_418_6 * m + 1.707_614_7 * s,
    ]
}

/// OKLCH to sRGB, the chroma lowered until it fits (a dark yellow cannot be
/// as colourful as a dark blue).
pub fn from_oklch(l: f32, chroma: f32, hue: f32) -> [u8; 3] {
    let (sin, cos) = hue.to_radians().sin_cos();
    let fits = |c: f32| lab_to_linear([l, c * cos, c * sin]).iter().all(|v| (-0.000_1..=1.000_1).contains(v));
    let mut c = chroma.max(0.0);
    if !fits(c) {
        let (mut lo, mut hi) = (0.0, c);
        for _ in 0..16 {
            let mid = (lo + hi) / 2.0;
            if fits(mid) { lo = mid } else { hi = mid }
        }
        c = lo;
    }
    lab_to_linear([l, c * cos, c * sin]).map(|v| (gamma(v.clamp(0.0, 1.0)) * 255.0).round() as u8)
}

/// OKLab's (a, b) as chroma and hue in degrees.
fn polar(a: f32, b: f32) -> (f32, f32) {
    ((a * a + b * b).sqrt(), b.atan2(a).to_degrees().rem_euclid(360.0))
}

/// How much a pixel's colour counts: skin, fur and warm light (light,
/// mildly coloured, orange) are in nearly every picture of people and
/// animals; counted in full every screen would be orange.
fn warmth_weight(l: f32, c: f32, h: f32) -> f32 {
    if (25.0..=85.0).contains(&h) && c < 0.13 && l > 0.45 { 0.45 } else { 1.0 }
}

/// A circular histogram of hues: each slice's weight, and the sums that
/// give the mean hue and chroma of what fell in it.
#[derive(Clone)]
struct Wheel {
    mass: [f32; BINS],
    a: [f32; BINS],
    b: [f32; BINS],
    chroma: [f32; BINS],
}

impl Wheel {
    fn new() -> Self {
        Self { mass: [0.0; BINS], a: [0.0; BINS], b: [0.0; BINS], chroma: [0.0; BINS] }
    }

    fn add(&mut self, hue: f32, chroma: f32, weight: f32) {
        let i = ((hue.rem_euclid(360.0) / 360.0 * BINS as f32) as usize).min(BINS - 1);
        let (sin, cos) = hue.to_radians().sin_cos();
        self.mass[i] += weight;
        self.a[i] += cos * weight;
        self.b[i] += sin * weight;
        self.chroma[i] += chroma * weight;
    }

    fn total(&self) -> f32 {
        self.mass.iter().sum()
    }

    /// Count slice `i` for `by` of what it weighed.
    fn scale(&mut self, i: usize, by: f32) {
        self.mass[i] *= by;
        self.a[i] *= by;
        self.b[i] *= by;
        self.chroma[i] *= by;
    }

    /// Each slice with half of each neighbour's weight: a hue on a slice's
    /// edge does not lose to a narrower one.
    fn smoothed(&self, i: usize) -> f32 {
        self.mass[i] + 0.5 * (self.mass[(i + 1) % BINS] + self.mass[(i + BINS - 1) % BINS])
    }

    /// The strongest slice whose centre is more than `away` slices from
    /// every slice in `not`.
    fn peak(&self, not: &[usize], away: usize) -> Option<usize> {
        let far = |i: usize| not.iter().all(|&j| {
            let d = i.abs_diff(j);
            d.min(BINS - d) > away
        });
        (0..BINS).filter(|&i| far(i)).max_by(|&x, &y| self.smoothed(x).total_cmp(&self.smoothed(y))).filter(|&i| self.smoothed(i) > 0.0)
    }

    /// The colour around slice `i` (it and its neighbours): the mean hue
    /// (as an angle, so 350 and 10 make 0, not 180), the mean chroma, and
    /// the weight.
    fn around(&self, i: usize) -> (f32, f32, f32) {
        let (mut m, mut a, mut b, mut c) = (0.0, 0.0, 0.0, 0.0);
        for j in [(i + BINS - 1) % BINS, i, (i + 1) % BINS] {
            m += self.mass[j];
            a += self.a[j];
            b += self.b[j];
            c += self.chroma[j];
        }
        let hue = b.atan2(a).to_degrees().rem_euclid(360.0);
        (hue, if m > 0.0 { c / m } else { 0.0 }, m)
    }
}

/// A picture's signature, from its pixels (RGBA, `width` by `height`, as a
/// thumbnail is). Read at most 48 by 48, each cell the average of the
/// pixels under it.
pub fn sample(rgba: &[u8], width: usize, height: usize) -> ColourSig {
    if width == 0 || height == 0 || rgba.len() < width * height * 4 {
        return ColourSig::default();
    }
    let (cols, rows) = (width.min(48), height.min(48));
    let mut wheel = Wheel::new();
    let (mut seen, mut coloured) = (0.0f32, 0.0f32);
    for cy in 0..rows {
        let (y0, y1) = (cy * height / rows, ((cy + 1) * height / rows).max(cy * height / rows + 1));
        for cx in 0..cols {
            let (x0, x1) = (cx * width / cols, ((cx + 1) * width / cols).max(cx * width / cols + 1));
            let mut sum = [0u64; 4];
            for y in y0..y1 {
                let row = &rgba[(y * width + x0) * 4..(y * width + x1) * 4];
                for p in row.as_chunks::<4>().0 {
                    let a = u64::from(p[3]);
                    sum[0] += u64::from(p[0]) * a;
                    sum[1] += u64::from(p[1]) * a;
                    sum[2] += u64::from(p[2]) * a;
                    sum[3] += a;
                }
            }
            let n = ((x1 - x0) * (y1 - y0)) as u64;
            // see-through: not part of the picture
            if sum[3] < 128 * n || sum[3] == 0 {
                continue;
            }
            seen += 1.0;
            let rgb = [0, 1, 2].map(|i| (sum[i] / sum[3]) as u8);
            let [l, a, b] = oklab(rgb);
            let (c, h) = polar(a, b);
            if !(BLACK..=WHITE).contains(&l) || c < GREY {
                continue;
            }
            coloured += 1.0;
            wheel.add(h, c, c * warmth_weight(l, c, h));
        }
    }
    let coverage = if seen > 0.0 { coloured / seen } else { 0.0 };
    let total = wheel.total();
    if coverage < MIN_COVERAGE || total <= 0.0 {
        return ColourSig { coverage, swatches: [None, None] };
    }
    let Some(first) = wheel.peak(&[], 0) else { return ColourSig { coverage, swatches: [None, None] } };
    let (h1, c1, m1) = wheel.around(first);
    // a second colour at least 40 degrees off, with a fair part of the picture
    let second = wheel.peak(&[first], 3).map(|i| wheel.around(i)).filter(|(_, _, m)| *m >= 0.15 * total);
    ColourSig {
        coverage,
        swatches: [Some(Swatch { hue: h1, chroma: c1, share: (m1 / total).min(1.0) }), second.map(|(h, c, m)| Swatch { hue: h, chroma: c, share: (m / total).min(1.0) })],
    }
}

impl ColourSig {
    /// Ten bytes: a version, the coverage, then each swatch as its hue (two
    /// bytes), chroma and share; a chroma of 0 is no swatch.
    pub fn encode(&self) -> [u8; 10] {
        let mut out = [0u8; 10];
        out[0] = 1;
        out[1] = (self.coverage.clamp(0.0, 1.0) * 255.0).round() as u8;
        for (k, s) in self.swatches.iter().enumerate() {
            let Some(s) = s else { continue };
            let at = 2 + k * 4;
            let hue = ((s.hue.rem_euclid(360.0) / 360.0) * 65535.0).round() as u16;
            out[at..at + 2].copy_from_slice(&hue.to_be_bytes());
            out[at + 2] = (s.chroma * 800.0).round().clamp(1.0, 255.0) as u8;
            out[at + 3] = (s.share.clamp(0.0, 1.0) * 255.0).round() as u8;
        }
        out
    }

    pub fn decode(bytes: &[u8]) -> Option<Self> {
        if bytes.len() != 10 || bytes[0] != 1 {
            return None;
        }
        let swatch = |at: usize| {
            (bytes[at + 2] > 0).then(|| Swatch {
                hue: f32::from(u16::from_be_bytes([bytes[at], bytes[at + 1]])) / 65535.0 * 360.0,
                chroma: f32::from(bytes[at + 2]) / 800.0,
                share: f32::from(bytes[at + 3]) / 255.0,
            })
        };
        Some(Self { coverage: f32::from(bytes[1]) / 255.0, swatches: [swatch(2), swatch(6)] })
    }

    /// As sent with a post: twenty hex digits.
    pub fn to_hex(&self) -> String {
        self.encode().iter().map(|b| format!("{b:02x}")).collect()
    }

    pub fn from_hex(hex: &str) -> Option<Self> {
        if hex.len() != 20 || !hex.is_ascii() {
            return None;
        }
        let bytes: Option<Vec<u8>> = (0..10).map(|i| u8::from_str_radix(&hex[i * 2..i * 2 + 2], 16).ok()).collect();
        Self::decode(&bytes?)
    }
}

/// The colour a screen of pictures gives the page.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Scene {
    /// The hue most of the screen leans to, in degrees.
    pub hue: f32,
    /// How strongly, 0 to 1: how much of what is in sight has colour,
    /// times how much of that colour is this hue. A screen of every colour,
    /// or of mostly grey pictures, gives a faint tint.
    pub strength: f32,
    /// A second hue, at least 60 degrees off, and how strong it is: for the
    /// glow in a corner.
    pub second: Option<(f32, f32)>,
}

/// The colour of a screen: each post's signature and how much of it is in
/// sight (0 to 1). None: nothing in sight has colour (the colour stays as
/// it was).
pub fn choose(posts: &[(ColourSig, f32)]) -> Option<Scene> {
    pick(posts, None)
}

/// How worn each hue is from having been the screen's colour lately. A
/// library that leans one way (skin and warm light make most pictures a
/// little red) would otherwise give the same ground all the way down a
/// page. Each time a screen's colour is chosen, the hue chosen wears (it
/// and its neighbours), and every hue recovers a little; a worn hue counts
/// for less in the next choice, down to `WEAR_MOST` less, so other hues
/// in sight get their turn and the worn one comes back after a few
/// screens. A worn hue still wins a screen that has nothing else.
///
/// One slot a slice of the hue wheel: wearing, recovering and weighing
/// are a fixed 36 steps whatever was shown before, with nothing kept of
/// the screens themselves.
#[derive(Clone, Debug, PartialEq)]
pub struct Recent {
    worn: [f32; BINS],
}

impl Default for Recent {
    fn default() -> Self {
        Self { worn: [0.0; BINS] }
    }
}

/// What a showing wears the hue's own slice, and the slices one and two
/// away; what is left of the wear after each choice; and how much less a
/// fully worn hue counts.
const WEAR: [f32; 3] = [0.34, 0.22, 0.10];
const WEAR_KEPT: f32 = 0.82;
const WEAR_MOST: f32 = 0.85;

impl Recent {
    /// A screen was given this hue.
    pub fn showed(&mut self, hue: f32) {
        for w in &mut self.worn {
            *w *= WEAR_KEPT;
        }
        let at = ((hue.rem_euclid(360.0) / 360.0 * BINS as f32) as usize).min(BINS - 1);
        self.worn[at] = (self.worn[at] + WEAR[0]).min(1.0);
        for (away, add) in WEAR.iter().enumerate().skip(1) {
            for i in [(at + away) % BINS, (at + BINS - away) % BINS] {
                self.worn[i] = (self.worn[i] + add).min(1.0);
            }
        }
    }

    /// How much a hue's slice counts now: 1 fresh, least when worn out.
    fn weight(&self, i: usize) -> f32 {
        1.0 - WEAR_MOST * self.worn[i]
    }

    /// The same for a hue in degrees (for the settings page and tests).
    pub fn weight_of(&self, hue: f32) -> f32 {
        self.weight(((hue.rem_euclid(360.0) / 360.0 * BINS as f32) as usize).min(BINS - 1))
    }
}

/// [`choose`], with the hues shown lately counting for less, and the hue
/// chosen noted as shown.
pub fn choose_fresh(posts: &[(ColourSig, f32)], recent: &mut Recent) -> Option<Scene> {
    let scene = pick(posts, Some(recent))?;
    recent.showed(scene.hue);
    Some(scene)
}

fn pick(posts: &[(ColourSig, f32)], recent: Option<&Recent>) -> Option<Scene> {
    let mut wheel = Wheel::new();
    let (mut sight, mut coloured) = (0.0f32, 0.0f32);
    for (sig, visible) in posts {
        let visible = visible.clamp(0.0, 1.0);
        sight += visible;
        coloured += visible * sig.coverage.min(1.0);
        for s in sig.swatches.iter().flatten() {
            // vivid colours speak louder than faint ones, up to a point
            let vivid = (s.chroma / 0.12).clamp(0.25, 1.5);
            wheel.add(s.hue, s.chroma, visible * sig.coverage.sqrt() * s.share * vivid);
        }
    }
    if let Some(recent) = recent {
        for i in 0..BINS {
            wheel.scale(i, recent.weight(i));
        }
    }
    let total = wheel.total();
    if total <= 0.0 || sight <= 0.0 {
        return None;
    }
    let first = wheel.peak(&[], 0)?;
    let (hue, _, mass) = wheel.around(first);
    let agreement = (mass / total).clamp(0.0, 1.0);
    let colourful = (coloured / sight).clamp(0.0, 1.0);
    // a screen half in colour, most of it one hue, is a strong tint already
    let strength = ((agreement * 1.25).min(1.0) * (colourful * 2.0).min(1.0)).sqrt();
    let second = wheel.peak(&[first], 5).map(|i| wheel.around(i)).filter(|(_, _, m)| *m >= 0.2 * total).map(|(h, _, m)| (h, (m / total * 2.0).min(1.0) * strength));
    Some(Scene { hue, strength, second })
}

/// The chroma the page's grounds take for a scene of `strength` (0 to 1),
/// at the setting's `amount` (its 10 to 100 percent as 0.1 to 1): enough
/// to name the hue, never enough to light the page up.
pub fn ground_chroma(strength: f32, amount: f32) -> f32 {
    (0.012 + 0.05 * strength.clamp(0.0, 1.0)) * (amount.clamp(0.1, 1.0) * 1.6).min(1.6)
}

/// A surface of the theme moved towards `hue` at `chroma`, `t` of the way
/// (0: the theme's own), keeping its lightness, which is capped at `max_l`
/// (a ground never grows lighter than that, however the theme is made).
pub fn tint(surface: [u8; 3], hue: f32, chroma: f32, t: f32, max_l: f32) -> [u8; 3] {
    let t = t.clamp(0.0, 1.0);
    if t <= 0.0 {
        return surface;
    }
    let [l, a, b] = oklab(surface);
    let (sin, cos) = hue.to_radians().sin_cos();
    let (a2, b2) = (a + (chroma * cos - a) * t, b + (chroma * sin - b) * t);
    let (c, h) = polar(a2, b2);
    from_oklch(l.min(max_l), c, h)
}

/// The colour of the glow a second hue makes: dark and soft.
pub fn glow(hue: f32, strength: f32) -> [u8; 3] {
    from_oklch(0.36, 0.05 + 0.07 * strength.clamp(0.0, 1.0), hue)
}

/// The way from hue `from` to `to` the short way round, `t` of it.
pub fn hue_between(from: f32, to: f32, t: f32) -> f32 {
    let d = (to - from + 540.0).rem_euclid(360.0) - 180.0;
    (from + d * t).rem_euclid(360.0)
}

/// How far apart two hues are, in degrees (0 to 180).
pub fn hue_distance(x: f32, y: f32) -> f32 {
    let d = (x - y).rem_euclid(360.0);
    d.min(360.0 - d)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn solid(rgb: [u8; 3], n: usize) -> Vec<u8> {
        (0..n * n).flat_map(|_| [rgb[0], rgb[1], rgb[2], 255]).collect()
    }

    #[test]
    fn oklab_round_trips() {
        for rgb in [[255, 0, 0], [20, 90, 200], [240, 200, 40], [30, 30, 30], [128, 64, 200]] {
            let [l, a, b] = oklab(rgb);
            let (c, h) = polar(a, b);
            let back = from_oklch(l, c, h);
            for i in 0..3 {
                assert!(back[i].abs_diff(rgb[i]) <= 1, "{rgb:?} -> {back:?}");
            }
        }
    }

    #[test]
    fn black_white_and_grey_have_no_colour() {
        for rgb in [[0, 0, 0], [255, 255, 255], [128, 128, 128], [250, 248, 245]] {
            let sig = sample(&solid(rgb, 32), 32, 32);
            assert_eq!(sig.swatches[0], None, "{rgb:?}");
        }
    }

    #[test]
    fn line_art_on_white_with_a_little_colour_has_none() {
        // white paper, black lines, a small blue mark: 3% in colour
        let mut px = solid([255, 255, 255], 40);
        for i in 0..1600 {
            if i % 5 == 0 {
                px[i * 4..i * 4 + 3].copy_from_slice(&[10, 10, 10]);
            }
        }
        for i in 0..48 {
            px[i * 4..i * 4 + 3].copy_from_slice(&[30, 80, 220]);
        }
        assert_eq!(sample(&px, 40, 40).swatches[0], None);
    }

    #[test]
    fn a_blue_picture_is_blue_and_survives_its_ten_bytes() {
        let sig = sample(&solid([30, 80, 220], 32), 32, 32);
        let s = sig.swatches[0].unwrap();
        assert!(hue_distance(s.hue, 264.0) < 8.0, "{}", s.hue);
        assert!(sig.coverage > 0.99);
        let back = ColourSig::from_hex(&sig.to_hex()).unwrap();
        let b = back.swatches[0].unwrap();
        assert!(hue_distance(b.hue, s.hue) < 0.1 && (b.chroma - s.chroma).abs() < 0.002);
        assert_eq!(back.swatches[1], None);
    }

    #[test]
    fn two_colours_give_two_swatches() {
        // left half green, right half magenta
        let px: Vec<u8> = (0..32 * 32).flat_map(|i| if i % 32 < 16 { [40, 170, 60, 255] } else { [200, 40, 180, 255] }).collect();
        let sig = sample(&px, 32, 32);
        let (a, b) = (sig.swatches[0].unwrap(), sig.swatches[1].unwrap());
        assert!(hue_distance(a.hue, b.hue) > 90.0, "{a:?} {b:?}");
    }

    #[test]
    fn skin_counts_for_less_than_a_vivid_colour() {
        // most of the picture a light skin tone, a third a vivid teal
        let px: Vec<u8> = (0..30 * 30).flat_map(|i| if i % 30 < 18 { [225, 180, 150, 255] } else { [20, 170, 170, 255] }).collect();
        let sig = sample(&px, 30, 30);
        let s = sig.swatches[0].unwrap();
        assert!(hue_distance(s.hue, 195.0) < 30.0, "teal should win: {s:?}");
    }

    #[test]
    fn a_screen_takes_the_hue_most_posts_lean_to() {
        let blue = sample(&solid([30, 80, 220], 16), 16, 16);
        let red = sample(&solid([220, 40, 40], 16), 16, 16);
        let grey = sample(&solid([120, 120, 120], 16), 16, 16);
        let scene = choose(&[(blue, 1.0), (blue, 1.0), (blue, 0.5), (red, 1.0)]).unwrap();
        assert!(hue_distance(scene.hue, blue.swatches[0].unwrap().hue) < 10.0);
        assert!(scene.strength > 0.6, "{scene:?}");
        // the same blue among greys is a fainter tint
        let faint = choose(&[(blue, 1.0), (grey, 1.0), (grey, 1.0), (grey, 1.0), (grey, 1.0), (grey, 1.0)]).unwrap();
        assert!(faint.strength < scene.strength, "{faint:?}");
        assert_eq!(choose(&[(grey, 1.0)]), None);
    }

    #[test]
    fn a_hue_shown_again_and_again_gives_way() {
        // a screen two thirds red and one third blue, screen after screen
        let (red, blue) = (sample(&solid([200, 40, 40], 40), 40, 40), sample(&solid([40, 70, 200], 40), 40, 40));
        let posts = vec![(red, 1.0), (red, 1.0), (blue, 1.0)];
        let red_hue = choose(&posts).unwrap().hue;
        let mut recent = Recent::default();
        let hues: Vec<f32> = (0..12).map(|_| choose_fresh(&posts, &mut recent).unwrap().hue).collect();
        assert!(hue_distance(hues[0], red_hue) < 1.0, "the first screen is the red it leans to");
        let blues = hues.iter().filter(|h| hue_distance(**h, red_hue) > 90.0).count();
        assert!((3..=9).contains(&blues), "red and blue take turns: {hues:?}");
        // a screen with only red on it is red however worn red is
        let only_red = vec![(red, 1.0)];
        for _ in 0..20 {
            assert!(hue_distance(choose_fresh(&only_red, &mut recent).unwrap().hue, red_hue) < 1.0);
        }
        assert!(recent.weight_of(red_hue) < 0.2 && recent.weight_of(red_hue + 180.0) > 0.99);
        // and left alone it recovers
        for _ in 0..30 {
            recent.showed(red_hue + 180.0);
        }
        assert!(recent.weight_of(red_hue) > 0.95);
    }

    #[test]
    fn grounds_stay_dark_and_keep_their_order() {
        let (page, card) = ([20, 14, 22], [36, 26, 40]);
        let chroma = ground_chroma(1.0, 1.0);
        let (p, c) = (tint(page, 140.0, chroma, 1.0, 0.3), tint(card, 140.0, chroma, 1.0, 0.3));
        let (lp, lc) = (oklab(p)[0], oklab(c)[0]);
        assert!(lp < lc, "the card stays lighter than the page");
        assert!(lc <= 0.31, "{lc}");
        // and it is green now
        let (_, h) = polar(oklab(c)[1], oklab(c)[2]);
        assert!(hue_distance(h, 140.0) < 15.0, "{h}");
    }

    #[test]
    fn hues_meet_the_short_way_round() {
        assert!(hue_distance(hue_between(350.0, 10.0, 0.5), 0.0) < 0.01);
        assert!(hue_distance(hue_between(10.0, 350.0, 0.5), 0.0) < 0.01);
    }
}
