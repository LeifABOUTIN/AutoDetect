//! The reading thread: captures the screen (or replays saved frames), runs
//! the pipeline and hands the results to the window.

use std::{
    fs::{self, File, OpenOptions},
    io::Write,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};

use anyhow::{Context, Result, ensure};
use autodetect::{
    events::{self, Event},
    layout::Layout,
    pipeline::{self, Pipeline, ViewFrame},
    profile::Profile,
};
use eframe::egui;
use image::RgbaImage;
use xcap::Monitor;

/// The preview is at most this big.
const PREVIEW: (u32, u32) = (1280, 720);

pub enum Source {
    Screen {
        monitor: usize,
    },
    /// Frames saved earlier, played at the reading rate.
    Frames {
        dir: PathBuf,
    },
}

pub struct Job {
    pub profile: Profile,
    pub models: Option<PathBuf>,
    pub layout: Layout,
    pub source: Source,
    pub fps: f64,
    pub log: Option<PathBuf>,
    pub shots_dir: PathBuf,
}

/// The latest frame. The window shows it when it repaints, so frames can be
/// skipped, but events never are (they come through the channel).
pub struct Latest {
    pub views: Vec<ViewFrame>,
    pub preview: egui::ColorImage,
    pub frame_size: [u32; 2],
    pub ms: u128,
}

pub enum Msg {
    Status(String),
    Events(Vec<(f64, Option<usize>, Event)>),
    Saved(PathBuf),
    /// The thread ended, with an error or not.
    Done(Option<String>),
}

pub struct Worker {
    stop: Arc<AtomicBool>,
    snapshot: Arc<AtomicBool>,
    pub latest: Arc<Mutex<Option<Latest>>>,
    pub rx: mpsc::Receiver<Msg>,
    handle: Option<thread::JoinHandle<()>>,
}

