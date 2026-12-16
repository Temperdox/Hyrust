//! The wheel's glide. A notch of a mouse wheel moves what is under the
//! pointer on a critically damped spring: it sets off gently, is quickest a
//! little after, and comes to rest without overshooting. A notch that comes
//! while the last is still moving adds to where it is going, and the speed
//! it has carries on, so a wheel turned steadily glides at a steady speed.
//!
//! egui's own smoothing moved a notch a third of the way on the first frame
//! and then a third of what was left each frame after: fast, then a crawl,
//! then fast again at the next notch. Measured 2026-12-15 on the grid, the
//! steps of one turn went 116, 79, 59, 32, 22, 16, 12, 7, 6, 3 points a
//! frame, and a steadily turned wheel lagged and jumped.
//!
//! Only plain wheel turns in lines or pages are taken (a touchpad's points
//! are already smooth, and Ctrl or Cmd with the wheel zooms, which stays
//! egui's). They are taken out of the input before egui reads it, so its
//! smoothing never sees them, and put back as events afterwards for what
//! counts notches (the viewer's and the booru post's steps).

use eframe::egui::{Context, Event, MouseWheelUnit, RawInput, TouchPhase, Vec2, vec2};

/// How stiff the spring is, in radians a second: a notch is nine tenths
/// of the way in 200 ms, about what a browser takes. Worked out 2026-12-15:
/// with a wheel turned ten notches a second the speed varies 1.45 times
/// from the slowest frame to the quickest (egui's 6.8), at under seven a
/// second 2.4 times (egui's 21); a stiffer 28 answered 50 ms sooner but
/// varied twice as much.
const SPRING: f32 = 20.0;

/// Closer than this, and slower than `REST_SPEED`, the glide is over and
/// the rest is moved at once.
const REST_LEFT: f32 = 0.5;
const REST_SPEED: f32 = 5.0;

#[derive(Default)]
pub struct Glide {
    /// How far is still to go, in points (egui's sign: positive moves the
    /// content down and right).
    left: Vec2,
    /// How fast it is moving, in points a second.
    speed: Vec2,
    /// The wheel events taken this frame, to put back.
    taken: Vec<Event>,
}

impl Glide {
    /// Before egui reads the input: take plain wheel turns out of `raw`.
    /// `line` is how many points a notch moves.
    pub fn take(&mut self, raw: &mut RawInput, line: f32) {
        let page = raw.screen_rect.map_or(600.0, |r| r.height());
        raw.events.retain(|e| match e {
            Event::MouseWheel { unit: unit @ (MouseWheelUnit::Line | MouseWheelUnit::Page), delta, phase: TouchPhase::Move, modifiers, .. } if !modifiers.ctrl && !modifiers.command => {
                let mut d = *delta * if *unit == MouseWheelUnit::Line { line } else { page };
                // Shift turns the wheel sideways, as egui does
                if modifiers.shift {
                    d = vec2(d.x + d.y, 0.0);
                }
                self.left += d;
                self.taken.push(e.clone());
                false
            }
            _ => true,
        });
    }

    /// At the start of the frame, before anything scrolls: put the taken
    /// events back and add this frame's step of the glide to the scroll.
    pub fn give(&mut self, ctx: &Context) {
        let dt = ctx.input(|i| i.stable_dt).clamp(0.001, 0.05);
        let step = self.advance(dt);
        let taken = std::mem::take(&mut self.taken);
        ctx.input_mut(|i| {
            i.events.extend(taken);
            i.smooth_scroll_delta += step;
        });
        if self.moving() {
            ctx.request_repaint();
        }
    }

    pub fn moving(&self) -> bool {
        self.left != Vec2::ZERO || self.speed != Vec2::ZERO
    }

    /// Move `dt` seconds on: the step taken. The spring is solved exactly,
    /// so a long frame neither overshoots nor loses any of the way.
    fn advance(&mut self, dt: f32) -> Vec2 {
        let mut step = Vec2::ZERO;
        for d in 0..2 {
            // `off`: where it is, less where it is going
            let (off, speed) = (-self.left[d], self.speed[d]);
            if off == 0.0 && speed == 0.0 {
                continue;
            }
            let decay = (-SPRING * dt).exp();
            let lean = speed + SPRING * off;
            let (off_after, speed_after) = ((off + lean * dt) * decay, (speed - SPRING * lean * dt) * decay);
            if off_after.abs() < REST_LEFT && speed_after.abs() < REST_SPEED {
                step[d] = self.left[d];
                self.left[d] = 0.0;
                self.speed[d] = 0.0;
            } else {
                step[d] = off_after - off;
                self.left[d] = -off_after;
                self.speed[d] = speed_after;
            }
        }
        step
    }
}

