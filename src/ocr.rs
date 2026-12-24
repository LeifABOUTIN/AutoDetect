//! Text recognition with ocrs: pure Rust, runs on the CPU, no install needed
//! beyond two model files.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, anyhow, ensure};
use image::GrayImage;
use ocrs::{ImageSource, OcrEngine, OcrEngineParams};
use rten_imageproc::{RectF, RotatedRect};

use crate::vision;

pub const DETECTION_MODEL: &str = "text-detection.onnx";
pub const RECOGNITION_MODEL: &str = "text-recognition.onnx";

/// Characters the number reader may output. `/` lets "75/100" split cleanly.
const NUMBER_CHARS: &str = "0123456789/";
/// Space left around the text, as a share of its height. Tested: 0 to 0.15
/// all read correctly; larger margins start dropping or inventing digits.
const LINE_MARGIN: f32 = 0.1;

pub struct Ocr {
    numbers: OcrEngine,
    /// Only loaded when a profile has text fields.
    text: Option<OcrEngine>,
}

impl Ocr {
    pub fn load(models_dir: &Path, with_text: bool) -> Result<Self> {
        Ok(Self {
            numbers: engine(models_dir, Some(NUMBER_CHARS))?,
            text: if with_text { Some(engine(models_dir, None)?) } else { None },
        })
    }

    /// Reads the text in a binarized crop (black text on white).
    ///
    /// By default the text is read as one line, in a box drawn tightly
    /// around the text pixels. That matches the boxes the recognition model
    /// was trained on (reading the whole crop drops digits) and is much
    /// faster than running the text detector, which `detect` does instead.
    pub fn read(&self, image: &GrayImage, numbers_only: bool, detect: bool) -> Result<String> {
        let engine =
            if numbers_only { &self.numbers } else { self.text.as_ref().context("the text reader was not loaded")? };
        let source = ImageSource::from_bytes(image.as_raw(), image.dimensions())
            .map_err(|e| anyhow!("unusable image: {e:?}"))?;
        let input = engine.prepare_input(source)?;
        let lines = if detect {
            let words = engine.detect_words(&input)?;
            engine.find_text_lines(&input, &words)
        } else {
            let Some(b) = vision::text_bounds(image) else {
                return Ok(String::new());
            };
            let (w, h) = image.dimensions();
            let margin = (b.h as f32 * LINE_MARGIN).max(1.0);
            let line = RectF::from_tlbr(
                (b.y as f32 - margin).max(0.0),
                (b.x as f32 - margin).max(0.0),
                ((b.y + b.h) as f32 + margin).min(h as f32),
                ((b.x + b.w) as f32 + margin).min(w as f32),
            );
            vec![vec![RotatedRect::from_rect(line)]]
        };
        let text: Vec<String> =
            engine.recognize_text(&input, &lines)?.into_iter().flatten().map(|line| line.to_string()).collect();
        Ok(text.join(" ").trim().to_string())
    }
}

fn engine(dir: &Path, allowed_chars: Option<&str>) -> Result<OcrEngine> {
    let load = |name: &str| {
        let path = dir.join(name);
        rten::Model::load_file(&path).with_context(|| format!("loading OCR model {}", path.display()))
    };
    Ok(OcrEngine::new(OcrEngineParams {
        detection_model: Some(load(DETECTION_MODEL)?),
        recognition_model: Some(load(RECOGNITION_MODEL)?),
        allowed_chars: allowed_chars.map(String::from),
        ..Default::default()
    })?)
}

/// The models folder: `explicit` if given, else `./models`, else `models`
/// next to the executable.
pub fn models_dir(explicit: Option<&Path>) -> Result<PathBuf> {
    let has_models = |dir: &Path| dir.join(RECOGNITION_MODEL).is_file() && dir.join(DETECTION_MODEL).is_file();
    if let Some(dir) = explicit {
        ensure!(
            has_models(dir),
            "no OCR models in {}: download them there with the Download button of autodetect-gui, \
             or `autodetect download-models --to {}`",
            dir.display(),
            dir.display()
        );
        return Ok(dir.to_path_buf());
    }
    let mut candidates = vec![PathBuf::from("models")];
    if let Some(exe_dir) = std::env::current_exe().ok().and_then(|p| p.parent().map(Path::to_path_buf)) {
        candidates.push(exe_dir.join("models"));
    }
    candidates.into_iter().find(|dir| has_models(dir)).context(
        "OCR models not found. Download them with the Download button of autodetect-gui, \
             `autodetect download-models`, or pass --models <folder>",
    )
}