impl Worker {
    pub fn start(job: Job, ctx: egui::Context) -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let snapshot = Arc::new(AtomicBool::new(false));
        let latest = Arc::new(Mutex::new(None));
        let (tx, rx) = mpsc::channel();
        let shared = Shared { stop: stop.clone(), snapshot: snapshot.clone(), latest: latest.clone(), tx, ctx };
        let handle = thread::spawn(move || {
            let result = run(job, &shared);
            let _ = shared.tx.send(Msg::Done(result.err().map(|e| format!("{e:#}"))));
            shared.ctx.request_repaint();
        });
        Self { stop, snapshot, latest, rx, handle: Some(handle) }
    }

    pub fn stop(&self) {
        self.stop.store(true, Ordering::SeqCst);
    }

    /// Saves the next full frame in the screenshots folder.
    pub fn save_screenshot(&self) {
        self.snapshot.store(true, Ordering::SeqCst);
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        // Let it close open matches and write them to the log.
        self.stop();
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

struct Shared {
    stop: Arc<AtomicBool>,
    snapshot: Arc<AtomicBool>,
    latest: Arc<Mutex<Option<Latest>>>,
    tx: mpsc::Sender<Msg>,
    ctx: egui::Context,
}

impl Shared {
    fn send(&self, msg: Msg) {
        let _ = self.tx.send(msg);
        self.ctx.request_repaint();
    }

    fn stopped(&self) -> bool {
        self.stop.load(Ordering::SeqCst)
    }
}

fn run(job: Job, shared: &Shared) -> Result<()> {
    shared.send(Msg::Status("Loading the profile and the OCR models...".into()));
    let game = job.profile.game.clone();
    let reader = pipeline::load_reader(job.profile, job.models.as_deref())?;
    let mut lane = Lane {
        pipeline: Pipeline::new(reader, job.layout),
        log: job
            .log
            .as_deref()
            .map(|path| {
                OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(path)
                    .with_context(|| format!("opening the events file {}", path.display()))
            })
            .transpose()?,
        shots_dir: job.shots_dir,
    };
    let period = Duration::from_secs_f64(1.0 / job.fps);
    let mut t = 0.0;
    match job.source {
        Source::Screen { monitor } => {
            let monitor = Monitor::all()
                .context("listing monitors")?
                .into_iter()
                .nth(monitor)
                .with_context(|| format!("there is no monitor {}", monitor + 1))?;
            shared.send(Msg::Status(format!(
                "Reading {game} on {} at {} fps",
                monitor.name().unwrap_or_default(),
                job.fps
            )));
            let start = Instant::now();
            while !shared.stopped() {
                let tick = Instant::now();
                t = start.elapsed().as_secs_f64();
                match monitor.capture_image() {
                    Ok(frame) => lane.frame(t, &frame, shared)?,
                    Err(e) => shared.send(Msg::Status(format!("Capture failed: {e}"))),
                }
                pace(tick, period);
            }
        }
        Source::Frames { dir } => {
            let frames = frame_files(&dir)?;
            shared.send(Msg::Status(format!("Replaying {} frames of {game} at {} fps", frames.len(), job.fps)));
            for (i, path) in frames.iter().enumerate() {
                if shared.stopped() {
                    break;
                }
                let tick = Instant::now();
                t = i as f64 / job.fps;
                let frame = image::open(path).with_context(|| format!("opening {}", path.display()))?.to_rgba8();
                lane.frame(t, &frame, shared)?;
                pace(tick, period);
            }
            shared.send(Msg::Status(format!("Replayed {} frames", frames.len())));
        }
    }
    let closing: Vec<_> = lane.pipeline.finish(t).into_iter().map(|(pov, e)| (t, pov, e)).collect();
    lane.log(&closing)?;
    if !closing.is_empty() {
        shared.send(Msg::Events(closing));
    }
    Ok(())
}

struct Lane {
    pipeline: Pipeline,
    log: Option<File>,
    shots_dir: PathBuf,
}

impl Lane {
    fn frame(&mut self, t: f64, frame: &RgbaImage, shared: &Shared) -> Result<()> {
        let started = Instant::now();
        let views = self.pipeline.frame(t, frame)?;
        let ms = started.elapsed().as_millis();
        let events: Vec<_> = views.iter().flat_map(|v| v.events.iter().map(move |e| (t, v.pov, e.clone()))).collect();
        self.log(&events)?;
        if !events.is_empty() {
            shared.send(Msg::Events(events));
        }
        if shared.snapshot.swap(false, Ordering::SeqCst) {
            let path = next_screenshot(&self.shots_dir)?;
            frame.save(&path).with_context(|| format!("saving {}", path.display()))?;
            shared.send(Msg::Saved(path));
        }
        let preview = preview(frame);
        *shared.latest.lock().unwrap() =
            Some(Latest { views, preview, frame_size: [frame.width(), frame.height()], ms });
        shared.ctx.request_repaint();
        Ok(())
    }

    fn log(&mut self, events: &[(f64, Option<usize>, Event)]) -> Result<()> {
        if let Some(log) = &mut self.log {
            for (t, pov, event) in events {
                writeln!(log, "{}", events::json_line(*t, *pov, event)?)?;
            }
        }
        Ok(())
    }
}

/// Waits out the rest of the frame period.
fn pace(tick: Instant, period: Duration) {
    if let Some(rest) = period.checked_sub(tick.elapsed()) {
        thread::sleep(rest);
    }
}

fn preview(frame: &RgbaImage) -> egui::ColorImage {
    let scale = (PREVIEW.0 as f32 / frame.width() as f32).min(PREVIEW.1 as f32 / frame.height() as f32).min(1.0);
    let w = ((frame.width() as f32 * scale) as u32).max(1);
    let h = ((frame.height() as f32 * scale) as u32).max(1);
    let small = if scale < 1.0 { image::imageops::thumbnail(frame, w, h) } else { frame.clone() };
    egui::ColorImage::from_rgba_unmultiplied([small.width() as usize, small.height() as usize], small.as_raw())
}

/// The PNG and JPG files of a folder, by name.
pub fn frame_files(dir: &Path) -> Result<Vec<PathBuf>> {
    let mut frames: Vec<PathBuf> = fs::read_dir(dir)
        .with_context(|| format!("reading {}", dir.display()))?
        .filter_map(|entry| entry.ok().map(|e| e.path()))
        .filter(|p| is_image(p))
        .collect();
    frames.sort();
    ensure!(!frames.is_empty(), "no PNG or JPG frames in {}", dir.display());
    Ok(frames)
}

pub fn is_image(path: &Path) -> bool {
    let ext = path.extension().and_then(|e| e.to_str()).map(str::to_ascii_lowercase);
    matches!(ext.as_deref(), Some("png" | "jpg" | "jpeg"))
}

/// The first free `shot-NNN.png` in `dir`.
pub fn next_screenshot(dir: &Path) -> Result<PathBuf> {
    fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
    (1..100_000)
        .map(|n| dir.join(format!("shot-{n:03}.png")))
        .find(|p| !p.exists())
        .context("the screenshots folder is full")
}

/// Captures a monitor after `delay`, into the screenshots folder.
pub fn take_screenshot(monitor: usize, delay: Duration, dir: &Path) -> Result<PathBuf> {
    thread::sleep(delay);
    let monitor = Monitor::all()
        .context("listing monitors")?
        .into_iter()
        .nth(monitor)
        .with_context(|| format!("there is no monitor {}", monitor + 1))?;
    let frame = monitor.capture_image().context("capturing the screen")?;
    let path = next_screenshot(dir)?;
    frame.save(&path).with_context(|| format!("saving {}", path.display()))?;
    Ok(path)
}

/// The monitors, as "1: name 1920x1080 (main)".
pub fn monitors() -> Vec<String> {
    let Ok(monitors) = Monitor::all() else { return Vec::new() };
    monitors
        .iter()
        .enumerate()
        .map(|(i, m)| {
            let main = if m.is_primary().unwrap_or(false) { " (main)" } else { "" };
            format!(
                "{}: {} {}x{}{main}",
                i + 1,
                m.name().unwrap_or_default(),
                m.width().unwrap_or_default(),
                m.height().unwrap_or_default()
            )
        })
        .collect()
}

/// The index of the primary monitor.
pub fn primary_monitor() -> usize {
    Monitor::all().ok().and_then(|ms| ms.iter().position(|m| m.is_primary().unwrap_or(false))).unwrap_or(0)
}