/// Glide steps, a frame at a time, for the tests.
#[cfg(test)]
fn steps(glide: &mut Glide, frames: usize) -> Vec<f32> {
    (0..frames).map(|_| glide.advance(1.0 / 60.0).y).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn turned(notches: f32) -> RawInput {
        RawInput {
            events: vec![Event::MouseWheel { unit: MouseWheelUnit::Line, delta: vec2(0.0, notches), phase: TouchPhase::Move, source: eframe::egui::MouseWheelSource::Wheel, modifiers: eframe::egui::Modifiers::NONE }],
            ..Default::default()
        }
    }

    #[test]
    fn a_notch_moves_all_the_way_and_stops() {
        let mut glide = Glide::default();
        glide.take(&mut turned(-1.0), 120.0);
        let steps = steps(&mut glide, 30);
        let moved: f32 = steps.iter().sum();
        assert!((moved + 120.0).abs() < 0.01, "moved {moved}");
        assert!(!glide.moving(), "still moving after half a second");
        // never back the other way
        assert!(steps.iter().all(|s| *s <= 0.0), "{steps:?}");
    }

    #[test]
    fn a_notch_sets_off_gently() {
        // egui's own first step was a third of the way: 40 points of 120
        let mut glide = Glide::default();
        glide.take(&mut turned(-1.0), 120.0);
        let steps = steps(&mut glide, 10);
        assert!(steps[0].abs() < 15.0, "{steps:?}");
        let quickest = steps.iter().map(|s| s.abs()).fold(0.0, f32::max);
        assert!(steps[0].abs() < quickest, "{steps:?}");
    }

    #[test]
    fn a_steady_wheel_glides_at_a_steady_speed() {
        // a notch every 6 frames (10 a second), as a wheel turned steadily
        let mut glide = Glide::default();
        let mut all = Vec::new();
        for _ in 0..20 {
            glide.take(&mut turned(-1.0), 120.0);
            all.extend(steps(&mut glide, 6));
        }
        // once it is under way, from the slowest frame to the quickest
        let late = &all[60..];
        let (slow, quick) = late.iter().map(|s| s.abs()).fold((f32::MAX, 0.0f32), |(a, b), s| (a.min(s), b.max(s)));
        assert!(quick / slow < 1.6, "slowest {slow}, quickest {quick}");
        // and gets there: twenty notches, all of them
        let moved: f32 = all.iter().sum::<f32>() + steps(&mut glide, 60).iter().sum::<f32>();
        assert!((moved + 2400.0).abs() < 0.01, "moved {moved}");
    }

    #[test]
    fn zoom_and_touchpads_are_left_to_egui() {
        let mut glide = Glide::default();
        let ctrl = eframe::egui::Modifiers { ctrl: true, ..Default::default() };
        let mut raw = RawInput {
            events: vec![
                Event::MouseWheel { unit: MouseWheelUnit::Line, delta: vec2(0.0, 1.0), phase: TouchPhase::Move, source: eframe::egui::MouseWheelSource::Wheel, modifiers: ctrl },
                Event::MouseWheel { unit: MouseWheelUnit::Point, delta: vec2(0.0, 3.0), phase: TouchPhase::Move, source: eframe::egui::MouseWheelSource::Trackpad, modifiers: eframe::egui::Modifiers::NONE },
            ],
            ..Default::default()
        };
        glide.take(&mut raw, 120.0);
        assert_eq!(raw.events.len(), 2);
        assert!(!glide.moving());
    }

    #[test]
    fn taken_turns_are_put_back_for_whatever_counts_notches() {
        let ctx = Context::default();
        let mut glide = Glide::default();
        let mut raw = turned(-1.0);
        glide.take(&mut raw, 120.0);
        assert!(raw.events.is_empty());
        let mut out = ctx.run_ui(raw, |ui| {
            glide.give(ui.ctx());
            let (wheels, scroll) = ui.input(|i| (i.events.iter().filter(|e| matches!(e, Event::MouseWheel { .. })).count(), i.smooth_scroll_delta.y));
            assert_eq!(wheels, 1);
            assert!(scroll < 0.0, "{scroll}");
        });
        out.textures_delta.clear();
    }
}
