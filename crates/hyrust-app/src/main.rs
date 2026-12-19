//! Hyrust in one native window (experimental, egui).
//!
//! One app with two views, the management one and the booru, each behind
//! its own connection page; a server can be hosted from here too
//! (`shell`). `--view hyrust|booru` picks the view to open with,
//! `--data-dir <folder>` where the settings are kept (tests never use the
//! real one).
//! `--screenshot-after <seconds>` waits before the picture is taken.
//!
//! `--gallery` shows the styling kit instead (`kit`: the pieces that copy
//! the web app's look, which the pages are built from): `--focus` starts
//! with the keyboard in the first field, `--dialog` with the example
//! dialog open, `--booru <theme>` shows the booru's pieces.
//!
//! The app is dark unless `--light` is given; `--accent <name>` picks the
//! accent pair.
//! Everything follows the window's size. `--screenshot <file.png>`
//! draws a few frames at one pixel per point, saves the window's picture
//! and exits; it is how the kit is compared with the web app.

#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::mpsc;

use eframe::egui;

mod accounts;
mod audit;
mod backdrop;
mod booru_item;
mod bench;
mod builder;
mod choose;
mod clip;
mod config;
mod control;
mod daemon;
mod dialogs;
mod diff;
mod downloader;
mod duplicates;
mod downloads;
mod pulse;
mod quality;
mod nexus_local;
mod nexus_cheats;
mod nexus_saves;
mod nexus_update;
mod reach;
mod recon;
mod review;
mod share;
mod stats;
mod live;
mod notices;
mod experiments;
mod files_settings;
mod filedrag;
mod find;
mod gallery;
mod keys;
// the kit holds pieces no page uses yet
#[allow(dead_code)]
mod kit;
mod library;
mod nexus;
mod screen;
mod search;
mod settings;
mod shell;
mod shared_games;
mod site;
mod slideshow;
mod stream;
mod subs;
mod suggest;
mod server;
mod startup;
mod tray;
mod ambient;
mod vault;
mod translate;
mod vellum;
#[cfg(feature = "video")]
mod video;
mod viewer;

struct Args {
    light: bool,
    accent: kit::Accent,
    screenshot: Option<PathBuf>,
    /// Seconds to wait before the picture is taken (for a page that
    /// first has to connect).
    wait: f32,
    /// For tuning: the exponent of glyph coverage (see `Tokens::apply`).
    gamma: Option<f32>,
    /// `--scale`: pixels a point in a picture run, to see what a scaled display shows.
    scale: Option<f32>,
    focus: bool,
    dialog: bool,
    /// Show the kit's gallery in place of the app.
    gallery: bool,
    /// In the gallery: show the booru's pieces, in this theme.
    booru: Option<kit::booru::Theme>,
    /// The view to open with, in place of the one saved.
    view: Option<config::View>,
    /// For pictures: where to hold the pointer, in points.
    pointer: Option<egui::Pos2>,
    /// For pictures: presses and typing to play before the picture.
    steps: VecDeque<Step>,
    /// Where the settings are kept, in place of the usual folder.
    data: Option<PathBuf>,
    /// The window's size in points, `WIDTHxHEIGHT`.
    size: [f32; 2],
    /// `--size` was given: the size kept from last time is not used.
    sized: bool,
    /// `--bench FILE`: timings written there (see `bench`).
    bench: Option<PathBuf>,
    /// `--tray` (the sign-in start): with the server set to start with the
    /// app, start in the tray with the window hidden, as hyrust-desktop
    /// did; otherwise open as usual.
    tray: bool,
}

