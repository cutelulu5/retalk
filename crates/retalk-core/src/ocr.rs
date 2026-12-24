//! Offline OCR only. The manager owns and clears the captured frame, including
//! when the recognition future is cancelled. No screenshot paths or cloud API.

mod tesseract;
pub use tesseract::{parse_tesseract_tsv, TesseractEngine};

use crate::OcrBox;
use async_trait::async_trait;
use image::{imageops, RgbaImage};
use std::{env, future::Future, path::{Path, PathBuf}};
use thiserror::Error;
use zeroize::Zeroize;

#[derive(Debug, Error)]
pub enum OcrError {
    #[error("截图尺寸为空，请检查活动窗口")]
    EmptyImage,
    #[error("无效的显示器缩放比例")]
    InvalidScale,
    #[error("无法在内存中缩放 OCR 图像")]
    Resize,
    #[error("无法在内存中编码 OCR 图像")]
    Encode,
    #[error("OCR 模型目录 {dir} 缺少或包含空文件 {missing}")]
    MissingModels { dir: PathBuf, missing: String },
    #[error("无法初始化本地 ONNX 推理引擎：{0}")]
    Onnx(String),
    #[error("无法启动 Tesseract 或读写其管道：{0}")]
    Io(#[from] std::io::Error),
    #[error("Tesseract 运行失败，请检查 tessdata 语言包和 tsv 配置文件")]
    CliFailed,
    #[error("本地 OCR 超时，已终止识别进程")]
    TimedOut,
    #[error("Tesseract 未输出有效的带坐标 TSV 数据")]
    InvalidTsv,
    #[error(
        "未找到中文或英文语言包，请安装 chi_sim 和 eng 并运行 tesseract --list-langs"
    )]
    NoLanguages,
    #[error(
        "没有可用的离线 OCR 后端。请安装 Tesseract 并将其加入 PATH，安装 chi_sim 和 eng 语言包，或接入 OnnxOcrEngine 并通过 RETALK_OCR_MODEL_DIR 指定模型目录。检测结果：{0}"
    )]
    NoBackend(String),
}

#[async_trait]
pub trait OcrEngine: Send + Sync {
    fn name(&self) -> &str;

    /// Opt in to enlarging small desktop glyphs on standard-DPI screens.
    fn prefers_larger_text(&self) -> bool { false }

    /// Return physical pixel boxes relative to this frame. Implementations
    /// must not persist the image, upload it or log recognized text.
    async fn recognize(&self, image: &RgbaImage) -> Result<Vec<OcrBox>, OcrError>;
}

#[derive(Debug, Clone, Eq, PartialEq)]
pub struct OnnxModelPaths {
    pub detection: PathBuf,
    pub recognition: PathBuf,
    pub dictionary: PathBuf,
}

impl OnnxModelPaths {
    /// Check presence, not model validity. Loading is the runtime's job.
    pub fn inspect(dir: impl AsRef<Path>) -> Result<Self, OcrError> {
        let dir = dir.as_ref();
        let files = ["det.onnx", "rec.onnx", "ppocr_keys_v1.txt"];
        let missing: Vec<_> = files
            .iter()
            .copied()
            .filter(|file| {
                !dir.join(file).metadata().is_ok_and(|m| m.is_file() && m.len() > 0)
            })
            .collect();
        if !missing.is_empty() {
            return Err(OcrError::MissingModels {
                dir: dir.to_owned(),
                missing: missing.join(", "),
            });
        }
        Ok(Self {
            detection: dir.join(files[0]),
            recognition: dir.join(files[1]),
            dictionary: dir.join(files[2]),
        })
    }
}

/// Extension point for PP-OCR runtimes. A downstream implementation loads
/// det/rec/keys once and implements `OcrEngine` for repeated inference.
pub trait OnnxOcrEngine: OcrEngine + Sized + 'static {
    fn load(paths: &OnnxModelPaths) -> Result<Self, OcrError>;
}

type OnnxLoader = fn(&OnnxModelPaths) -> Result<Box<dyn OcrEngine>, OcrError>;

struct Frame(RgbaImage);

impl Drop for Frame {
    fn drop(&mut self) {
        self.0.as_mut().zeroize();
    }
}

pub struct LocalOcrManager {
    engine: Box<dyn OcrEngine>,
    diagnostics: Vec<String>,
}

impl LocalOcrManager {
    pub fn new(engine: impl OcrEngine + 'static) -> Self {
        Self {
            engine: Box::new(engine),
            diagnostics: Vec::new(),
        }
    }

    /// User override, installed application, development checkout, user data.
    pub fn model_directories() -> Vec<PathBuf> {
        let mut dirs = Vec::new();
        if let Some(path) = env::var_os("RETALK_OCR_MODEL_DIR").filter(|s| !s.is_empty())
        {
            dirs.push(PathBuf::from(path));
        }
        if let Ok(exe) = env::current_exe() {
            if let Some(dir) = exe.parent() {
                dirs.push(dir.join("assets/models"));
            }
        }
        dirs.push(PathBuf::from("assets/models"));
        if let Some(data) = dirs::data_local_dir() {
            dirs.push(data.join("retalk/models"));
        }
        dirs
    }

