//! Where the pointer is while files are dragged over the window.
//!
//! While another program drags files in, Windows sends the window no
//! pointer moves, and winit passes on the files alone. egui then holds the
//! pointer to be gone, so a place to drop files never learned that one was
//! over it. Here the system is asked each frame, and egui is told.

use eframe::egui::{self, Event, Pos2, Rect, pos2};

#[derive(Default)]
pub struct FileDrag {
    /// Files were over the window last frame.
    over: bool,
}

impl FileDrag {
    /// Call with each frame's input, before egui has it.
    pub fn take(&mut self, ctx: &egui::Context, raw: &mut egui::RawInput) {
        let dropped = !raw.dropped_files.is_empty();
        let over = !raw.hovered_files.is_empty();
        if over || dropped {
            if let Some(inner) = raw.viewport().inner_rect
                && let Some(cursor) = cursor()
            {
                raw.events.push(Event::PointerMoved(in_window(cursor, inner, ctx.pixels_per_point())));
            }
        } else if self.over {
            // dragged out again
            raw.events.push(Event::PointerGone);
        }
        if over {
            // nothing else wakes the app as the files move
            ctx.request_repaint_after(std::time::Duration::from_millis(30));
        }
        self.over = over;
    }
}

/// A place on the desktop (in pixels) as a place in the window whose
/// inside is `inner` (in points).
fn in_window(cursor: (i32, i32), inner: Rect, pixels_per_point: f32) -> Pos2 {
    pos2(cursor.0 as f32 / pixels_per_point - inner.left(), cursor.1 as f32 / pixels_per_point - inner.top())
}

#[cfg(windows)]
fn cursor() -> Option<(i32, i32)> {
    let mut p = windows_sys::Win32::Foundation::POINT { x: 0, y: 0 };
    // SAFETY: given a place for one point, which it fills in
    (unsafe { windows_sys::Win32::UI::WindowsAndMessaging::GetCursorPos(&mut p) } != 0).then_some((p.x, p.y))
}

#[cfg(not(windows))]
fn cursor() -> Option<(i32, i32)> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::vec2;

    #[test]
    fn a_place_on_the_desktop_is_found_in_the_window() {
        // a window whose inside starts 200, 100 pixels in, at 125%
        let inner = Rect::from_min_size(pos2(160.0, 80.0), vec2(800.0, 600.0));
        assert_eq!(in_window((200, 100), inner, 1.25), pos2(0.0, 0.0));
        assert_eq!(in_window((325, 225), inner, 1.25), pos2(100.0, 100.0));
        // a screen to the left of the first
        let inner = Rect::from_min_size(pos2(-1000.0, 0.0), vec2(800.0, 600.0));
        assert_eq!(in_window((-950, 20), inner, 1.0), pos2(50.0, 20.0));
    }
}