fn args() -> anyhow::Result<Args> {
    let mut out = Args { light: false, accent: kit::Accent::Rose, screenshot: None, wait: 0.0, gamma: None, scale: None, focus: false, dialog: false, gallery: false, booru: None, view: None, pointer: None, steps: VecDeque::new(), data: None, size: [1600.0, 760.0], sized: false, bench: None, tray: false };
    let mut it = std::env::args().skip(1);
    while let Some(a) = it.next() {
        match a.as_str() {
            "--light" => out.light = true,
            "--tray" => out.tray = true,
            "--focus" => out.focus = true,
            "--dialog" => out.dialog = true,
            "--gallery" => out.gallery = true,
            "--view" => {
                out.view = Some(match it.next().as_deref() {
                    Some("hyrust") => config::View::Hyrust,
                    Some("booru") => config::View::Booru,
                    _ => anyhow::bail!("--view takes hyrust or booru"),
                })
            }
            "--pointer" => {
                let v = it.next().ok_or_else(|| anyhow::anyhow!("--pointer needs X,Y"))?;
                let (x, y) = v.split_once(',').ok_or_else(|| anyhow::anyhow!("--pointer takes X,Y"))?;
                out.pointer = Some(egui::pos2(x.parse()?, y.parse()?));
            }
            "--do" => out.steps = steps(&it.next().ok_or_else(|| anyhow::anyhow!("--do needs steps"))?)?,
            "--bench" => out.bench = Some(PathBuf::from(it.next().ok_or_else(|| anyhow::anyhow!("--bench needs a file"))?)),
            "--data-dir" => out.data = Some(PathBuf::from(it.next().ok_or_else(|| anyhow::anyhow!("--data-dir needs a folder"))?)),
            "--booru" => out.booru = Some(it.next().and_then(|n| kit::booru::Theme::parse(&n)).ok_or_else(|| anyhow::anyhow!("--booru needs a theme: terminal, neon, mocha, gruvbox, tokyo, dracula, nord, amber or matrix"))?),
            "--size" => {
                let v = it.next().unwrap_or_default();
                let (w, h) = v.split_once('x').ok_or_else(|| anyhow::anyhow!("--size takes WIDTHxHEIGHT"))?;
                out.size = [w.parse()?, h.parse()?];
                out.sized = true;
            }
            "--accent" => {
                let name = it.next().unwrap_or_default();
                out.accent = kit::Accent::parse(&name).ok_or_else(|| anyhow::anyhow!("no accent named {name:?}"))?;
            }
            "--screenshot" => out.screenshot = Some(PathBuf::from(it.next().ok_or_else(|| anyhow::anyhow!("--screenshot needs a file"))?)),
            "--screenshot-after" => out.wait = it.next().and_then(|s| s.parse().ok()).ok_or_else(|| anyhow::anyhow!("--screenshot-after takes seconds"))?,
            "--text-gamma" => out.gamma = it.next().and_then(|g| g.parse().ok()),
            "--scale" => out.scale = it.next().and_then(|g| g.parse().ok()),
            other => anyhow::bail!("unknown argument {other:?}"),
        }
    }
    out.gallery |= out.booru.is_some();
    Ok(out)
}

enum Showing {
    Gallery(Box<gallery::Gallery>),
    Shell(Box<shell::Shell>),
}

struct App {
    showing: Showing,
    screenshot: Option<PathBuf>,
    wait: f32,
    started: std::time::Instant,
    frames: u32,
    saved: Option<mpsc::Receiver<()>>,
    pointer: Option<egui::Pos2>,
    steps: VecDeque<Step>,
    /// A button pressed last frame, to let go of.
    held: Option<(egui::Pos2, egui::PointerButton)>,
    /// Frames since the last step, and a `wait` step's end.
    gap: u32,
    until: Option<std::time::Instant>,
    /// A `shot` step's file, taken at the end of this frame.
    shot: Option<std::path::PathBuf>,
    /// `--do` was given.
    scripted: bool,
    /// Every frame drawn, for the rate printed with a picture.
    drawn: u32,
    /// The wheel's glide (see `kit::wheel`).
    glide: kit::wheel::Glide,
    /// Where files dragged over the window are.
    drag: filedrag::FileDrag,
}

