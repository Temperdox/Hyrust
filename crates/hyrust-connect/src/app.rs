//! The window: a slim bar of the app's own along the top (which of the two
//! pages is shown, the saved connections, the way to the connections page)
//! and under it the page of the connection in use.
//!
//! Three webviews share the window. The bar is one, showing a page built
//! into the app; it grows to fill the window when the connections are being
//! looked at. The management app and the booru have one each, so going
//! from one to the other and back keeps each where it was. Only the bar can
//! talk to the app: the pages of a server cannot change the connections.

use std::cell::RefCell;
use std::num::NonZeroIsize;
use std::path::PathBuf;

use anyhow::{Context, Result, anyhow};
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::CreateSolidBrush;
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::HiDpi::{DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, GetDpiForWindow, SetProcessDpiAwarenessContext};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CW_USEDEFAULT, CreateIcon, CreateWindowExW, DefWindowProcW, DispatchMessageW, GetClientRect, GetMessageW, ICON_BIG, ICON_SMALL,
    MB_ICONERROR, MB_OK, MSG, MessageBoxW, PostMessageW, PostQuitMessage, RegisterClassExW, SW_SHOW, SW_SHOWNORMAL, SendMessageW, SetForegroundWindow,
    SetWindowTextW, ShowWindow, TranslateMessage, WM_APP, WM_DESTROY, WM_DPICHANGED, WM_SETFOCUS, WM_SETICON, WM_SIZE, WNDCLASSEXW, WS_OVERLAPPEDWINDOW,
};
use wry::dpi::{PhysicalPosition, PhysicalSize};
use wry::raw_window_handle::{HandleError, HasWindowHandle, RawWindowHandle, Win32WindowHandle, WindowHandle};
use wry::{NewWindowResponse, Rect, WebContext, WebView, WebViewBuilder};

use crate::config::Config;

const NAME: &str = "Hyrust Connect";
/// The dark canvas behind everything while it loads.
const CANVAS: (u8, u8, u8) = (11, 12, 20);
/// The bar's height at the usual display scale.
const BAR: i32 = 46;
/// The bar said something: its words wait in `SAID`.
const WM_SAID: u32 = WM_APP + 1;
/// The bar's page.
const SHELL: &str = include_str!("shell.html");

struct App {
    hwnd: HWND,
    shell: WebView,
    /// The management app, then the booru.
    views: [WebView; 2],
    /// Whether each view shows the connection in use yet.
    loaded: [bool; 2],
    config: Config,
    path: PathBuf,
    /// The connections page is open over the views.
    managing: bool,
    /// What went wrong with the last thing asked, for the bar to say.
    trouble: String,
}

thread_local! {
    static APP: RefCell<Option<App>> = const { RefCell::new(None) };
    static SAID: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

struct Handle(HWND);

impl HasWindowHandle for Handle {
    fn window_handle(&self) -> std::result::Result<WindowHandle<'_>, HandleError> {
        let raw = NonZeroIsize::new(self.0 as isize).ok_or(HandleError::Unavailable)?;
        // SAFETY: the window outlives its webviews, which are dropped when
        // it is destroyed (WM_DESTROY below).
        Ok(unsafe { WindowHandle::borrow_raw(RawWindowHandle::Win32(Win32WindowHandle::new(raw))) })
    }
}

fn rect(x: i32, y: i32, w: i32, h: i32) -> Rect {
    Rect { position: PhysicalPosition::new(x, y).into(), size: PhysicalSize::new(w.max(1) as u32, h.max(1) as u32).into() }
}

impl App {
    fn shown(&self) -> usize {
        usize::from(self.config.booru_shown())
    }

    fn address(&self, view: usize) -> Option<String> {
        let c = self.config.current()?;
        Some(if view == 1 { c.booru_address() } else { c.hyrust.clone() })
    }

    /// Whether the bar fills the window: the connections are being looked
    /// at, or there is none in use to show.
    fn bar_fills(&self) -> bool {
        self.managing || self.config.current().is_none()
    }

    fn layout(&self) {
        let mut r = RECT { left: 0, top: 0, right: 0, bottom: 0 };
        // SAFETY: a live window handle and a local RECT.
        let dpi = unsafe {
            GetClientRect(self.hwnd, &mut r);
            GetDpiForWindow(self.hwnd)
        };
        let (w, h) = (r.right - r.left, r.bottom - r.top);
        let bar = BAR * dpi.max(96) as i32 / 96;
        let fills = self.bar_fills();
        let _ = self.shell.set_bounds(rect(0, 0, w, if fills { h } else { bar }));
        for (i, v) in self.views.iter().enumerate() {
            let on = !fills && i == self.shown();
            if on {
                let _ = v.set_bounds(rect(0, bar, w, h - bar));
            }
            let _ = v.set_visible(on);
        }
    }

    fn focus(&self) {
        let _ = if self.bar_fills() { self.shell.focus() } else { self.views[self.shown()].focus() };
    }

