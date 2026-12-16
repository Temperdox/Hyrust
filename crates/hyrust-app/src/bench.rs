//! `--bench FILE`: timings for comparing this app with the web apps. Off
//! unless asked for. Named moments (`mark`) and every frame (when it
//! began and how long drawing it took) are written to FILE as CSV when the
//! app quits: `mark,NAME,MS` and `frame,MS,UI_MS`, in milliseconds since
//! the app started; the first line, `start,EPOCH_MS`, is when that was.

use std::sync::Mutex;
use std::time::Instant;

struct Bench {
    file: std::path::PathBuf,
    start: Instant,
    /// The same moment on the wall clock, in ms since 1970, for lining
    /// these up with what other programs measured.
    epoch: f64,
    marks: Vec<(String, f64)>,
    frames: Vec<(f64, f64)>,
    /// What asked for the frames drawn while a script waited, and how often.
    causes: std::collections::BTreeMap<String, u32>,
    /// Values noted by name as frames are drawn (`sample`).
    samples: Vec<(f64, String, String)>,
}

static BENCH: Mutex<Option<Bench>> = Mutex::new(None);

/// Start measuring; `start` is when the program began.
pub fn begin(file: std::path::PathBuf, start: Instant) {
    *BENCH.lock().unwrap_or_else(|e| e.into_inner()) = Some(Bench { file, start, epoch: std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0.0, |d| d.as_secs_f64() * 1000.0) - start.elapsed().as_secs_f64() * 1000.0, marks: Vec::new(), frames: Vec::new(), causes: Default::default(), samples: Vec::new() });
}

pub fn on() -> bool {
    BENCH.lock().is_ok_and(|b| b.is_some())
}

/// A named moment, kept the first time only. A script's `open-...` mark
/// starts the wait for a loaded grid again.
pub fn mark(name: &str) {
    if let Ok(mut b) = BENCH.lock()
        && let Some(b) = b.as_mut()
        && !b.marks.iter().any(|(n, _)| n == name)
    {
        if name.starts_with("open-") {
            b.marks.retain(|(n, _)| !matches!(n.as_str(), "grid-ready" | "files-asked" | "files-came"));
        }
        let at = b.start.elapsed().as_secs_f64() * 1000.0;
        b.marks.push((name.to_string(), at));
    }
}

/// A scripted press: the first one after the `open-grid` mark is the
/// moment the grid was asked for.
pub fn click() {
    let after_open = BENCH.lock().is_ok_and(|b| b.as_ref().is_some_and(|b| b.marks.iter().any(|(n, _)| n == "open-grid")));
    if after_open {
        mark("open-click");
    }
}

/// A frame that began at `began` and took `ui_ms` to lay out and draw.
pub fn frame(began: Instant, ui_ms: f64) {
    if let Ok(mut b) = BENCH.lock()
        && let Some(b) = b.as_mut()
    {
        let at = began.duration_since(b.start).as_secs_f64() * 1000.0;
        b.frames.push((at, ui_ms));
    }
}

/// A value noted by name this frame (such as where a grid's first row
/// is), written as `sample,MS,NAME,VALUES`: for following movement frame by
/// frame. Nothing unless `--bench` is on.
pub fn sample(name: &str, values: &[f64]) {
    if let Ok(mut b) = BENCH.lock()
        && let Some(b) = b.as_mut()
    {
        let at = b.start.elapsed().as_secs_f64() * 1000.0;
        b.samples.push((at, name.to_string(), values.iter().map(|v| format!("{v:.2}")).collect::<Vec<_>>().join(",")));
    }
}

/// What asked for this frame (counted while the app should be at rest).
pub fn causes(ctx: &eframe::egui::Context) {
    if let Ok(mut b) = BENCH.lock()
        && let Some(b) = b.as_mut()
    {
        for c in ctx.repaint_causes() {
            *b.causes.entry(c.to_string()).or_default() += 1;
        }
    }
}

/// Write it all out.
pub fn finish() {
    if let Ok(mut b) = BENCH.lock()
        && let Some(b) = b.take()
    {
        let mut out = format!("start,{:.3}
", b.epoch);
        for (name, at) in &b.marks {
            out.push_str(&format!("mark,{name},{at:.3}\n"));
        }
        for (cause, n) in &b.causes {
            out.push_str(&format!("cause,{n},{}
", cause.replace(',', ";")));
        }
        for (at, name, values) in &b.samples {
            out.push_str(&format!("sample,{at:.3},{name},{values}\n"));
        }
        for (at, ui) in &b.frames {
            out.push_str(&format!("frame,{at:.3},{ui:.3}\n"));
        }
        if let Err(e) = std::fs::write(&b.file, out) {
            eprintln!("could not write {}: {e}", b.file.display());
        }
    }
}