/// One thing `--do` plays, for a picture of the app in use:
/// `click:X,Y`, `rclick:X,Y`, `type:TEXT`, `key:NAME` (egui's key names,
/// `Ctrl+C` or `Ctrl+Shift+C`) and `wait:SECONDS`, with `;` between them; a drag is `press:X,Y`, any
/// number of `move:X,Y`, then `release:X,Y`. `scroll:NOTCHES` turns the
/// wheel, `drop:FILE` drops a file, `shot:FILE` saves a picture of the
/// window there and goes on.
enum Step {
    Click(egui::Pos2, egui::PointerButton),
    Press(egui::Pos2),
    Move(egui::Pos2),
    Release(egui::Pos2),
    Type(String),
    Key(egui::Key),
    /// Ctrl+C, as the system hands it over.
    Copy,
    /// Ctrl+Shift+C.
    CopyWhole,
    Wait(f32),
    /// A file dropped on the window, as the system would hand it over.
    Drop(std::path::PathBuf),
    /// The wheel turned this many notches (negative: towards the end).
    Scroll(f32),
    /// A picture of the window saved here, the script going on.
    Shot(std::path::PathBuf),
    /// `mark:NAME`: a named moment for `--bench`.
    Mark(String),
}

/// A file a script drops on the window.
#[derive(Debug)]
struct Dropped(std::path::PathBuf);

impl egui::DroppedFile for Dropped {
    fn path(&self) -> &std::path::Path {
        &self.0
    }

    fn bytes(&self) -> Result<Vec<u8>, String> {
        std::fs::read(&self.0).map_err(|e| e.to_string())
    }
}

fn steps(spec: &str) -> anyhow::Result<VecDeque<Step>> {
    let at = |v: &str| -> anyhow::Result<egui::Pos2> {
        let (x, y) = v.split_once(',').ok_or_else(|| anyhow::anyhow!("a place is X,Y"))?;
        Ok(egui::pos2(x.parse()?, y.parse()?))
    };
    spec.split(';')
        .filter(|s| !s.is_empty())
        .map(|step| {
            let (what, v) = step.split_once(':').ok_or_else(|| anyhow::anyhow!("a step is WHAT:VALUE"))?;
            Ok(match what {
                "click" => Step::Click(at(v)?, egui::PointerButton::Primary),
                "rclick" => Step::Click(at(v)?, egui::PointerButton::Secondary),
                "press" => Step::Press(at(v)?),
                "move" => Step::Move(at(v)?),
                "release" => Step::Release(at(v)?),
                "type" => Step::Type(v.to_string()),
                "key" if v == "Ctrl+C" => Step::Copy,
                "key" if v == "Ctrl+Shift+C" => Step::CopyWhole,
                "key" => Step::Key(egui::Key::from_name(v).ok_or_else(|| anyhow::anyhow!("no key is called {v}"))?),
                "wait" => Step::Wait(v.parse()?),
                "drop" => Step::Drop(v.into()),
                "scroll" => Step::Scroll(v.parse()?),
                "shot" => Step::Shot(v.into()),
                "mark" => Step::Mark(v.into()),
                _ => anyhow::bail!("--do knows click, rclick, press, move, release, type, key, wait, scroll, drop and shot"),
            })
        })
        .collect()
}