    /// Default build needs no ONNX library or bundled model. Check the model
    /// directories for diagnostics, then use the local Tesseract CLI.
    pub async fn detect() -> Result<Self, OcrError> {
        Self::discover(&Self::model_directories(), None).await
    }

    /// Prefer a supplied ONNX runtime and fall back to Tesseract when no model
    /// can be loaded. Pass `Self::model_directories()` for the default search.
    pub async fn detect_with_onnx<E: OnnxOcrEngine>(
        dirs: &[PathBuf],
    ) -> Result<Self, OcrError> {
        Self::discover(dirs, Some(|paths| Ok(Box::new(E::load(paths)?)))).await
    }

    async fn discover(
        dirs: &[PathBuf],
        load: Option<OnnxLoader>,
    ) -> Result<Self, OcrError> {
        let mut diagnostics = Vec::new();
        for dir in dirs {
            let paths = match OnnxModelPaths::inspect(dir) {
                Ok(paths) => paths,
                Err(err) => {
                    diagnostics.push(err.to_string());
                    continue;
                }
            };
            let Some(load) = load else {
                diagnostics.push(format!("{} 中有模型，当前构建未接入 ONNX 运行时", dir.display()));
                continue;
            };
            match load(&paths) {
                Ok(engine) => return Ok(Self { engine, diagnostics }),
                Err(err) => diagnostics.push(err.to_string()),
            }
        }
        let engine = TesseractEngine::detect()
            .await
            .map_err(|err| {
                diagnostics.push(err.to_string());
                OcrError::NoBackend(diagnostics.join("。"))
            })?;
        if !engine.languages().contains("chi_") {
            diagnostics.push("当前仅有英文识别能力，请安装 chi_sim 语言包以识别简体中文".into());
        }
        Ok(Self {
            engine: Box::new(engine),
            diagnostics,
        })
    }

    pub fn backend_name(&self) -> &str {
        self.engine.name()
    }

    pub fn diagnostics(&self) -> &[String] {
        &self.diagnostics
    }

