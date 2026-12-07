//! The app's own windows (Windows): a plain Win32 window filled by the
//! system webview (WebView2, part of Windows 11) showing the management
//! app or the booru, in place of a browser tab. The page is the same web
//! app the daemon serves, so it looks and behaves exactly as in a browser;
//! what it remembers (the sign-in, the theme) is kept in `webview` in the
//! data folder.
//!
//! One window per page ("hyrust", "booru"): asking again brings the open
//! one to the front. Closing a window only closes it; the tray carries on.
//! A link that wants a new window (a post's source, say) goes to the
//! system browser. Everything runs on the main thread, on the message pump
//! the tray already has.

use std::cell::RefCell;
use std::collections::HashMap;
use std::num::NonZeroIsize;
use std::path::Path;

use anyhow::{Context, Result, anyhow};
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::CreateSolidBrush;
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CW_USEDEFAULT, CreateIcon, CreateWindowExW, DefWindowProcW, DestroyWindow, GetClientRect, ICON_BIG, ICON_SMALL, IsIconic, RegisterClassExW, SW_RESTORE,
    SW_SHOW, SendMessageW, SetForegroundWindow, ShowWindow, WM_DESTROY, WM_SETFOCUS, WM_SETICON, WM_SIZE, WNDCLASSEXW, WS_OVERLAPPEDWINDOW,
};
use wry::dpi::{PhysicalPosition, PhysicalSize};
use wry::raw_window_handle::{HandleError, HasWindowHandle, RawWindowHandle, Win32WindowHandle, WindowHandle};
use wry::{NewWindowResponse, Rect, WebContext, WebView, WebViewBuilder};

/// The page behind the windows while they load: the app's dark canvas.
const CANVAS: (u8, u8, u8) = (11, 12, 20);

struct Open {
    hwnd: HWND,
    webview: WebView,
}

thread_local! {
    /// The open windows, by what they show.
    static WINDOWS: RefCell<HashMap<String, Open>> = RefCell::new(HashMap::new());
    static CLASS: RefCell<bool> = const { RefCell::new(false) };
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

struct Handle(HWND);

impl HasWindowHandle for Handle {
    fn window_handle(&self) -> std::result::Result<WindowHandle<'_>, HandleError> {
        let raw = NonZeroIsize::new(self.0 as isize).ok_or(HandleError::Unavailable)?;
        // SAFETY: the window is alive for as long as its webview, which is
        // dropped when the window is destroyed (WM_DESTROY below).
        Ok(unsafe { WindowHandle::borrow_raw(RawWindowHandle::Win32(Win32WindowHandle::new(raw))) })
    }
}

fn client(hwnd: HWND) -> Rect {
    let mut r = RECT { left: 0, top: 0, right: 0, bottom: 0 };
    // SAFETY: a live window handle and a local RECT.
    unsafe { GetClientRect(hwnd, &mut r) };
    Rect { position: PhysicalPosition::new(0, 0).into(), size: PhysicalSize::new((r.right - r.left).max(1) as u32, (r.bottom - r.top).max(1) as u32).into() }
}

unsafe extern "system" fn proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_SIZE | WM_SETFOCUS => {
            // try_borrow: creating a webview sends these while the map is held
            WINDOWS.with(|w| {
                if let Ok(w) = w.try_borrow()
                    && let Some(o) = w.values().find(|o| o.hwnd == hwnd)
                {
                    let _ = if msg == WM_SIZE { o.webview.set_bounds(client(hwnd)) } else { o.webview.focus() };
                }
            });
            0
        }
        WM_DESTROY => {
            // the webview goes with its window
            let gone = WINDOWS.with(|w| {
                let mut w = w.try_borrow_mut().ok()?;
                let key = w.iter().find(|(_, o)| o.hwnd == hwnd).map(|(k, _)| k.clone())?;
                w.remove(&key)
            });
            drop(gone);
            0
        }
        // SAFETY: the default handling of a message for this window.
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

