//! "copy image": a picture put on the computer's clipboard, and the toast
//! that says so once it is really there. Of a video or an animation, the
//! frame on show or the whole of it: that one goes on as a file, as a
//! clipboard has no other way to hold something that moves.
//!
//! A picture is fetched whole and put on the clipboard on a thread of its
//! own (a large one takes a while to fetch and to pack), so the window goes
//! on as it was. The toast says "copying" until it is done. When a second
//! picture is asked for before the first is ready, the second is the one
//! that ends up on the clipboard.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use eframe::egui::{self, Color32, ColorImage, Context, Id, LayerId, Order, Rect, Response, Stroke, StrokeKind, vec2};
use hyrust_api_types::FileSummary;
use hyrust_client::Client;
use hyrust_client::booru::{Booru, Post};
use image::RgbaImage;

use crate::kit::paint::{self, corner};
use crate::kit::text::{self, SEMIBOLD};
use crate::kit::tokens::{self, RADIUS_SM};
use crate::kit::{self, MenuItem, MenuSection};

/// A run played by a script: the owner's clipboard is left alone, and what
/// would have gone on it is printed.
pub static SCRIPTED: AtomicBool = AtomicBool::new(false);

/// Goes up with every picture asked for: only the newest is kept.
static ASKED: AtomicU64 = AtomicU64::new(0);

/// The clipboard, kept open: on Linux what was copied is gone when the one
/// who copied it lets go.
static BOARD: Mutex<Option<arboard::Clipboard>> = Mutex::new(None);

static SAID: Mutex<Option<Said>> = Mutex::new(None);

/// How long the toast stays, and how long it takes to go (the web's 2.6 s
/// and 0.3 s).
const STAYS: Duration = Duration::from_millis(2600);
const GOES: Duration = Duration::from_millis(300);

#[derive(Clone, Copy, PartialEq)]
enum Tone {
    /// Still at it: the toast stays until something follows.
    Busy,
    Done,
    Failed,
}

struct Said {
    words: String,
    tone: Tone,
    since: Instant,
}

/// A picture for the clipboard, and what to call it: "image", "frame",
/// "thumbnail" or "cover".
struct Copy {
    picture: RgbaImage,
    what: &'static str,
}

/// What goes on the clipboard.
enum Thing {
    Picture(RgbaImage),
    File(PathBuf),
}

fn say(ctx: &Context, words: impl Into<String>, tone: Tone) {
    *SAID.lock().expect("toast") = Some(Said { words: words.into(), tone, since: Instant::now() });
    ctx.request_repaint();
}

/// Copy words, and say so with the toast, as a copied picture does:
/// `said` is "name copied", "tag copied", ... Never from inside one of the
/// context's own closures (`ctx.input`, `ctx.data_mut`): it asks the context.
pub fn text(ctx: &Context, words: impl Into<String>, said: &str) {
    // a picture still being made ready is no longer what was asked for
    ASKED.fetch_add(1, Ordering::SeqCst);
    ctx.copy_text(words.into());
    say(ctx, said, Tone::Done);
}

/// Say with the toast that something asked for was done.
pub fn done(ctx: &Context, words: impl Into<String>) {
    say(ctx, words, Tone::Done);
}

/// Say why nothing was copied.
pub fn refuse(ctx: &Context, words: &str) {
    say(ctx, words, Tone::Failed);
}

/// What of a file is copied.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Take {
    /// A picture: the file's own, the frame on show, or its thumbnail.
    Still,
    /// A video or an animation as it is, put on the clipboard as a file: it
    /// is pasted into a chat or a folder.
    Whole,
}

/// The frame on show of something that moves.
pub enum Frame {
    /// As its player has it (a build that plays nothing has none).
    #[cfg_attr(not(feature = "video"), allow(dead_code))]
    Pixels(ColorImage),
    /// An animated picture's, by its number.
    Nth(usize),
}