    /// Tell the bar what there is to show.
    fn tell(&self) {
        let state = serde_json::json!({
            "connections": self.config.connections,
            "active": self.config.active,
            "view": if self.config.booru_shown() { "booru" } else { "hyrust" },
            "managing": self.bar_fills(),
            "trouble": self.trouble,
        });
        let _ = self.shell.evaluate_script(&format!("setState({state})"));
        let title = match self.config.current() {
            Some(c) => format!("{NAME} · {}", c.name),
            None => NAME.to_string(),
        };
        // SAFETY: a live window and a NUL-terminated title.
        unsafe { SetWindowTextW(self.hwnd, wide(&title).as_ptr()) };
    }

    /// Bring the window in line with the settings: the view wanted, loaded
    /// if it has not been for this connection, in its place.
    fn show(&mut self) {
        let i = self.shown();
        if !self.loaded[i]
            && let Some(url) = self.address(i)
        {
            let _ = self.views[i].load_url(&url);
            self.loaded[i] = true;
        }
        self.layout();
        self.tell();
        self.focus();
    }

    fn save(&mut self) {
        if let Err(e) = self.config.save(&self.path) {
            self.trouble = format!("{e:#}");
        }
    }

    /// Use the connection at `at`: both views are its from now on.
    fn connect(&mut self, at: usize) {
        if at >= self.config.connections.len() {
            return;
        }
        self.config.active = Some(at);
        self.managing = false;
        self.forget_views();
        self.save();
        self.show();
    }

    /// Neither view shows the connection in use any more. The one out of
    /// sight is blanked, so that the last server's page is not what flashes
    /// up when it is next looked at.
    fn forget_views(&mut self) {
        self.loaded = [false, false];
        for v in &self.views {
            let _ = v.load_url("about:blank");
        }
    }

    /// Something the bar said, as JSON: `{"t": what, ...}`.
    fn hear(&mut self, said: &str) {
        let Ok(m) = serde_json::from_str::<serde_json::Value>(said) else {
            return;
        };
        let at = m.get("i").and_then(serde_json::Value::as_u64).map(|i| i as usize);
        let text = |k: &str| m.get(k).and_then(serde_json::Value::as_str).unwrap_or_default().to_string();
        self.trouble.clear();
        match text("t").as_str() {
            "ready" => self.tell(),
            "view" => {
                self.config.view = if text("v") == "booru" { "booru".into() } else { "hyrust".into() };
                self.managing = false;
                self.save();
                self.show();
            }
            "use" => {
                if let Some(i) = at {
                    if self.config.active == Some(i) {
                        // already the one in use: only leave the connections page
                        self.managing = false;
                        self.show();
                    } else {
                        self.connect(i);
                    }
                }
            }
            "manage" => {
                self.managing = m.get("on").and_then(serde_json::Value::as_bool).unwrap_or(true);
                self.show();
            }
            "save" => match self.config.put(at, &text("name"), &text("hyrust"), &text("booru")) {
                Ok(i) => {
                    self.save();
                    if self.config.active.is_none() {
                        // the first one saved is the one to use
                        self.connect(i);
                    } else if self.config.active == Some(i) {
                        // the one in use changed: show where it is now
                        self.forget_views();
                        self.tell();
                    } else {
                        self.tell();
                    }
                }
                Err(e) => {
                    self.trouble = e;
                    self.tell();
                }
            },
            "remove" => {
                if let Some(i) = at {
                    let was = self.config.active;
                    self.config.remove(i);
                    if was == Some(i) {
                        self.forget_views();
                    }
                    self.save();
                    self.show();
                }
            }
            "reload" => {
                let _ = self.views[self.shown()].reload();
            }
            _ => {}
        }
    }
}

fn with_app(f: impl FnOnce(&mut App)) {
    // try_borrow: making a webview sends the window messages while the app
    // is being put together
    APP.with(|a| {
        if let Ok(mut a) = a.try_borrow_mut()
            && let Some(app) = a.as_mut()
        {
            f(app);
        }
    });
}

unsafe extern "system" fn proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_SIZE | WM_DPICHANGED => {
            with_app(|a| a.layout());
            0
        }
        WM_SETFOCUS => {
            with_app(|a| a.focus());
            0
        }
        WM_SAID => {
            let said = SAID.with(|s| std::mem::take(&mut *s.borrow_mut()));
            for words in said {
                with_app(|a| a.hear(&words));
            }
            0
        }
        WM_DESTROY => {
            // the webviews go with their window
            let gone = APP.with(|a| a.try_borrow_mut().ok().and_then(|mut a| a.take()));
            drop(gone);
            // SAFETY: ends this thread's message loop.
            unsafe { PostQuitMessage(0) };
            0
        }
        // SAFETY: the default handling of a message for this window.
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

