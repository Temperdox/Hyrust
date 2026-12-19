//! Translate one game from the command line, for trying a model:
//! `cargo run -p hyrust-localize --example translate -- <game folder> <copy> <work folder> [model]`

use std::path::Path;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};

use hyrust_localize::job::{self, Hooks, Progress, Settings};
use hyrust_localize::ollama::{ADDRESS, Ollama};
use hyrust_localize::source::{self, Found};

fn main() -> Result<(), String> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [game, copy, work] = [0, 1, 2].map(|i| args.get(i).cloned().unwrap_or_default());
    let model = args.get(3).cloned().unwrap_or_else(|| "qwen3-vl:8b-instruct".into());
    let Found::Rpgm(layout) = source::look(Path::new(&game)) else { return Err("not an RPG Maker MV or MZ game".into()) };
    println!("layout: {}", layout.said());
    let ollama = Ollama::new(ADDRESS, &model)?;
    ollama.start_if_needed()?;
    let progress = Arc::new(Mutex::new(Progress::default()));
    let hooks = Hooks { progress: progress.clone(), cancel: Arc::new(AtomicBool::new(false)), pause: Arc::new(|| false) };
    let watch = progress.clone();
    std::thread::spawn(move || {
        let mut last = String::new();
        loop {
            std::thread::sleep(std::time::Duration::from_millis(500));
            let p = watch.lock().map(|p| format!("{:?} {}/{} {}", p.stage, p.done, p.total, p.note)).unwrap_or_default();
            if p != last {
                println!("{p}");
                last = p;
            }
        }
    });
    let started = std::time::Instant::now();
    let report = job::run(Path::new(&game), &layout, Path::new(&copy), Path::new(&work), &Settings::default(), &ollama, &model, &hooks);
    ollama.unload();
    let report = report?;
    println!("done in {:.0}s: {} of {} lines, {} to review", started.elapsed().as_secs_f32(), report.translated, report.lines, report.review.len());
    Ok(())
}