/// Ctrl+C (a picture) or Ctrl+Shift+C (the whole of it) was pressed, and
/// not in a field being typed in.
pub fn asked(ctx: &Context) -> Option<Take> {
    if ctx.text_edit_focused() {
        return None;
    }
    ctx.input(|i| {
        i.events.iter().find_map(|e| match e {
            egui::Event::Copy => Some(Take::Still),
            egui::Event::Key { key: egui::Key::C, pressed: true, repeat: false, modifiers, .. } if modifiers.command && modifiers.shift && !modifiers.alt => Some(Take::Whole),
            _ => None,
        })
    })
}

/// A menu of `lines` where `response` was right-clicked; the one chosen.
pub fn menu(response: &Response, id: Id, lines: &[(Take, String)]) -> Option<Take> {
    if lines.is_empty() {
        return None;
    }
    kit::open_on(response, id);
    let items = lines.iter().map(|(_, label)| MenuItem::new(label)).collect();
    let (_, at) = kit::context_menu(&response.ctx, id, &[MenuSection { title: None, items }])?;
    lines.get(at).map(|l| l.0)
}

/// What a file that moves is called: a video, a GIF, or an animation (the
/// other animated pictures). None for a still.
fn moving(mime: &str, extension: &str, moves: bool) -> Option<&'static str> {
    if mime.starts_with("video") {
        Some("video")
    } else if !moves {
        None
    } else if extension.trim_start_matches('.').eq_ignore_ascii_case("gif") {
        Some("GIF")
    } else {
        Some("animation")
    }
}

fn file_moving(file: &FileSummary) -> Option<&'static str> {
    moving(&file.mime, &file.extension, file.num_frames.unwrap_or(0) > 1 || file.duration_ms.unwrap_or(0) > 0)
}

fn post_moving(post: &Post) -> Option<&'static str> {
    if post.item.is_some() {
        None
    } else if post.is_video() {
        Some("video")
    } else {
        moving(&post.mime, &post.extension, post.is_moving())
    }
}

fn lines(still: Option<&str>, whole: Option<&str>) -> Vec<(Take, String)> {
    still.map(|s| (Take::Still, s.to_string())).into_iter().chain(whole.map(|w| (Take::Whole, format!("copy the whole {w}")))).collect()
}

/// The ways a file is copied, as lines of a menu: a picture whole, of
/// anything that moves the frame on show (`plays`) or a small still, and
/// the whole of it. Empty when there is nothing to copy.
pub fn file_lines(file: &FileSummary, plays: bool) -> Vec<(Take, String)> {
    let moves = file_moving(file);
    let still = if plays {
        Some("copy this frame")
    } else if file.mime.starts_with("image/") {
        Some(if moves.is_some() { "copy the first frame" } else { "copy image" })
    } else {
        file.has_thumbnail.then_some("copy thumbnail")
    };
    lines(still, moves)
}

/// The same for a post of the booru.
pub fn post_lines(post: &Post, plays: bool) -> Vec<(Take, String)> {
    let moves = post_moving(post);
    let still = match &post.item {
        Some(item) => (!item.cover.is_empty()).then_some("copy cover"),
        None if plays => Some("copy this frame"),
        None if post.is_video() => Some("copy thumbnail"),
        None if moves.is_some() => Some("copy the first frame"),
        None => Some("copy image"),
    };
    lines(still, moves)
}

/// Copy a file of the library; `frame` is what a moving one shows now.
pub fn file(ctx: &Context, client: &Client, file: &FileSummary, take: Take, frame: Option<Frame>) {
    let (client, id, moves) = (client.clone(), file.id, file_moving(file));
    if let (Take::Whole, Some(what)) = (take, moves) {
        whole(ctx, what, &file.sha256, &file.extension, file.size, move |out| client.content(id, out).map(|_| ()).map_err(|e| e.to_string()));
        return;
    }
    let picture = file.mime.starts_with("image/");
    if frame.is_none() && file_lines(file, false).is_empty() {
        refuse(ctx, "this file has no image to copy");
        return;
    }
    put(ctx, move || {
        let nth = match frame {
            Some(Frame::Pixels(frame)) => return Ok(Copy { picture: rgba(&frame)?, what: "frame" }),
            Some(Frame::Nth(n)) => Some(n),
            None => None,
        };
        if picture {
            let mut bytes = Vec::new();
            client.content(id, &mut bytes).map_err(|e| e.to_string())?;
            if let Some(picture) = nth.and_then(|n| crate::viewer::animation(&bytes)?.nth(n)?.ok()) {
                return Ok(Copy { picture: picture.into_buffer(), what: "frame" });
            }
            if let Ok(picture) = decode(&bytes) {
                return Ok(Copy { picture, what: if moves.is_some() { "first frame" } else { "image" } });
            }
            // a kind of picture the app cannot read: the server's small one
        }
        let bytes = client.thumbnail(id).map_err(|e| e.to_string())?;
        Ok(Copy { picture: decode(&bytes)?, what: "thumbnail" })
    });
}

