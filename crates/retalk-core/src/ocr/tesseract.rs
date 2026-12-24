use super::{OcrEngine, OcrError};
use crate::{OcrBox, Rect};
use async_trait::async_trait;
use image::{codecs::png::PngEncoder, ExtendedColorType, ImageEncoder, RgbaImage};
use std::{process::Stdio, time::Duration};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    process::Command, time::timeout,
};
use zeroize::Zeroizing;

const MAX_TSV_BYTES: u64 = 16 * 1024 * 1024;

pub struct TesseractEngine {
    languages: String,
}

impl TesseractEngine {
    pub async fn detect() -> Result<Self, OcrError> {
        let bytes = run(&["--list-langs"], &[]).await?;
        let installed = std::str::from_utf8(&bytes).map_err(|_| OcrError::NoLanguages)?;
        Self::from_languages(installed)
    }

    fn from_languages(output: &str) -> Result<Self, OcrError> {
        let languages = ["chi_sim", "chi_tra", "eng"]
            .into_iter()
            .filter(|lang| output.lines().any(|s| s.trim() == *lang))
            .collect::<Vec<_>>()
            .join("+");
        if languages.is_empty() {
            return Err(OcrError::NoLanguages);
        }
        Ok(Self { languages })
    }

    pub fn languages(&self) -> &str {
        &self.languages
    }
}

#[async_trait]
impl OcrEngine for TesseractEngine {
    fn name(&self) -> &str {
        "tesseract"
    }

    fn prefers_larger_text(&self) -> bool {
        self.languages.contains("chi_")
    }

    async fn recognize(&self, image: &RgbaImage) -> Result<Vec<OcrBox>, OcrError> {
        if image.width() == 0 || image.height() == 0 {
            return Err(OcrError::EmptyImage);
        }
        let mut png = Zeroizing::new(Vec::new());
        PngEncoder::new(&mut *png)
            .write_image(
                image.as_raw(),
                image.width(),
                image.height(),
                ExtendedColorType::Rgba8,
            )
            .map_err(|_| OcrError::Encode)?;
        // Sparse text mode preserves the spatially separated panels of a chat UI.
        // A memory PNG has no scanner DPI. Supply desktop DPI so Tesseract
        // doesn't estimate it from the largest text (usually the window title).
        let args = [
            "stdin",
            "stdout",
            "-l",
            &self.languages,
            "--psm",
            "11",
            "--dpi",
            "96",
            "tsv",
        ];
        let bytes = run(&args, &png).await?;
        parse_tesseract_tsv(
            std::str::from_utf8(&bytes).map_err(|_| OcrError::InvalidTsv)?,
        )
    }
}

async fn run(args: &[&str], input: &[u8]) -> Result<Zeroizing<Vec<u8>>, OcrError> {
    let mut child = Command::new("tesseract")
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()?;
    let mut stdin = child.stdin.take().expect("stdin piped");
    let stdout = child.stdout.take().expect("stdout piped");
    let send = async move {
        stdin.write_all(input).await?;
        // EOF allows the CLI to start decoding.
        drop(stdin);
        Ok::<_, OcrError>(())
    };
    let read = async move {
        let mut output = Zeroizing::new(Vec::new());
        let count = stdout.take(MAX_TSV_BYTES + 1).read_to_end(&mut output).await?;
        if count as u64 > MAX_TSV_BYTES {
            return Err(OcrError::InvalidTsv);
        }
        Ok(output)
    };
    let wait = async {
        if !child.wait().await?.success() {
            return Err(OcrError::CliFailed);
        }
        Ok(())
    };
    // Drain stdout concurrently with the write to avoid a full-pipe deadlock.
    let (_, output, _) = timeout(Duration::from_secs(20), async {
        tokio::try_join!(send, read, wait)
    })
    .await
    .map_err(|_| OcrError::TimedOut)??;
    Ok(output)
}

