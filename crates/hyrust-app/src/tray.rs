//! The tray icon, there while this app hosts a server: closing the window
//! then hides it and the server keeps running (unless the settings say to
//! stop it on close). The icon brings the window back, or stops the server
//! safely and quits. The same crate and drawn icon as hyrust-desktop.

use std::sync::Mutex;

use eframe::egui::Context;

/// What was picked in the tray, for the next frame to act on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pick {
    Open,
    Quit,
}

static PICKED: Mutex<Vec<Pick>> = Mutex::new(Vec::new());

/// What the tray asked for since the last frame.
pub fn take() -> Vec<Pick> {
    std::mem::take(&mut *PICKED.lock().unwrap_or_else(|e| e.into_inner()))
}

/// Whether this platform has the tray (where it has none, closing the
/// window stops the server, as it always did).
pub const HAS_TRAY: bool = cfg!(any(windows, target_os = "macos"));

#[cfg(any(windows, target_os = "macos"))]
pub struct Tray {
    _icon: tray_icon::TrayIcon,
}

#[cfg(not(any(windows, target_os = "macos")))]
pub struct Tray;

impl Tray {
    /// Put the icon in the tray. `ctx` is woken when something is picked,
    /// so a hidden window acts on it.
    #[cfg(any(windows, target_os = "macos"))]
    pub fn new(ctx: &Context, tooltip: &str) -> anyhow::Result<Self> {
        use tray_icon::menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem};
        use tray_icon::{Icon, MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};

        let open = MenuItem::new("Open Hyrust", true, None);
        let quit = MenuItem::new("Stop the server and quit", true, None);
        let menu = Menu::new();
        menu.append_items(&[&open, &PredefinedMenuItem::separator(), &quit])?;
        let (rgba, n) = icon_rgba();
        let icon = TrayIconBuilder::new()
            .with_menu(Box::new(menu))
            .with_menu_on_left_click(false)
            .with_tooltip(tooltip)
            .with_icon(Icon::from_rgba(rgba, n, n)?)
            .build()?;
        let push = |pick: Pick, ctx: &Context| {
            PICKED.lock().unwrap_or_else(|e| e.into_inner()).push(pick);
            ctx.request_repaint();
        };
        let (open_id, quit_id, c) = (open.id().clone(), quit.id().clone(), ctx.clone());
        MenuEvent::set_event_handler(Some(std::sync::Arc::new(move |e: MenuEvent| {
            if e.id == open_id {
                push(Pick::Open, &c);
            } else if e.id == quit_id {
                push(Pick::Quit, &c);
            }
        })));
        let c = ctx.clone();
        TrayIconEvent::set_event_handler(Some(move |e: TrayIconEvent| {
            if let TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. } = e {
                push(Pick::Open, &c);
            }
        }));
        Ok(Self { _icon: icon })
    }

    #[cfg(not(any(windows, target_os = "macos")))]
    pub fn new(_ctx: &Context, _tooltip: &str) -> anyhow::Result<Self> {
        anyhow::bail!("no tray on this platform yet")
    }
}

impl Drop for Tray {
    fn drop(&mut self) {
        #[cfg(any(windows, target_os = "macos"))]
        {
            tray_icon::menu::MenuEvent::set_event_handler(None);
            tray_icon::TrayIconEvent::set_event_handler(None::<fn(tray_icon::TrayIconEvent)>);
        }
    }
}

/// A rounded pink square with a white "H", 32 by 32 (hyrust-desktop's):
/// the tray's icon and the window's.
pub fn icon_rgba() -> (Vec<u8>, u32) {
    const N: u32 = 32;
    let mut rgba = Vec::with_capacity((N * N * 4) as usize);
    let r = 7.0f32;
    for y in 0..N {
        for x in 0..N {
            let (fx, fy) = (x as f32 + 0.5, y as f32 + 0.5);
            // distance outside the rounded square, for a soft edge
            let dx = (r - fx).max(fx - (N as f32 - r)).max(0.0);
            let dy = (r - fy).max(fy - (N as f32 - r)).max(0.0);
            let out = (dx * dx + dy * dy).sqrt() - r;
            let alpha = (0.5 - out).clamp(0.0, 1.0);
            let h = (8..=12).contains(&x) || (19..=23).contains(&x);
            let bar = (14..=17).contains(&y) && (8..=23).contains(&x);
            let stem = h && (7..=24).contains(&y);
            let (cr, cg, cb) = if stem || bar { (255, 255, 255) } else { (255, 79, 147) };
            rgba.extend_from_slice(&[cr, cg, cb, (alpha * 255.0) as u8]);
        }
    }
    (rgba, N)
}