/// Copy a post of the booru; `frame` is what a playing one shows now.
pub fn post(ctx: &Context, booru: &Booru, post: &Post, take: Take, frame: Option<ColorImage>) {
    let (booru, sha, moves) = (booru.clone(), post.sha256.clone(), post_moving(post));
    if let (Take::Whole, Some(what)) = (take, moves) {
        whole(ctx, what, &post.sha256, &post.extension, post.size, move |out| {
            let mut from = booru.file_from(&sha, 0).map_err(|e| e.to_string())?;
            std::io::copy(&mut from, out).map(|_| ()).map_err(|e| e.to_string())
        });
        return;
    }
    if frame.is_none() && post_lines(post, false).is_empty() {
        refuse(ctx, "this post has no image to copy");
        return;
    }
    let (video, item) = (post.is_video(), post.item.is_some());
    put(ctx, move || {
        if let Some(frame) = frame {
            return Ok(Copy { picture: rgba(&frame)?, what: "frame" });
        }
        let bytes = if video { booru.thumbnail(&sha) } else { booru.file(&sha) }.map_err(|e| e.to_string())?;
        let what = if item {
            "cover"
        } else if video {
            "thumbnail"
        } else if moves.is_some() {
            "first frame"
        } else {
            "image"
        };
        Ok(Copy { picture: decode(&bytes)?, what })
    });
}

/// Where files copied whole are kept: the clipboard holds only where a file
/// is, so it has to stay after it was copied.
fn folder() -> PathBuf {
    std::env::temp_dir().join("hyrust-app-copied")
}

/// How long a file copied whole stays there.
const KEPT: Duration = Duration::from_secs(24 * 60 * 60);

