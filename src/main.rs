//! hud-stats: reads a game's HUD from the screen and turns it into events
//! and match stats. See README.md.

mod events;
mod games;
mod icons;
mod ocr;
mod profile;
mod reader;
mod stabilizer;
mod vision;

use std::{
    fs,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

use anyhow::{Context, Result, ensure};
use clap::{Args, Parser, Subcommand};
use image::{Rgba, RgbaImage};
use xcap::Monitor;

use crate::{
    events::{Event, Output},
    games::Game,
    ocr::Ocr,
    profile::Profile,
    reader::HudReader,
    stabilizer::Stabilizer,
};

#[derive(Parser)]
#[command(version, about = "Reads a game's HUD from the screen and turns it into events and match stats.")]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// List the monitors that can be captured.
    Monitors,
    /// Save a screenshot, to measure where the HUD values are.
    Snap {
        #[command(flatten)]
        screen: Screen,
        #[arg(short, long, default_value = "screenshot.png")]
        out: PathBuf,
        /// Seconds to wait first, to switch back to the game.
        #[arg(long, default_value_t = 0)]
        delay: u64,
    },
    /// Read the HUD of one screenshot and save an image of every region.
    Test {
        image: PathBuf,
        #[command(flatten)]
        setup: Setup,
        /// Where to write the region images.
        #[arg(long, default_value = "debug")]
        debug_dir: PathBuf,
    },
    /// Save a field's region from a screenshot as a reference image for an
    /// icon field, e.g. `label shot.png p1_character Ryu`.
    Label {
        image: PathBuf,
        /// The icon field (its `id` in the profile).
        field: String,
        /// The name the image stands for; it becomes the file name.
        name: String,
        #[command(flatten)]
        setup: Setup,
    },
    /// Watch the screen and print events as JSON lines (Ctrl+C to stop).
    Run {
        #[command(flatten)]
        setup: Setup,
        #[command(flatten)]
        screen: Screen,
        /// Frames read per second.
        #[arg(long, default_value_t = 4.0)]
        fps: f64,
        /// Also append the events to this file.
        #[arg(long)]
        log: Option<PathBuf>,
        /// Save every captured frame in this folder, to replay later.
        #[arg(long)]
        save_frames: Option<PathBuf>,
    },
    /// Process saved frames (PNG or JPG, in file name order) as if they were live.
    Replay {
        dir: PathBuf,
        #[command(flatten)]
        setup: Setup,
        /// The rate the frames were saved at.
        #[arg(long, default_value_t = 4.0)]
        fps: f64,
        /// Also append the events to this file.
        #[arg(long)]
        log: Option<PathBuf>,
    },
}

#[derive(Args)]
struct Setup {
    /// Built-in game profile.
    #[arg(long, default_value = "fortnite")]
    game: String,
    /// Profile file to use instead of the built-in one.
    #[arg(long)]
    profile: Option<PathBuf>,
    /// Folder with the OCR model files.
    #[arg(long)]
    models: Option<PathBuf>,
    /// Print every frame's readings to stderr.
    #[arg(short, long)]
    verbose: bool,
}

impl Setup {
    fn profile(&self) -> Result<Profile> {
        match &self.profile {
            Some(path) => Profile::load(path),
            None => Profile::builtin(&self.game),
        }
    }

    fn reader(&self) -> Result<HudReader> {
        let profile = self.profile()?;
        let ocr = if profile.needs_ocr() {
            let models = ocr::models_dir(self.models.as_deref())?;
            Some(Ocr::load(&models, profile.has_text_fields())?)
        } else {
            None
        };
        HudReader::new(profile, ocr)
    }
}

#[derive(Args)]
struct Screen {
    /// Monitor number from `monitors`. Default: the primary monitor.
    #[arg(long)]
    monitor: Option<usize>,
}

impl Screen {
    fn monitor(&self) -> Result<Monitor> {
        let monitors = Monitor::all().context("listing monitors")?;
        let index = match self.monitor {
            Some(i) => i,
            None => monitors.iter().position(|m| m.is_primary().unwrap_or(false)).unwrap_or(0),
        };
        monitors
            .into_iter()
            .nth(index)
            .with_context(|| format!("no monitor {index}; see `hud-stats monitors`"))
    }
}

/// Frame → readings → trusted values → events.
struct Pipeline {
    reader: HudReader,
    hud: Stabilizer,
    game: Box<dyn Game>,
    out: Output,
    verbose: bool,
}

