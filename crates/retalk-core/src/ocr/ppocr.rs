//! PP-OCRv6 Small CPU inference. Desktop text is horizontal, so preserve
//! axis-aligned line boxes for the chat parser instead of rotating the window.
use super::{store::Files, Frame, OcrError};
use crate::{OcrBox, Rect};
use image::{imageops, RgbaImage};
use ort::{session::Session, value::TensorRef};
use tokio_util::sync::CancellationToken;
use zeroize::Zeroizing;

pub(super) const NAME: &str = "PP-OCRv6 Small · ONNX Runtime CPU";
const MAX_LINES: usize = 128;

pub(super) struct Models {
    detector: Session,
    recognizer: Session,
    labels: Vec<String>,
}

fn session(bytes: &[u8]) -> Result<Session, OcrError> {
    let threads = std::thread::available_parallelism().map_or(1, |n| n.get().min(3));
    Session::builder()
        .map_err(|_| OcrError::Runtime)?
        .with_intra_threads(threads)
        .map_err(|_| OcrError::Model)?
        // Let the inactive session sleep while the other one runs.
        .with_intra_op_spinning(false)
        .map_err(|_| OcrError::Model)?
        .with_memory_pattern(false)
        .map_err(|_| OcrError::Model)?
        .commit_from_memory(bytes)
        .map_err(|_| OcrError::Model)
}

// ort rc.12 constructs a native error status on load failure, which can
// recursively request the same, still-uninitialized API. Preflight the exact
// packaged DLL and its dependencies before entering ort's initialization.
#[cfg(windows)]
#[allow(unsafe_code)]
fn windows_environment() -> Result<ort::environment::EnvironmentBuilder, OcrError> {
    use libloading::os::windows::{Library, LOAD_LIBRARY_SEARCH_SYSTEM32};
    use sha2::{Digest, Sha256};
    use std::{fs::OpenOptions, io, os::windows::fs::OpenOptionsExt};

    let path = std::env::current_exe()
        .map_err(|_| OcrError::Runtime)?
        .with_file_name("onnxruntime.dll");
    // FILE_SHARE_READ only. Keep this handle until both loaders are done.
    let mut file = OpenOptions::new().read(true).share_mode(1).open(&path)
        .map_err(|_| OcrError::Runtime)?;
    if file.metadata().map_err(|_| OcrError::Runtime)?.len() != 14_148_680 {
        return Err(OcrError::Runtime);
    }
    let mut hash = Sha256::new();
    io::copy(&mut file, &mut hash).map_err(|_| OcrError::Runtime)?;
    if format!("{:x}", hash.finalize()) != "114947d633e6844ce3c4b51ef6678f776628571d08a5763859c61642c8dcca9c" {
        return Err(OcrError::Runtime);
    }
    // SAFETY: load the verified Microsoft CPU runtime (1.24.2, x64) by
    // absolute path. Its dependencies are restricted to system DLLs, and
    // ort acquires its own reference before the preflight handle is released.
    let _runtime = unsafe { Library::load_with_flags(&path, LOAD_LIBRARY_SEARCH_SYSTEM32) }
        .map_err(|_| OcrError::Runtime)?;
    ort::init_from(path).map_err(|_| OcrError::Runtime)
}

impl Models {
    pub(super) fn load(files: Files) -> Result<Self, OcrError> {
        #[cfg(windows)]
        let environment = windows_environment()?;
        #[cfg(not(windows))]
        let environment = ort::init();
        environment.with_telemetry(false).commit();
        // CTC index 0 is blank. PaddleOCR appends a literal space to the dictionary.
        let keys = std::str::from_utf8(&files.keys).map_err(|_| OcrError::Model)?;
        let mut labels = vec![String::new()];
        labels.extend(keys.lines().map(str::to_owned));
        labels.push(" ".to_owned());
        if labels.len() != 18710 {
            return Err(OcrError::Model);
        }
        Ok(Self {
            detector: session(&files.det)?,
            recognizer: session(&files.rec)?,
            labels,
        })
    }