/// The window icon from the tray's picture (RGBA, `n` by `n`).
fn icon(rgba: &[u8], n: u32) -> *mut core::ffi::c_void {
    let bgra: Vec<u8> = rgba.chunks_exact(4).flat_map(|p| [p[2], p[1], p[0], p[3]]).collect();
    let mask = vec![0u8; (n * n / 8) as usize];
    // SAFETY: both buffers hold n*n pixels in the formats named (1 bit and 32 bit).
    unsafe { CreateIcon(GetModuleHandleW(std::ptr::null()), n as i32, n as i32, 1, 32, mask.as_ptr(), bgra.as_ptr()) }
}

/// Show `url` in the window named `key`, making it if it is not open.
pub fn open(key: &str, title: &str, url: &str, data: &Path, icon_rgba: &[u8], icon_side: u32) -> Result<()> {
    let existing = WINDOWS.with(|w| w.borrow().get(key).map(|o| o.hwnd));
    if let Some(hwnd) = existing {
        // SAFETY: a window this thread made and still holds.
        unsafe {
            if IsIconic(hwnd) != 0 {
                ShowWindow(hwnd, SW_RESTORE);
            }
            SetForegroundWindow(hwnd);
        }
        return Ok(());
    }
    let class = wide("HyrustWindow");
    // SAFETY: plain Win32 window creation on this thread; every pointer is
    // to a NUL-terminated buffer or struct that outlives the call.
    let hwnd = unsafe {
        let instance = GetModuleHandleW(std::ptr::null());
        if !CLASS.with(|c| c.replace(true)) {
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
        }
        let title = wide(title);
        let hwnd = CreateWindowExW(
            0,
            class.as_ptr(),
            title.as_ptr(),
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
        let h = icon(icon_rgba, icon_side);
        if !h.is_null() {
            SendMessageW(hwnd, WM_SETICON, ICON_BIG as usize, h as isize);
            SendMessageW(hwnd, WM_SETICON, ICON_SMALL as usize, h as isize);
        }
        hwnd
    };
    // What the pages remember lives in the data folder, not beside the exe.
    let mut context = WebContext::new(Some(data.join("webview")));
    let built = WebViewBuilder::new_with_web_context(&mut context)
        .with_url(url)
        .with_bounds(client(hwnd))
        .with_background_color((CANVAS.0, CANVAS.1, CANVAS.2, 255))
        .with_new_window_req_handler(|url, _| {
            // a link out (a post's source): the system browser has it
            if url.starts_with("http://") || url.starts_with("https://") {
                crate::open_url(&url);
            }
            NewWindowResponse::Deny
        })
        .build_as_child(&Handle(hwnd));
    let webview = match built {
        Ok(v) => v,
        Err(e) => {
            // SAFETY: the window made above, which nothing else holds yet.
            unsafe { DestroyWindow(hwnd) };
            return Err(e).context("the system webview (WebView2) could not start");
        }
    };
    WINDOWS.with(|w| w.borrow_mut().insert(key.to_string(), Open { hwnd, webview }));
    // SAFETY: the window made above.
    unsafe {
        ShowWindow(hwnd, SW_SHOW);
        SetForegroundWindow(hwnd);
    }
    WINDOWS.with(|w| {
        if let Some(o) = w.borrow().get(key) {
            let _ = o.webview.set_bounds(client(hwnd));
            let _ = o.webview.focus();
        }
    });
    Ok(())
}

/// Close every window (on quit).
pub fn close_all() {
    let all: Vec<HWND> = WINDOWS.with(|w| w.borrow().values().map(|o| o.hwnd).collect());
    for hwnd in all {
        // SAFETY: windows this thread made.
        unsafe { DestroyWindow(hwnd) };
    }
}

/// Sharp on any display scale.
pub fn dpi_aware() {
    use windows_sys::Win32::UI::HiDpi::{DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetProcessDpiAwarenessContext};
    // SAFETY: a process-wide setting made once, before any window exists.
    unsafe { SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
}