/// Forget what was copied whole more than a day ago. One in use stays;
/// nothing else is touched.
fn clear_old(folder: &Path) {
    let Ok(entries) = std::fs::read_dir(folder) else { return };
    for entry in entries.flatten() {
        let old = entry.metadata().is_ok_and(|m| m.is_file() && m.modified().is_ok_and(|at| at.elapsed().is_ok_and(|age| age > KEPT)));
        if old {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

/// The name a copied file gets: letters and digits only, whatever the
/// server says.
fn name_of(sha256: &str, extension: &str) -> String {
    let plain = |s: &str| s.chars().filter(char::is_ascii_alphanumeric).take(64).collect::<String>();
    let (name, ending) = (plain(sha256), plain(extension).to_ascii_lowercase());
    if ending.is_empty() { name } else { format!("{name}.{ending}") }
}

/// The file being fetched: given up once something else is copied, and
/// saying how far a large one is.
struct Fetched {
    out: std::fs::File,
    ctx: Context,
    mine: u64,
    what: &'static str,
    size: u64,
    done: u64,
    said: u64,
}

/// From this size on, the toast counts.
const LARGE: u64 = 8 << 20;

impl Write for Fetched {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        if ASKED.load(Ordering::SeqCst) != self.mine {
            return Err(std::io::Error::other("something else was copied"));
        }
        let n = self.out.write(bytes)?;
        self.done += n as u64;
        let percent = (self.done * 100).checked_div(self.size).unwrap_or(0).min(100);
        if self.size >= LARGE && percent > self.said {
            self.said = percent;
            say(&self.ctx, format!("copying the {}\u{2026} {percent}%", self.what), Tone::Busy);
        }
        Ok(n)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.out.flush()
    }
}

/// Fetch a file whole into the folder, unless it is there already, and put
/// it on the clipboard as a file.
fn whole(ctx: &Context, what: &'static str, sha256: &str, extension: &str, size: u64, get: impl FnOnce(&mut Fetched) -> Result<(), String> + Send + 'static) {
    let name = name_of(sha256, extension);
    let work = ctx.clone();
    start(ctx, format!("copying the {what}\u{2026}"), move |mine| {
        let folder = folder();
        std::fs::create_dir_all(&folder).map_err(|e| e.to_string())?;
        clear_old(&folder);
        let path = folder.join(&name);
        if std::fs::metadata(&path).is_ok_and(|m| m.is_file() && size > 0 && m.len() == size) {
            // copied before: it stays a day from now
            if let Ok(file) = std::fs::File::options().write(true).open(&path) {
                let _ = file.set_modified(std::time::SystemTime::now());
            }
            return Ok((Thing::File(path), what));
        }
        // under another name until it is whole
        let part = folder.join(format!("{name}.{}-{mine}.part", std::process::id()));
        let out = std::fs::File::create(&part).map_err(|e| e.to_string())?;
        let mut to = Fetched { out, ctx: work, mine, what, size, done: 0, said: 0 };
        let got = get(&mut to).and_then(|()| if size == 0 || to.done == size { Ok(()) } else { Err(format!("only {} of {size} bytes came", to.done)) });
        drop(to);
        let moved = got.and_then(|()| std::fs::rename(&part, &path).map_err(|e| e.to_string()));
        if moved.is_err() {
            let _ = std::fs::remove_file(&part);
        }
        moved.map(|()| (Thing::File(path), what))
    });
}

/// Copy a picture of a game's or story's post, by its key
/// (`hyrust_client::booru::item_picture_key`).
pub fn item_picture(ctx: &Context, booru: &Booru, key: String) {
    let booru = booru.clone();
    put(ctx, move || Ok(Copy { picture: decode(&booru.file(&key).map_err(|e| e.to_string())?)?, what: "image" }));
}

/// A picture's bytes as pixels; of one that moves, its first frame.
fn decode(bytes: &[u8]) -> Result<RgbaImage, String> {
    image::load_from_memory(bytes).map(|i| i.to_rgba8()).map_err(|e| e.to_string())
}

fn rgba(frame: &ColorImage) -> Result<RgbaImage, String> {
    let [w, h] = frame.resolution();
    let bytes = frame.pixels().iter().flat_map(|p| p.to_srgba_unmultiplied()).collect();
    RgbaImage::from_raw(w as u32, h as u32, bytes).ok_or_else(|| "the frame could not be read".to_string())
}

fn put(ctx: &Context, get: impl FnOnce() -> Result<Copy, String> + Send + 'static) {
    start(ctx, "copying\u{2026}".to_string(), move |_| get().map(|copy| (Thing::Picture(copy.picture), copy.what)));
}

/// Make something ready on a thread of its own (`get` is told its number,
/// to see whether it is still the newest) and put it on the clipboard.
fn start(ctx: &Context, words: String, get: impl FnOnce(u64) -> Result<(Thing, &'static str), String> + Send + 'static) {
    let mine = ASKED.fetch_add(1, Ordering::SeqCst) + 1;
    say(ctx, words, Tone::Busy);
    let ctx = ctx.clone();
    std::thread::spawn(move || {
        let got = get(mine);
        let mut board = BOARD.lock().expect("clipboard");
        if ASKED.load(Ordering::SeqCst) != mine {
            // another was asked for since
            return;
        }
        match got.and_then(|(thing, what)| set(&mut board, thing).map(|()| what)) {
            Ok(what) => say(&ctx, format!("{what} copied"), Tone::Done),
            Err(e) => say(&ctx, format!("could not copy: {e}"), Tone::Failed),
        }
    });
}

fn set(board: &mut Option<arboard::Clipboard>, thing: Thing) -> Result<(), String> {
    if SCRIPTED.load(Ordering::Relaxed) {
        match &thing {
            Thing::Picture(p) => println!("clipboard {}x{}", p.width(), p.height()),
            Thing::File(path) => println!("clipboard file {} of {} bytes", path.display(), std::fs::metadata(path).map_or(0, |m| m.len())),
        }
        return Ok(());
    }
    if board.is_none() {
        *board = Some(arboard::Clipboard::new().map_err(|e| e.to_string())?);
    }
    let Some(board) = board else { return Err("there is no clipboard".to_string()) };
    match thing {
        Thing::Picture(picture) => {
            let (width, height) = (picture.width() as usize, picture.height() as usize);
            board.set_image(arboard::ImageData { width, height, bytes: picture.into_raw().into() })
        }
        Thing::File(path) => board.set().file_list(&[path]),
    }
    .map_err(|e| e.to_string())
}

/// The toast, over everything, in the middle above the status bar (the web
/// booru's `#toast`). Called once a frame, after the page is drawn.
pub fn toast(ctx: &Context) {
    let mut said = SAID.lock().expect("toast");
    let Some(now) = said.as_ref() else { return };
    let age = now.since.elapsed();
    let alpha = if now.tone == Tone::Busy || age <= STAYS { 1.0 } else { 1.0 - (age - STAYS).as_secs_f32() / GOES.as_secs_f32() };
    if alpha <= 0.0 {
        *said = None;
        return;
    }
    if now.tone != Tone::Busy {
        ctx.request_repaint_after(STAYS.saturating_sub(age).max(Duration::from_millis(16)));
    }
    let t = kit::tokens(ctx);
    let (ink, edge) = match now.tone {
        Tone::Busy => (t.text, t.line_strong),
        Tone::Done => (t.text, tokens::mix(tokens::STATE_GOOD, 0.55, t.line_strong)),
        Tone::Failed => (t.danger, tokens::mix(t.danger, 0.55, t.line_strong)),
    };
    let screen = ctx.content_rect();
    let words = text::wrapped(ctx, &now.words, 13.0, SEMIBOLD, ink, 1.3, (screen.width() - 56.0).clamp(80.0, 520.0));
    let size = words.size() + vec2(32.0, 18.0);
    let rect = Rect::from_min_size((screen.center_bottom() - vec2(size.x / 2.0, 52.0 + size.y)).round(), size);
    let mut painter = ctx.layer_painter(LayerId::new(Order::Tooltip, Id::unique("copied-toast")));
    painter.set_opacity(alpha);
    painter.add(paint::shadow_shape(rect, RADIUS_SM, t.shadow_pop));
    painter.rect(rect, corner(RADIUS_SM), t.card, Stroke::new(1.0, edge), StrokeKind::Inside);
    painter.galley(rect.min + vec2(16.0, 9.0), words, Color32::WHITE);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn png(picture: &RgbaImage) -> Vec<u8> {
        let mut out = std::io::Cursor::new(Vec::new());
        picture.write_to(&mut out, image::ImageFormat::Png).expect("a png");
        out.into_inner()
    }

    #[test]
    fn a_picture_keeps_its_size_colours_and_transparency() {
        let mut picture = RgbaImage::from_pixel(3, 2, image::Rgba([200, 10, 20, 255]));
        picture.put_pixel(1, 1, image::Rgba([40, 80, 120, 90]));
        assert_eq!(decode(&png(&picture)).expect("read"), picture);
        assert!(decode(b"not a picture").is_err());
    }

    #[test]
    fn a_frame_on_show_becomes_the_same_pixels() {
        let frame = ColorImage::from_rgba_unmultiplied([2, 1], &[255, 0, 0, 255, 1, 2, 3, 255]);
        let picture = rgba(&frame).expect("pixels");
        assert_eq!((picture.width(), picture.height()), (2, 1));
        assert_eq!(picture.as_raw(), &[255, 0, 0, 255, 1, 2, 3, 255]);
    }

    #[test]
    fn what_is_copied_is_named_for_what_it_is() {
        let of = |mime: &str, cover: Option<&str>| -> Post {
            let item = cover.map(|c| serde_json::json!({ "kind": "game", "cover": c }));
            serde_json::from_value(serde_json::json!({ "id": 1, "hash": "aa", "sha256": "aa", "mime": mime, "extension": "", "item": item })).expect("a post")
        };
        let said = |post: &Post, plays| post_lines(post, plays).into_iter().map(|l| l.1).collect::<Vec<_>>();
        assert_eq!(said(&of("image/png", None), false), ["copy image"]);
        assert_eq!(said(&of("video/mp4", None), false), ["copy thumbnail", "copy the whole video"]);
        assert_eq!(said(&of("video/mp4", None), true), ["copy this frame", "copy the whole video"]);
        let gif = Post { frames: Some(12), extension: ".gif".to_string(), ..of("image/gif", None) };
        assert_eq!(said(&gif, false), ["copy the first frame", "copy the whole GIF"]);
        assert_eq!(said(&gif, true), ["copy this frame", "copy the whole GIF"]);
        // a GIF of one frame is a picture
        assert_eq!(said(&Post { frames: Some(1), ..gif }, false), ["copy image"]);
        // a game or story without a cover has nothing to copy
        assert!(said(&of("", Some("")), false).is_empty());
        assert_eq!(said(&of("", Some("cover.png")), false), ["copy cover"]);
    }

    #[test]
    fn a_copied_file_is_named_with_letters_and_digits_only() {
        assert_eq!(name_of("ab12", ".MP4"), "ab12.mp4");
        assert_eq!(name_of("../..\\ab", "gif/../x"), "ab.gifx");
        assert_eq!(name_of("ab12", ""), "ab12");
    }

    #[test]
    fn only_what_was_copied_long_ago_is_forgotten() {
        let dir = std::env::temp_dir().join(format!("hyrust-clip-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("a folder");
        let (old, new) = (dir.join("old.gif"), dir.join("new.gif"));
        for path in [&old, &new] {
            std::fs::write(path, b"x").expect("a file");
        }
        std::fs::File::options().write(true).open(&old).and_then(|f| f.set_modified(std::time::SystemTime::now() - KEPT - Duration::from_secs(60))).expect("an old date");
        clear_old(&dir);
        assert!(!old.exists() && new.exists());
        std::fs::remove_file(&new).expect("tidy");
        std::fs::remove_dir(&dir).expect("tidy");
    }

    /// Puts a picture on the real clipboard and reads it back, so it is run
    /// only by hand, in a window station of its own (which has a clipboard
    /// of its own): never on the desktop in use.
    #[test]
    #[ignore = "writes the clipboard"]
    fn the_clipboard_takes_a_picture() {
        let picture = RgbaImage::from_fn(640, 400, |x, y| image::Rgba([x as u8, y as u8, 7, 255]));
        set(&mut None, Thing::Picture(picture.clone())).expect("copied");
        let back = arboard::Clipboard::new().expect("clipboard").get_image().expect("a picture");
        assert_eq!((back.width, back.height), (640, 400));
        assert_eq!(&back.bytes[..], picture.as_raw().as_slice());
    }

    /// The same for a file: to be run only in a window station of its own.
    #[test]
    #[ignore = "writes the clipboard"]
    fn the_clipboard_takes_a_file() {
        let path = std::env::temp_dir().join(format!("hyrust-clip-{}.gif", std::process::id()));
        std::fs::write(&path, b"GIF89a").expect("a file");
        set(&mut None, Thing::File(path.clone())).expect("copied");
        let back = arboard::Clipboard::new().expect("clipboard").get().file_list().expect("a file");
        let same = back.len() == 1 && std::fs::read(&back[0]).is_ok_and(|b| b == b"GIF89a") && back[0].file_name() == path.file_name();
        std::fs::remove_file(&path).expect("tidy");
        assert!(same, "{back:?}");
    }
}