    pub(super) fn read(
        &mut self,
        image: &RgbaImage,
        panel: Rect,
        cancel: &CancellationToken,
    ) -> Result<Vec<OcrBox>, OcrError> {
        if cancel.is_cancelled() {
            return Err(OcrError::Cancelled);
        }
        let regions = self.locate(image, panel)?;
        let mut result = Vec::new();
        for rect in regions {
            if cancel.is_cancelled() {
                return Err(OcrError::Cancelled);
            }
            if let Some(word) = self.recognize_line(image, rect)? {
                result.push(word);
            }
        }
        Ok(result)
    }

    fn locate(&mut self, image: &RgbaImage, panel: Rect) -> Result<Vec<Rect>, OcrError> {
        let longest = panel.width().max(panel.height()) as f64;
        let zoom = (1280.0 / longest).min(1.5);
        let round32 = |size: i32| ((f64::from(size) * zoom / 32.0).round() as usize).max(1) * 32;
        let (w, h) = (round32(panel.width()), round32(panel.height()));
        let pixels = resize(image, panel, w, h);
        let input = bgr(&pixels.0, w, [0.485, 0.456, 0.406], [0.229, 0.224, 0.225]);
        let tensor = TensorRef::from_array_view(([1, 3, h, w], input.as_slice())).map_err(infer)?;
        let outputs = self.detector.run(ort::inputs![tensor]).map_err(infer)?;
        let (shape, scores) = outputs[0].try_extract_tensor::<f32>().map_err(infer)?;
        if **shape != [1, 1, h as i64, w as i64] {
            return Err(OcrError::Model);
        }
        Ok(regions(scores, w, h, panel))
    }

    fn recognize_line(
        &mut self,
        image: &RgbaImage,
        rect: Rect,
    ) -> Result<Option<OcrBox>, OcrError> {
        let width = (48 * rect.width() as usize)
            .div_ceil(rect.height() as usize)
            .clamp(1, 1600);
        let padded = width.max(320).next_multiple_of(32);
        let pixels = resize(image, rect, width, 48);
        let input = bgr(&pixels.0, padded, [0.5; 3], [0.5; 3]);
        let tensor =
            TensorRef::from_array_view(([1, 3, 48, padded], input.as_slice())).map_err(infer)?;
        let outputs = self.recognizer.run(ort::inputs![tensor]).map_err(infer)?;
        let (shape, values) = outputs[0].try_extract_tensor::<f32>().map_err(infer)?;
        if shape.len() != 3 || shape[0] != 1 || shape[2] != self.labels.len() as i64 {
            return Err(OcrError::Model);
        }
        Ok(decode(values, &self.labels, rect))
    }
}

fn infer(_: ort::Error) -> OcrError {
    OcrError::Inference
}

fn resize(image: &RgbaImage, rect: Rect, w: usize, h: usize) -> Frame {
    let crop = imageops::crop_imm(
        image,
        rect.x1 as u32,
        rect.y1 as u32,
        rect.width() as u32,
        rect.height() as u32,
    );
    Frame(imageops::resize(
        &*crop,
        w as u32,
        h as u32,
        imageops::FilterType::Triangle,
    ))
}

fn bgr(image: &RgbaImage, stride: usize, mean: [f32; 3], std: [f32; 3]) -> Zeroizing<Vec<f32>> {
    let plane = stride * image.height() as usize;
    let mut data = Zeroizing::new(vec![0.0; 3 * plane]);
    for (y, row) in image.rows().enumerate() {
        for (x, p) in row.enumerate() {
            for c in 0..3 {
                data[c * plane + y * stride + x] = (f32::from(p[2 - c]) / 255.0 - mean[c]) / std[c];
            }
        }
    }
    data
}