/// Keep word-level X coordinates to preserve column gutters. Tesseract's CJK
/// boxes often overlap and extend far above/below the line, so use their
/// level-4 line's vertical span when available.
pub fn parse_tesseract_tsv(tsv: &str) -> Result<Vec<OcrBox>, OcrError> {
    let mut boxes = Vec::new();
    let mut rows = tsv.trim_start_matches('\u{feff}').lines();
    let header = rows.next().ok_or(OcrError::InvalidTsv)?;
    if !header.starts_with("level\t")
        || !header.ends_with("left\ttop\twidth\theight\tconf\ttext")
    {
        return Err(OcrError::InvalidTsv);
    }
    let mut baseline = None;
    for row in rows {
        if row.trim().is_empty() {
            continue;
        }
        let mut fields = row.splitn(12, '\t');
        let is_line = match fields.next() {
            Some("5") => false,
            Some("4") => true,
            Some("1" | "2" | "3") => {
                baseline = None;
                continue;
            }
            _ => return Err(OcrError::InvalidTsv),
        };
        let mut fields = fields.skip(5);
        let mut number = || {
            fields.next().and_then(|s| s.parse::<i32>().ok()).ok_or(OcrError::InvalidTsv)
        };
        let (x, y, width, height) = (number()?, number()?, number()?, number()?);
        let x2 = x.checked_add(width).ok_or(OcrError::InvalidTsv)?;
        let y2 = y.checked_add(height).ok_or(OcrError::InvalidTsv)?;
        let mut rect = Rect::new(x, y, x2, y2);
        if is_line {
            baseline = Some(rect);
            continue;
        }
        let confidence = fields
            .next()
            .and_then(|s| s.parse::<f32>().ok())
            .ok_or(OcrError::InvalidTsv)?;
        let text = fields.next().ok_or(OcrError::InvalidTsv)?.trim();
        if text.is_empty() || width <= 0 || height <= 0
            || !(0.0..=100.0).contains(&confidence)
        {
            continue;
        }
        if let Some(line) = baseline {
            if let Some(clipped) = rect.intersection(line) {
                rect = Rect::new(clipped.x1, line.y1, clipped.x2, line.y2);
            }
        }
        boxes.push(OcrBox::new(text, rect, confidence / 100.0));
    }
    Ok(boxes)
}

#[cfg(test)]
mod tests {
    use super::*;

    const HEADER: &str = "level\tpage_num\tblock_num\tpar_num\tline_num\tword_num\tleft\ttop\twidth\theight\tconf\ttext\r\n";

    #[test]
    fn selects_only_installed_languages() {
        let engine = TesseractEngine::from_languages(
                "List of available languages:\neng\nchi_sim\nosd\n",
            )
            .unwrap();
        assert_eq!(engine.languages(), "chi_sim+eng");
        assert!(engine.prefers_larger_text());
        let english = TesseractEngine::from_languages("eng\r\n").unwrap();
        assert_eq!(english.languages(), "eng");
        assert!(!english.prefers_larger_text());
        assert!(matches!(TesseractEngine::from_languages("osd\n"), Err(OcrError::NoLanguages)));
    }

    #[test]
    fn tsv_words_keep_unicode_and_coordinates_and_exclude_line_rectangles() {
        let rows = concat!(
            "4\t1\t1\t1\t1\t0\t0\t23\t500\t20\t-1\t\r\n",
            "5\t1\t1\t1\t1\t1\t10\t23\t41\t20\t87.5\t你好\r\n",
            "5\t1\t1\t1\t1\t2\t58\t23\t90\t20\t93.0\tReTalk\r\n",
            "5\t1\t1\t1\t1\t3\t99\t23\t90\t20\t-1\t \r\n"
        );
        let boxes = parse_tesseract_tsv(&format!("\u{feff}{HEADER}{rows}")).unwrap();
        assert_eq!(boxes.len(), 2);
        assert_eq!(boxes[0], OcrBox::new("你好", Rect::new(10, 23, 51, 43), 0.875));
        assert_eq!(boxes[1].rect, Rect::new(58, 23, 148, 43));
        assert!(parse_tesseract_tsv(HEADER).unwrap().is_empty());
    }

    #[test]
    fn malformed_rows_and_overflows_fail_without_leaking_text() {
        for raw in [
            "secret".to_string(),
            format!("{HEADER}5\t1\tsecret"),
            format!("{HEADER}5\t1\t1\t1\t1\t1\t2147483647\t11\t2\t14\t99\tsecret"),
        ] {
            let error = parse_tesseract_tsv(&raw).unwrap_err();
            assert!(!error.to_string().contains("secret"));
        }
    }
}
