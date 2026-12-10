//! The web app's icons (`components/Icons.tsx`): the same SVG shapes,
//! with the same path data, drawn by egui. No icon font, no image files.
//!
//! An [`Icon`] is a view box, the size it is shown at, how it is drawn
//! (stroked 1.8 wide with round ends, or filled) and its parts. To add
//! one, copy the SVG's parts as they are.

use eframe::egui::{Color32, Painter, Pos2, Rect, Shape, Stroke, Vec2, pos2, vec2};

use super::paint;

#[derive(Clone, Copy, Debug)]
pub enum Part {
    /// An SVG path's `d`.
    Path(&'static str),
    /// `cx`, `cy`, `r`.
    Circle(f32, f32, f32),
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

use Part::{Circle, Path, Rect as Box};

pub const GRID: Icon = line(&[Box(3.0, 3.0, 7.5, 7.5, 2.0), Box(13.5, 3.0, 7.5, 7.5, 2.0), Box(3.0, 13.5, 7.5, 7.5, 2.0), Box(13.5, 13.5, 7.5, 7.5, 2.0)]);
/// Two stacked units with their lights: this computer's own server.
pub const SERVER: Icon = line(&[Box(3.0, 4.0, 18.0, 7.0, 2.0), Box(3.0, 13.0, 18.0, 7.0, 2.0), Path("M7 7.5h.01M7 16.5h.01M11 7.5h6M11 16.5h6")]);
pub const IMPORT: Icon = line(&[Path("M12 3v12M7 10l5 5 5-5"), Path("M4 17v2a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2v-2")]);
pub const INBOX_TRAY: Icon = line(&[Path("M3 13h5l1.5 2.5h5L16 13h5"), Path("M5 5h14l2 8v6a1 1 0 0 1-1 1H4a1 1 0 0 1-1-1v-6z")]);
pub const ARCHIVE_BOX: Icon = line(&[Box(3.0, 4.0, 18.0, 4.0, 1.0), Path("M5 8v11a1 1 0 0 0 1 1h12a1 1 0 0 0 1-1V8M10 12h4")]);
pub const TRASH_CAN: Icon = line(&[Path("M4 7h16M10 11v6M14 11v6M6 7l1 13h10l1-13M9 7V4h6v3")]);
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
pub const HEART: Icon = line(&[Path("M12 20s-7-4.4-9.3-8.8A5 5 0 0 1 12 6.3a5 5 0 0 1 9.3 4.9C19 15.6 12 20 12 20z")]);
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
pub const AUDIT: Icon = line(&[Path("M11 21H6a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h9a2 2 0 0 1 2 2v5"), Path("M8 8h5M8 12h3"), Circle(16.5, 16.5, 4.5), Path("M16.5 14.5v2.2l1.4 1")]);
pub const DUPLICATES: Icon = line(&[Box(3.0, 7.0, 12.0, 12.0, 2.0), Path("M9 7V5a2 2 0 0 1 2-2h8a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2h-2"), Path("M6.5 13.5l2 2 3.5-4")]);
pub const QUALITY: Icon = line(&[Box(3.0, 4.0, 18.0, 16.0, 2.0), Path("M7 16v-3h3v-3h3V7h4")]);
pub const BAR_CHART: Icon = line(&[Path("M2 21h20"), Path("M4 21v-5h3.5v5M10.25 21v-8h3.5v8M16.5 21V10H20v11"), Path("M4 10l5-5 3 3 7-7M15.5 1H19v3.5")]);
pub const COG: Icon = line(&[
    Path("M21.9 10.4 L21.9 13.6 L19.1 14.0 L18.5 15.6 L20.1 17.9 L17.9 20.1 L15.6 18.5 L14.0 19.1 L13.6 21.9 L10.4 21.9 L10.0 19.1 L8.4 18.5 L6.1 20.1 L3.9 17.9 L5.5 15.6 L4.9 14.0 L2.1 13.6 L2.1 10.4 L4.9 10.0 L5.5 8.4 L3.9 6.1 L6.1 3.9 L8.4 5.5 L10.0 4.9 L10.4 2.1 L13.6 2.1 L14.0 4.9 L15.6 5.5 L17.9 3.9 L20.1 6.1 L18.5 8.4 L19.1 10.0Z"),
    Circle(12.0, 12.0, 3.5),
]);
pub const PLAY: Icon = Icon { view: 24.0, size: 12.0, stroke: None, parts: &[Path("M7 4.5v15l12-7.5z")] };
pub const PAUSE: Icon = Icon { view: 24.0, size: 12.0, stroke: None, parts: &[Box(5.0, 4.0, 5.0, 16.0, 1.5), Box(14.0, 4.0, 5.0, 16.0, 1.5)] };
pub const DOTS: Icon = Icon { view: 24.0, size: 14.0, stroke: None, parts: &[Circle(5.0, 12.0, 2.2), Circle(12.0, 12.0, 2.2), Circle(19.0, 12.0, 2.2)] };
pub const GRIP: Icon =
    Icon { view: 24.0, size: 16.0, stroke: None, parts: &[Circle(9.0, 6.0, 1.8), Circle(15.0, 6.0, 1.8), Circle(9.0, 12.0, 1.8), Circle(15.0, 12.0, 1.8), Circle(9.0, 18.0, 1.8), Circle(15.0, 18.0, 1.8)] };
/// A tab's close cross: drawn, not the × character.
pub const CLOSE: Icon = Icon { view: 10.0, size: 8.0, stroke: Some(1.7), parts: &[Path("M1.5 1.5l7 7M8.5 1.5l-7 7")] };

/// Draw an icon centred on `centre`, in `color` (SVG's `currentColor`).
pub fn paint(painter: &Painter, icon: &Icon, centre: Pos2, color: Color32) {
    let scale = icon.size / icon.view;
    let origin = centre - Vec2::splat(icon.size / 2.0);
    let place = |p: Pos2| origin + p.to_vec2() * scale;
    for part in icon.parts {
        match *part {
            Part::Circle(cx, cy, r) => match icon.stroke {
                Some(w) => {
                    painter.circle_stroke(place(pos2(cx, cy)), r * scale, Stroke::new(w * scale, color));
                }
                None => {
                    painter.circle_filled(place(pos2(cx, cy)), r * scale, color);
                }
            },
            Part::Rect(x, y, w, h, rx) => {
                let rect = Rect::from_min_size(place(pos2(x, y)), vec2(w, h) * scale);
                match icon.stroke {
                    Some(sw) => {
                        painter.rect_stroke(rect, paint::corner(rx * scale), Stroke::new(sw * scale, color), eframe::egui::StrokeKind::Middle);
                    }
                    None => {
                        painter.rect_filled(rect, paint::corner(rx * scale), color);
                    }
                }
            }
            Part::Path(d) => {
                for sub in flatten(d) {
                    let points: Vec<Pos2> = sub.points.iter().map(|p| place(*p)).collect();
                    match icon.stroke {
                        Some(w) => {
                            let width = w * scale;
                            // round ends and joins: a dot at every corner
                            for &i in &sub.corners {
                                painter.circle_filled(points[i], width / 2.0, color);
                            }
                            let shape = if sub.closed { Shape::closed_line(points, Stroke::new(width, color)) } else { Shape::line(points, Stroke::new(width, color)) };
                            painter.add(shape);
                        }
                        None => {
                            painter.add(Shape::convex_polygon(points, color, Stroke::NONE));
                        }
                    }
                }
            }
        }
    }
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
        for icon in [GRID, IMPORT, INBOX_TRAY, ARCHIVE_BOX, TRASH_CAN, REFRESH, LOGOUT, PLUS, SUN, MOON, CHART, KEY, BELL, GEAR, CHEVRON, CALENDAR_CHECK, ROUND_KEY, USERS, AUDIT, DUPLICATES, QUALITY, BAR_CHART, COG, PLAY, CLOSE] {
            for part in icon.parts {
                if let Part::Path(d) = part {
                    let subs = flatten(d);
                    assert!(!subs.is_empty(), "{d}");
                    assert!(subs.iter().flat_map(|s| &s.points).all(|p| p.x >= -0.5 && p.x <= icon.view + 0.5 && p.y >= -0.5 && p.y <= icon.view + 0.5), "{d}");
                }
            }
        }
    }
}