// DB probability map: collect 8-connected components above the model threshold.
// Expand by area * unclip_ratio / perimeter, then restore physical pixel offsets.
fn regions(scores: &[f32], w: usize, h: usize, panel: Rect) -> Vec<Rect> {
    let mut mask = Zeroizing::new(
        scores
            .iter()
            .map(|&p| u8::from(p > 0.2))
            .collect::<Vec<_>>(),
    );
    let mut stack = Vec::new();
    let mut boxes = Vec::new();
    for start in 0..mask.len() {
        if mask[start] == 0 {
            continue;
        }
        mask[start] = 0;
        stack.push(start);
        let (mut x0, mut y0, mut x1, mut y1) = (w, h, 0, 0);
        let (mut count, mut sum) = (0, 0.0);
        while let Some(i) = stack.pop() {
            let (x, y) = (i % w, i / w);
            x0 = x0.min(x);
            y0 = y0.min(y);
            x1 = x1.max(x + 1);
            y1 = y1.max(y + 1);
            sum += scores[i];
            count += 1;
            for row in y.saturating_sub(1)..=(y + 1).min(h - 1) {
                for col in x.saturating_sub(1)..=(x + 1).min(w - 1) {
                    let j = row * w + col;
                    if mask[j] != 0 {
                        mask[j] = 0;
                        stack.push(j);
                    }
                }
            }
        }
        let (dx, dy) = (x1 - x0, y1 - y0);
        if dx < 3 || dy < 3 || sum < 0.45 * count as f32 {
            continue;
        }
        let pad = (1.4 * (dx * dy) as f64 / (2 * (dx + dy)) as f64).round() as usize;
        let x = |v| panel.x1 + ((v * panel.width() as usize + w / 2) / w) as i32;
        let y = |v| panel.y1 + ((v * panel.height() as usize + h / 2) / h) as i32;
        let r = Rect::new(
            x(x0.saturating_sub(pad)),
            y(y0.saturating_sub(pad)),
            x((x1 + pad).min(w)),
            y((y1 + pad).min(h)),
        );
        if r.width() > 0 && r.height() > 0 {
            boxes.push(r);
        }
    }
    boxes.sort_by_key(|r| (r.y1, r.x1));
    // Bound work for busy windows, keeping the header and latest messages.
    if boxes.len() > MAX_LINES {
        boxes.drain(4..boxes.len() - (MAX_LINES - 4));
    }
    boxes
}

fn decode(values: &[f32], labels: &[impl AsRef<str>], rect: Rect) -> Option<OcrBox> {
    let mut text = Zeroizing::new(String::new());
    let (mut last, mut sum, mut n) = (0, 0.0, 0);
    for step in values.chunks_exact(labels.len()) {
        let (mut index, mut best) = (0, step[0]);
        for (i, &p) in step.iter().enumerate().skip(1) {
            if p > best {
                best = p;
                index = i;
            }
        }
        if index != 0 && index != last {
            text.push_str(labels[index].as_ref());
            sum += best;
            n += 1;
        }
        last = index;
    }
    let text = text.trim();
    if text.is_empty() || n == 0 || sum < 0.5 * n as f32 {
        return None;
    }
    Some(OcrBox::new(text, rect, sum / n as f32))
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgba;

    #[test]
    fn recognizer_uses_bgr_planes_and_zero_padding() {
        let image = RgbaImage::from_pixel(1, 1, Rgba([255, 0, 128, 255]));
        let input = bgr(&image, 2, [0.5; 3], [0.5; 3]);
        assert!((input[0] - 1.0 / 255.0).abs() < 1e-6);
        assert_eq!(&input[1..], &[0.0, -1.0, 0.0, 1.0, 0.0]);
    }

    #[test]
    fn text_regions_clip_at_borders_and_map_to_original_panel() {
        let mut scores = [0.0; 20 * 10];
        for y in 0..4 {
            scores[y * 20..y * 20 + 4].fill(0.95);
            scores[y * 20 + 8..y * 20 + 12].fill(0.3);
        }
        scores[199] = 0.95;
        let panel = Rect::new(100, 15, 140, 35);
        assert_eq!(
            regions(&scores, 20, 10, panel),
            [Rect::new(100, 15, 110, 25)]
        );
    }

    #[test]
    fn ctc_merges_adjacent_duplicates_but_keeps_repeats_after_blank() {
        #[rustfmt::skip]
        let scores = [
            0.0, 0.9, 0.1,
            0.0, 0.8, 0.2,
            1.0, 0.0, 0.0,
            0.0, 0.9, 0.1,
            0.0, 0.1, 0.9,
        ];
        let labels = ["", "谢", "你"];
        let rect = Rect::new(8, 3, 57, 21);
        let line = decode(&scores, &labels, rect).unwrap();
        assert_eq!(line.text, "谢谢你");
        assert_eq!(line.rect, rect);
        assert!((line.confidence - 0.9).abs() < 1e-6);
        assert!(decode(&[1.0, 0.0, 0.0], &labels, rect).is_none());
        assert!(decode(&[0.3, 0.4, 0.3], &labels, rect).is_none());
    }
}