/// The app's mark: a white H on a rounded square (RGBA, `n` by `n`).
fn icon_rgba() -> (Vec<u8>, u32) {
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

fn data_dir() -> PathBuf {
    std::env::var_os("APPDATA").map(PathBuf::from).unwrap_or_else(|| PathBuf::from(".")).join(NAME)
}

fn open_in_browser(url: &str) {
    let (verb, target) = (wide("open"), wide(url));
    // SAFETY: both strings are NUL-terminated UTF-16 that outlive the call.
    unsafe {
        windows_sys::Win32::UI::Shell::ShellExecuteW(std::ptr::null_mut(), verb.as_ptr(), target.as_ptr(), std::ptr::null(), std::ptr::null(), SW_SHOWNORMAL);
    }
}

/// Say what stopped the app, in a box: it has no console.
pub fn fail(what: &str) {
    // SAFETY: NUL-terminated strings that outlive the call.
    unsafe { MessageBoxW(std::ptr::null_mut(), wide(what).as_ptr(), wide(NAME).as_ptr(), MB_OK | MB_ICONERROR) };
}

fn make_window() -> Result<HWND> {
    let class = wide("HyrustConnect");
    // SAFETY: plain Win32 window creation on this thread; every pointer is
    // to a NUL-terminated buffer or struct that outlives the call.
    unsafe {
        SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let instance = GetModuleHandleW(std::ptr::null());
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            style: 0,
            lpfnWndProc: Some(proc),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: instance,
            hIcon: std::ptr::null_mut(),
            hCursor: std::ptr::null_mut(),
            hbrBackground: CreateSolidBrush(u32::from(CANVAS.0) | (u32::from(CANVAS.1) << 8) | (u32::from(CANVAS.2) << 16)),
            lpszMenuName: std::ptr::null(),
            lpszClassName: class.as_ptr(),
            hIconSm: std::ptr::null_mut(),
        };
        if RegisterClassExW(&wc) == 0 {
            return Err(anyhow!("could not register the window class"));
        }
        let hwnd = CreateWindowExW(
            0,
            class.as_ptr(),
            wide(NAME).as_ptr(),
            WS_OVERLAPPEDWINDOW,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            1500,
            950,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            instance,
            std::ptr::null(),
        );
        if hwnd.is_null() {
            return Err(anyhow!("could not make the window"));
        }
        // a dark title bar, as the pages are dark (ignored where Windows has none)
        let dark: i32 = 1;
        windows_sys::Win32::Graphics::Dwm::DwmSetWindowAttribute(hwnd, 20, (&raw const dark).cast(), 4);
        let (rgba, n) = icon_rgba();
        let bgra: Vec<u8> = rgba.as_chunks::<4>().0.iter().flat_map(|p| [p[2], p[1], p[0], p[3]]).collect();
        let mask = vec![0u8; (n * n / 8) as usize];
        let icon = CreateIcon(instance, n as i32, n as i32, 1, 32, mask.as_ptr(), bgra.as_ptr());
        if !icon.is_null() {
            SendMessageW(hwnd, WM_SETICON, ICON_BIG as usize, icon as isize);
            SendMessageW(hwnd, WM_SETICON, ICON_SMALL as usize, icon as isize);
        }
        Ok(hwnd)
    }
}

pub fn run() -> Result<()> {
    let data = data_dir();
    let path = data.join("connections.toml");
    let config = Config::load(&path);
    let hwnd = make_window()?;
    let window = Handle(hwnd);
    // What the pages remember (each server's sign-in) lives in the data folder.
    let mut context = WebContext::new(Some(data.join("webview")));
    let canvas = (CANVAS.0, CANVAS.1, CANVAS.2, 255);
    let page = |context: &mut WebContext| {
        WebViewBuilder::new_with_web_context(context)
            .with_url("about:blank")
            .with_bounds(rect(0, 0, 1, 1))
            .with_visible(false)
            .with_background_color(canvas)
            .with_new_window_req_handler(|url, _| {
                // a link out (a post's source): the system browser has it
                if url.starts_with("http://") || url.starts_with("https://") {
                    open_in_browser(&url);
                }
                NewWindowResponse::Deny
            })
            .build_as_child(&window)
    };
    let missing = "the system webview (WebView2) could not start; it comes with Windows 11 and with Microsoft Edge";
    let views = [page(&mut context).context(missing)?, page(&mut context).context(missing)?];
    let said_to = hwnd as isize;
    let shell = WebViewBuilder::new_with_web_context(&mut context)
        .with_html(SHELL)
        .with_bounds(rect(0, 0, 1, 1))
        .with_background_color(canvas)
        .with_ipc_handler(move |said| {
            // heard in the middle of the webview's own work: set aside, and
            // dealt with from the window's message queue
            SAID.with(|s| s.borrow_mut().push(said.into_body()));
            // SAFETY: the window this handler belongs to.
            unsafe { PostMessageW(said_to as HWND, WM_SAID, 0, 0) };
        })
        .build_as_child(&window)
        .context(missing)?;
    let managing = config.current().is_none();
    APP.with(|a| {
        *a.borrow_mut() =
            Some(App { hwnd, shell, views, loaded: [false, false], config, path, managing, trouble: String::new() });
    });
    // SAFETY: the window made above.
    unsafe {
        ShowWindow(hwnd, SW_SHOW);
        SetForegroundWindow(hwnd);
    }
    with_app(|a| a.show());
    // SAFETY: plain Win32 message pumping on this thread with a local MSG.
    unsafe {
        let mut msg: MSG = std::mem::zeroed();
        while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
    Ok(())
}