impl App {
    /// `--do`: one step every few frames, once the wait is over.
    fn script_step(&mut self, raw: &mut egui::RawInput) {
        if self.started.elapsed().as_secs_f32() < self.wait {
            return;
        }
        if let Some((pos, button)) = self.held.take() {
            raw.events.push(egui::Event::PointerButton { pos, button, pressed: false, modifiers: egui::Modifiers::NONE });
            return;
        }
        if self.until.is_some_and(|t| std::time::Instant::now() < t) {
            return;
        }
        self.until = None;
        self.gap += 1;
        if self.gap < 4 {
            return;
        }
        self.gap = 0;
        match self.steps.pop_front() {
            Some(Step::Click(pos, button)) => {
                bench::click();
                self.pointer = Some(pos);
                raw.events.push(egui::Event::PointerMoved(pos));
                raw.events.push(egui::Event::PointerButton { pos, button, pressed: true, modifiers: egui::Modifiers::NONE });
                self.held = Some((pos, button));
            }
            Some(step @ (Step::Press(_) | Step::Move(_) | Step::Release(_))) => {
                let (pos, pressed) = match step {
                    Step::Press(pos) => (pos, Some(true)),
                    Step::Release(pos) => (pos, Some(false)),
                    Step::Move(pos) => (pos, None),
                    _ => unreachable!("only the three pointer steps come here"),
                };
                self.pointer = Some(pos);
                raw.events.push(egui::Event::PointerMoved(pos));
                if let Some(pressed) = pressed {
                    raw.events.push(egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE });
                }
            }
            Some(Step::Type(text)) => raw.events.push(egui::Event::Text(text)),
            Some(Step::Key(key)) => {
                for pressed in [true, false] {
                    raw.events.push(egui::Event::Key { key, physical_key: None, pressed, repeat: false, modifiers: egui::Modifiers::NONE });
                }
            }
            Some(Step::Copy) => raw.events.push(egui::Event::Copy),
            Some(Step::CopyWhole) => {
                let modifiers = egui::Modifiers { ctrl: true, command: true, shift: true, ..Default::default() };
                for pressed in [true, false] {
                    raw.events.push(egui::Event::Key { key: egui::Key::C, physical_key: None, pressed, repeat: false, modifiers });
                }
            }
            Some(Step::Wait(seconds)) => self.until = Some(std::time::Instant::now() + std::time::Duration::from_secs_f32(seconds)),
            Some(Step::Scroll(notches)) => raw.events.push(egui::Event::MouseWheel {
                unit: egui::MouseWheelUnit::Line,
                delta: egui::vec2(0.0, notches),
                phase: egui::TouchPhase::Move,
                source: egui::MouseWheelSource::Wheel,
                modifiers: egui::Modifiers::NONE,
            }),
            Some(Step::Drop(path)) => raw.dropped_files.push(std::sync::Arc::new(Dropped(path))),
            Some(Step::Shot(path)) => self.shot = Some(path),
            Some(Step::Mark(name)) => bench::mark(&name),
            None => {}
        }
    }
}

impl eframe::App for App {
    fn raw_input_hook(&mut self, ctx: &egui::Context, raw: &mut egui::RawInput) {
        if !self.scripted {
            self.drag.take(ctx, raw);
        }
        // `--pointer`: hold the pointer still where the picture wants it
        if let Some(at) = self.pointer {
            raw.events.push(egui::Event::PointerMoved(at));
        }
        if self.scripted {
            // the window need not be the one in front for the script to type
            // into it (egui drops the focus of a window that is not)
            raw.focused = true;
        }
        self.script_step(raw);
        // last, so a script's turns glide as a wheel's do
        let line = ctx.options(|o| o.input_options.line_scroll_speed);
        self.glide.take(raw, line);
    }

    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        let began = std::time::Instant::now();
        // the last frame's whole time in eframe (layout, tessellation, painting)
        if bench::on() {
            bench::sample("cpu", &[frame.info().cpu_usage.unwrap_or(0.0) as f64 * 1000.0]);
        }
        self.glide.give(ui.ctx());
        match &mut self.showing {
            Showing::Gallery(g) => g.ui(ui),
            Showing::Shell(s) => s.ui(ui),
        }
        clip::toast(ui.ctx());
        if self.drawn == 0 {
            bench::mark("first-frame");
        }
        bench::frame(began, began.elapsed().as_secs_f64() * 1000.0);
        if self.until.is_some() {
            bench::causes(ui.ctx());
        }
        self.drawn += 1;
        if let Some(path) = self.shot.take() {
            ui.ctx().request_screenshot(move |image| {
                let [w, h] = image.resolution();
                let bytes: Vec<u8> = image.pixels().iter().flat_map(|p| p.to_array()).collect();
                if let Some(picture) = image::RgbaImage::from_raw(w as u32, h as u32, bytes)
                    && let Err(e) = picture.save(&path)
                {
                    eprintln!("could not save {}: {e}", path.display());
                }
            });
        }
        let Some(path) = &self.screenshot else { return };
        let ctx = ui.ctx().clone();
        match self.until {
            // a bench run draws only what the app asks for while it waits,
            // so a wait measures the app at rest
            Some(t) if bench::on() => ctx.request_repaint_after(t.saturating_duration_since(std::time::Instant::now())),
            _ => ctx.request_repaint(),
        }
        if self.started.elapsed().as_secs_f32() < self.wait || !self.steps.is_empty() || self.until.is_some() || self.held.is_some() {
            return;
        }
        self.frames += 1;
        if self.frames == 10 {
            let (tx, rx) = mpsc::channel();
            let (path, wake) = (path.clone(), ctx.clone());
            ctx.request_screenshot(move |image| {
                let [w, h] = image.resolution();
                let bytes: Vec<u8> = image.pixels().iter().flat_map(|p| p.to_array()).collect();
                if let Some(picture) = image::RgbaImage::from_raw(w as u32, h as u32, bytes)
                    && let Err(e) = picture.save(&path)
                {
                    eprintln!("could not save {}: {e}", path.display());
                }
                let _ = tx.send(());
                wake.request_repaint();
            });
            self.saved = Some(rx);
        }
        if self.saved.as_ref().is_some_and(|rx| rx.try_recv().is_ok()) {
            // where the connection card is, for laying the web page's over it
            if let Showing::Shell(s) = &self.showing
                && let Some(c) = s.card
            {
                println!("card {} {} {} {}", c.left(), c.top(), c.width(), c.height());
            }
            // how fast the interface was drawing, for telling a slow page
            let seconds = self.started.elapsed().as_secs_f32();
            println!("frames {} in {seconds:.1} s ({:.0} a second)", self.drawn, self.drawn as f32 / seconds.max(0.001));
            // a hosted server is stopped safely first: a script's run ends
            // the app, never hides it to the tray
            match &mut self.showing {
                Showing::Shell(s) => s.quit(&ctx),
                Showing::Gallery(_) => ctx.send_viewport_cmd(egui::ViewportCommand::Close),
            }
        }
    }
}