impl Pipeline {
    fn new(setup: &Setup, log: Option<&Path>) -> Result<Self> {
        let reader = setup.reader()?;
        Ok(Self {
            hud: Stabilizer::new(reader.profile.stable_frames),
            game: games::for_game(&reader.profile.game),
            out: Output::new(log)?,
            verbose: setup.verbose,
            reader,
        })
    }

    fn frame(&mut self, t: f64, frame: &RgbaImage) -> Result<()> {
        let started = Instant::now();
        let values = self.reader.read_frame(frame)?;
        if self.verbose {
            let shown: Vec<String> = values
                .iter()
                .map(|(id, v)| format!("{id}={}", v.as_ref().map_or("-".to_string(), |v| v.to_string())))
                .collect();
            let ms = started.elapsed().as_millis();
            eprintln!("[{t:7.2}] {}  ({ms} ms)", shown.join("  "));
        }
        let changes = self.hud.update(&values);
        for change in &changes {
            let event = Event::Value { field: change.field.clone(), value: change.to.clone() };
            self.out.emit(t, &event)?;
        }
        for event in self.game.update(t, &self.hud, &changes) {
            self.out.emit(t, &event)?;
        }
        Ok(())
    }

    fn finish(&mut self, t: f64) -> Result<()> {
        for event in self.game.finish(t) {
            self.out.emit(t, &event)?;
        }
        Ok(())
    }
}

fn main() -> Result<()> {
    match Cli::parse().command {
        Command::Monitors => list_monitors(),
        Command::Snap { screen, out, delay } => snap(&screen, &out, delay),
        Command::Test { image, setup, debug_dir } => test_image(&image, &setup, &debug_dir),
        Command::Label { image, field, name, setup } => label(&image, &field, &name, &setup),
        Command::Run { setup, screen, fps, log, save_frames } => {
            run(&setup, &screen, fps, log.as_deref(), save_frames.as_deref())
        }
        Command::Replay { dir, setup, fps, log } => replay(&dir, &setup, fps, log.as_deref()),
    }
}

fn list_monitors() -> Result<()> {
    // Some systems can't report every property; show "?" rather than fail.
    fn show<T: std::fmt::Display>(v: xcap::XCapResult<T>) -> String {
        v.map_or("?".to_string(), |v| v.to_string())
    }
    for (i, m) in Monitor::all().context("listing monitors")?.iter().enumerate() {
        let primary = if m.is_primary().unwrap_or(false) { "  [primary]" } else { "" };
        println!(
            "{i}: {} {}x{} at ({}, {}){primary}",
            show(m.name()),
            show(m.width()),
            show(m.height()),
            show(m.x()),
            show(m.y())
        );
    }
    Ok(())
}

fn snap(screen: &Screen, out: &Path, delay: u64) -> Result<()> {
    let monitor = screen.monitor()?;
    if delay > 0 {
        eprintln!("Taking the screenshot in {delay} s...");
        thread::sleep(Duration::from_secs(delay));
    }
    let frame = monitor.capture_image().context("capturing the screen")?;
    frame.save(out).with_context(|| format!("saving {}", out.display()))?;
    println!("saved {} ({}x{})", out.display(), frame.width(), frame.height());
    Ok(())
}

fn test_image(path: &Path, setup: &Setup, debug_dir: &Path) -> Result<()> {
    const GREEN: Rgba<u8> = Rgba([0, 255, 0, 255]);
    const RED: Rgba<u8> = Rgba([255, 0, 0, 255]);
    const GREY: Rgba<u8> = Rgba([160, 160, 160, 255]);

    let frame = image::open(path).with_context(|| format!("opening {}", path.display()))?.to_rgba8();
    let mut reader = setup.reader()?;
    fs::create_dir_all(debug_dir)?;
    let mut overview = frame.clone();
    let thickness = (frame.height() / 540).max(2);

    println!("{} ({}x{}), profile '{}'", path.display(), frame.width(), frame.height(), reader.profile.game);
    for read in reader.read_all(&frame)? {
        let value = read.value.as_ref().map_or("-".to_string(), |v| v.to_string());
        let region = read.rect.map_or(String::new(), |r| format!("   region {r}"));
        println!("  {:<16} {value:<10} {}{region}", read.id, read.detail);
        if let Some(crop) = &read.crop {
            crop.save(debug_dir.join(format!("{}.png", read.id)))?;
        }
        if let Some(bin) = &read.binarized {
            bin.save(debug_dir.join(format!("{}.bin.png", read.id)))?;
        }
        if let Some(rect) = read.rect {
            let color = match (&read.crop, &read.value) {
                (None, _) => GREY,
                (Some(_), Some(_)) => GREEN,
                (Some(_), None) => RED,
            };
            vision::outline(&mut overview, rect, color, thickness);
        }
    }
    overview.save(debug_dir.join("regions.png"))?;
    println!(
        "Images saved in {}: regions.png outlines every region (green: read, red: not read, \
         grey: skipped); <field>.png is the region, <field>.bin.png what the OCR saw.",
        debug_dir.display()
    );
    Ok(())
}