    /// Consume and clear a frame at native resolution.
    pub fn recognize(
        &self,
        image: RgbaImage,
    ) -> impl Future<Output = Result<Vec<OcrBox>, OcrError>> + '_ {
        self.recognize_frame(image, 1.0, false)
    }

    /// Normalize desktop captures for OCR, returning physical coordinates.
    pub fn recognize_at_scale(
        &self,
        image: RgbaImage,
        scale_factor: f64,
    ) -> impl Future<Output = Result<Vec<OcrBox>, OcrError>> + '_ {
        // Small Chinese names can lose a character in sparse-text mode at 1×.
        // Don't enlarge already large frames or allocate a second 4K surface.
        let pixels = u64::from(image.width()) * u64::from(image.height());
        let enlarge = scale_factor == 1.0 && pixels <= 1920 * 1080
            && self.engine.prefers_larger_text();
        self.recognize_frame(image, scale_factor, enlarge)
    }

    fn recognize_frame(
        &self, image: RgbaImage, scale_factor: f64, enlarge: bool,
    ) -> impl Future<Output = Result<Vec<OcrBox>, OcrError>> + '_ {
        // Guard before constructing the future, even if it is never polled.
        let original = Frame(image);
        async move {
            let (w, h) = original.0.dimensions();
            if w == 0 || h == 0 {
                return Err(OcrError::EmptyImage);
            }
            if !scale_factor.is_finite() || scale_factor <= 0.0 {
                return Err(OcrError::InvalidScale);
            }
            if !enlarge && scale_factor <= 1.0 {
                return self.engine.recognize(&original.0).await;
            }
            let (zoom, filter) = if enlarge {
                (1.5, imageops::FilterType::Triangle)
            } else {
                (scale_factor.recip(), imageops::FilterType::Lanczos3)
            };
            let scaled = |px| (f64::from(px) * zoom).round().max(1.0) as u32;
            let (lw, lh) = (scaled(w), scaled(h));
            let resized = tokio::task::spawn_blocking(move || {
                Frame(imageops::resize(&original.0, lw, lh, filter))
            })
            .await
            .map_err(|_| OcrError::Resize)?;
            let mut boxes = self.engine.recognize(&resized.0).await?;
            // Use the actual rounded dimensions, including at fractional DPI.
            let physical = |p: i32, full: u32, sampled: u32| {
                (f64::from(p) * f64::from(full) / f64::from(sampled)).round() as i32
            };
            for b in &mut boxes {
                b.rect.x1 = physical(b.rect.x1, w, lw);
                b.rect.x2 = physical(b.rect.x2, w, lw);
                b.rect.y1 = physical(b.rect.y1, h, lh);
                b.rect.y2 = physical(b.rect.y2, h, lh);
            }
            Ok(boxes)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Rect;
    use tempfile::tempdir;

    struct TestOnnx;

    #[async_trait]
    impl OcrEngine for TestOnnx {
        fn name(&self) -> &str {
            "test-onnx"
        }

        async fn recognize(&self, image: &RgbaImage) -> Result<Vec<OcrBox>, OcrError> {
            assert_eq!(image.dimensions(), (32, 16));
            Ok(vec![OcrBox::new("会议", Rect::new(1, 1, 30, 15), 0.98)])
        }
    }

    impl OnnxOcrEngine for TestOnnx {
        fn load(paths: &OnnxModelPaths) -> Result<Self, OcrError> {
            assert!(paths.detection.ends_with("det.onnx"));
            assert!(paths.recognition.ends_with("rec.onnx"));
            assert!(paths.dictionary.ends_with("ppocr_keys_v1.txt"));
            Ok(Self)
        }
    }

    #[tokio::test]
    async fn model_loader_has_priority_and_preserves_diagnostics() {
        let tmp = tempdir().unwrap();
        let dir = tmp.path();
        std::fs::write(dir.join("rec.onnx"), []).unwrap();
        let error = OnnxModelPaths::inspect(dir).unwrap_err().to_string();
        assert!(error.contains("rec.onnx") && error.contains("det.onnx") && error.contains("ppocr_keys_v1.txt"));
        for file in ["rec.onnx", "det.onnx", "ppocr_keys_v1.txt"] {
            std::fs::write(dir.join(file), "fixture").unwrap();
        }
        let manager = LocalOcrManager::detect_with_onnx::<
            TestOnnx,
        >(&[dir.join("missing"), dir.to_owned()])
            .await
            .unwrap();
        assert_eq!(manager.backend_name(), "test-onnx");
        assert_eq!(manager.diagnostics().len(), 1);
        let boxes = manager.recognize(RgbaImage::new(32, 16)).await.unwrap();
        assert_eq!(boxes[0].text, "会议");
        assert_eq!(std::fs::read_dir(dir).unwrap().count(), 3);
    }

    #[tokio::test]
    async fn empty_frames_are_rejected_before_invoking_the_engine() {
        let manager = LocalOcrManager::new(TestOnnx);
        assert!(matches!(manager.recognize(RgbaImage::new(0, 20)).await, Err(OcrError::EmptyImage)));
    }

    #[tokio::test]
    async fn enlarges_standard_dpi_text_only_for_engines_that_request_it() {
        struct SmallText;
        #[async_trait]
        impl OcrEngine for SmallText {
            fn name(&self) -> &str { "small-text" }
            fn prefers_larger_text(&self) -> bool { true }
            async fn recognize(&self, image: &RgbaImage) -> Result<Vec<OcrBox>, OcrError> {
                assert_eq!(image.dimensions(), (30, 15));
                Ok(vec![OcrBox::new("张经理", Rect::new(3, 3, 27, 12), 0.9)])
            }
        }
        let manager = LocalOcrManager::new(SmallText);
        let enlarged = manager.recognize_at_scale(RgbaImage::new(20, 10), 1.0).await.unwrap();
        assert_eq!(enlarged[0].rect, Rect::new(2, 2, 18, 8));
        let native = manager.recognize(RgbaImage::new(30, 15)).await.unwrap();
        assert_eq!(native[0].rect, Rect::new(3, 3, 27, 12));
        let reduced = manager.recognize_at_scale(RgbaImage::new(45, 23), 1.5).await.unwrap();
        assert_eq!(reduced[0].rect, Rect::new(5, 5, 41, 18));
    }

    #[tokio::test]
    async fn restores_coordinates_after_high_dpi_inference() {
        let manager = LocalOcrManager::new(TestOnnx);
        let boxes = manager
            .recognize_at_scale(RgbaImage::new(64, 32), 2.0)
            .await
            .unwrap();
        assert_eq!(boxes[0].rect, Rect::new(2, 2, 60, 30));
        let boxes = manager
            .recognize_at_scale(RgbaImage::new(40, 20), 1.25)
            .await
            .unwrap();
        assert_eq!(boxes[0].rect, Rect::new(1, 1, 38, 19));
        let result = manager.recognize_at_scale(RgbaImage::new(32, 16), f64::NAN).await;
        assert!(matches!(result, Err(OcrError::InvalidScale)));
    }

    #[test]
    fn no_backend_message_is_actionable() {
        let message = OcrError::NoBackend("test".into()).to_string();
        assert!(message.contains("Tesseract"));
        assert!(message.contains("RETALK_OCR_MODEL_DIR"));
        assert!(message.contains("chi_sim"));
    }
}