/// The graphics backends to start with: Vulkan alone when this computer
/// has a Vulkan adapter, which is what wgpu picks anyway; asking it to try
/// every backend (DX12 and OpenGL too) cost ~400 ms before the first frame
/// (measured 2026-12-09). Nothing else changes: the same shaders run.
/// `None` (wgpu's own choice) without Vulkan, or when `WGPU_BACKEND` says.
fn vulkan_only() -> Option<eframe::egui_wgpu::wgpu::Backends> {
    use eframe::egui_wgpu::wgpu;
    if std::env::var_os("WGPU_BACKEND").is_some() {
        return None;
    }
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor { backends: wgpu::Backends::VULKAN, ..wgpu::InstanceDescriptor::new_without_display_handle() });
    // listing native adapters does not wait on anything: one poll answers
    let mut listing = std::pin::pin!(instance.enumerate_adapters(wgpu::Backends::VULKAN));
    let mut cx = std::task::Context::from_waker(std::task::Waker::noop());
    match listing.as_mut().poll(&mut cx) {
        std::task::Poll::Ready(adapters) if !adapters.is_empty() => Some(wgpu::Backends::VULKAN),
        _ => None,
    }
}

fn main() -> anyhow::Result<()> {
    let start = std::time::Instant::now();
    let args = args()?;
    if let Some(dir) = &args.data {
        config::use_data_dir(dir.clone());
    }
    if let Some(file) = &args.bench {
        bench::begin(file.clone(), start);
    }
    let shot = args.screenshot.is_some();
    // nor does a script touch the clipboard of whoever is at the computer
    clip::SCRIPTED.store(shot || !args.steps.is_empty(), std::sync::atomic::Ordering::Relaxed);
    // a run that takes a picture is a test: it makes no sound
    #[cfg(feature = "video")]
    video::MUTED.store(shot, std::sync::atomic::Ordering::Relaxed);
    // the window comes back the size it was (and filling the screen if it did)
    let kept = (!args.gallery && !args.sized && !shot).then(|| config::Config::load(&args.data.clone().unwrap_or_else(config::data_dir)));
    let size = kept.as_ref().and_then(|c| c.window).unwrap_or(args.size);
    let maximized = kept.as_ref().is_some_and(|c| c.maximized);
    // started at sign-in with a server to run: in the tray, no window
    let in_tray = args.tray && !shot && kept.as_ref().is_some_and(|c| c.host.on_start);
    let mut options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default().with_title("Hyrust").with_inner_size(size).with_maximized(maximized).with_min_inner_size([360.0, 420.0]).with_visible(!in_tray).with_icon({
            let (rgba, n) = tray::icon_rgba();
            egui::IconData { rgba, width: n, height: n }
        }),
        ..Default::default()
    };
    bench::mark("config");
    let vulkan = vulkan_only();
    bench::mark("vulkan-check");
    if let Some(vulkan) = vulkan
        && let eframe::egui_wgpu::WgpuSetup::CreateNew(setup) = &mut options.wgpu_options.wgpu_setup
    {
        setup.instance_descriptor.backends = vulkan;
    }
    let run = eframe::run_native(
        "Hyrust",
        options,
        Box::new(move |cc| {
            bench::mark("window");
            kit::text::install(&cc.egui_ctx);
            bench::mark("fonts");
            kit::shader::install(cc);
            bench::mark("shaders");
            // a notch of the wheel moves 120 points, about what a browser
            // does (three lines); egui's 40 crawls past thumbnails
            cc.egui_ctx.options_mut(|o| o.input_options.line_scroll_speed = 120.0);
            // Windows draws grab, grabbing, move and all-scroll as the four-way
            // arrow; anywhere in the app something is dragged or panned shows
            // the pointing hand instead (the owner, 2026-12-09). Last thing in
            // each frame, after egui's own drag and drop has set its cursor.
            cc.egui_ctx.on_end_pass("no four-way cursor", std::sync::Arc::new(|ui: &mut egui::Ui| {
                ui.output_mut(|o| {
                    if matches!(o.cursor_icon, egui::CursorIcon::Grab | egui::CursorIcon::Grabbing | egui::CursorIcon::Move | egui::CursorIcon::AllScroll) {
                        o.cursor_icon = egui::CursorIcon::PointingHand;
                    }
                });
            }));
            gallery::theme(args.light, args.accent).apply(&cc.egui_ctx);
            if let Some(g) = args.gamma {
                cc.egui_ctx.global_style_mut(|s| s.visuals.text_options.color_transfer_function = egui::epaint::FontColorTransferFunction::Gamma(g));
            }
            if shot {
                // one pixel per point, so the picture lines up with a browser's at 100%
                cc.egui_ctx.set_pixels_per_point(args.scale.unwrap_or(1.0));
            }
            let showing = if args.gallery {
                let mut gallery = gallery::Gallery::default();
                gallery.focus = args.focus;
                gallery.confirm = args.dialog;
                if let Some(theme) = args.booru {
                    kit::booru::Look::new(theme).apply(&cc.egui_ctx);
                    gallery.booru = true;
                }
                // for the comparison picture: where the web page puts the form
                gallery.top_left = shot && args.size == [1600.0, 760.0];
                Showing::Gallery(Box::new(gallery))
            } else {
                let data = args.data.clone().unwrap_or_else(config::data_dir);
                // the shell sets the colours of whichever view is open
                let shell = shell::Shell::new(data, args.view, gallery::theme(args.light, args.accent), &cc.egui_ctx, in_tray);
                bench::mark("shell");
                Showing::Shell(Box::new(shell))
            };
            Ok(Box::new(App { showing, screenshot: args.screenshot, wait: args.wait, started: std::time::Instant::now(), frames: 0, saved: None, pointer: args.pointer, drawn: 0, scripted: !args.steps.is_empty(), steps: args.steps, held: None, gap: 0, until: None, shot: None, glide: Default::default(), drag: Default::default() }))
        }),
    );
    bench::finish();
    run.map_err(|e| anyhow::anyhow!("{e}"))
}