fn label(path: &Path, field_id: &str, name: &str, setup: &Setup) -> Result<()> {
    ensure!(
        !name.is_empty() && !name.contains(['/', '\\', '.', ':']),
        "the name becomes a file name: no '/', '\\', '.' or ':'"
    );
    let profile = setup.profile()?;
    let field = profile.field(field_id).with_context(|| format!("no field '{field_id}' in the profile"))?;
    let dir = field.icons.as_ref().with_context(|| format!("'{field_id}' is not an icon field"))?;
    let dir = profile.dir.join(dir);
    let frame = image::open(path).with_context(|| format!("opening {}", path.display()))?.to_rgba8();
    let rect = profile.pixel_rect(field, frame.dimensions()).context("the region is off this screenshot")?;
    fs::create_dir_all(&dir)?;
    let out = dir.join(format!("{name}.png"));
    vision::crop(&frame, rect).save(&out)?;
    println!("saved {} ({rect})", out.display());
    Ok(())
}

fn run(setup: &Setup, screen: &Screen, fps: f64, log: Option<&Path>, save_frames: Option<&Path>) -> Result<()> {
    ensure!(fps > 0.0 && fps <= 60.0, "--fps must be above 0 and at most 60");
    let mut pipeline = Pipeline::new(setup, log)?;
    let monitor = screen.monitor()?;
    if let Some(dir) = save_frames {
        fs::create_dir_all(dir)?;
    }
    let stop = Arc::new(AtomicBool::new(false));
    let stop_flag = stop.clone();
    ctrlc::set_handler(move || stop_flag.store(true, Ordering::SeqCst))?;

    eprintln!(
        "Reading {} on {} ({}x{}) at {fps} fps. Ctrl+C to stop.",
        pipeline.reader.profile.game,
        monitor.name().unwrap_or_default(),
        monitor.width()?,
        monitor.height()?
    );
    let period = Duration::from_secs_f64(1.0 / fps);
    let start = Instant::now();
    let mut late_frames = 0u32;
    let mut n = 0u64;
    while !stop.load(Ordering::SeqCst) {
        let tick = Instant::now();
        match monitor.capture_image() {
            Ok(frame) => {
                pipeline.frame(start.elapsed().as_secs_f64(), &frame)?;
                if let Some(dir) = save_frames {
                    frame.save(dir.join(format!("{n:06}.png")))?;
                }
                n += 1;
            }
            Err(e) => eprintln!("capture failed: {e}"),
        }
        match period.checked_sub(tick.elapsed()) {
            Some(rest) => thread::sleep(rest),
            None => {
                late_frames += 1;
                if late_frames == 10 {
                    eprintln!("note: frames take longer than 1/{fps} s to process; try a lower --fps");
                }
            }
        }
    }
    pipeline.finish(start.elapsed().as_secs_f64())
}

fn replay(dir: &Path, setup: &Setup, fps: f64, log: Option<&Path>) -> Result<()> {
    ensure!(fps > 0.0, "--fps must be above 0");
    let mut frames: Vec<PathBuf> = fs::read_dir(dir)
        .with_context(|| format!("reading {}", dir.display()))?
        .filter_map(|entry| entry.ok().map(|e| e.path()))
        .filter(|p| {
            let ext = p.extension().and_then(|e| e.to_str()).map(str::to_ascii_lowercase);
            matches!(ext.as_deref(), Some("png" | "jpg" | "jpeg"))
        })
        .collect();
    frames.sort();
    ensure!(!frames.is_empty(), "no PNG or JPG frames in {}", dir.display());

    let mut pipeline = Pipeline::new(setup, log)?;
    let mut t = 0.0;
    for (i, path) in frames.iter().enumerate() {
        t = i as f64 / fps;
        let frame = image::open(path).with_context(|| format!("opening {}", path.display()))?.to_rgba8();
        pipeline.frame(t, &frame)?;
    }
    pipeline.finish(t)
}
