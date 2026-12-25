//! Local inference only. Fetch missing model assets before capturing a window.
//! Drop the captured pixels even if the caller never polls the future.

mod ppocr;
mod store;
pub use store::model_directory;

use crate::{OcrBox, Rect};
use async_trait::async_trait;
use image::RgbaImage;
use std::{
    future::Future,
    sync::{Arc, Mutex as StateMutex},
    time::{Duration, Instant},
};
use thiserror::Error;
use tokio::sync::Mutex;
use tokio_util::sync::CancellationToken;
use zeroize::Zeroize;

#[derive(Debug, Clone, Error, PartialEq, Eq)]
pub enum OcrError {
    #[error("截图尺寸为空，请检查活动窗口")]
    EmptyImage,
    #[error("无效的显示器缩放比例")]
    InvalidScale,
    #[cfg_attr(windows, error("无法加载 onnxruntime.dll，请完整解压安装包并安装 Microsoft Visual C++ x64 运行库"))]
    #[cfg_attr(not(windows), error("无法初始化 ONNX Runtime，PP-OCRv6 Small 暂不可用，请重新启动应用"))]
    Runtime,
    #[error("未找到完整的 PP-OCRv6 Small 模型，已禁止自动下载")]
    Offline,
    #[error("正在准备共享的 PP-OCRv6 Small 模型，请稍后重试")]
    Preparing,
    #[error("无法读写共享 OCR 模型目录，请检查用户目录权限和可用空间")]
    Storage,
    #[error("PP-OCRv6 Small 下载失败，请检查网络后重试")]
    Download,
    #[error("PP-OCRv6 Small 模型文件校验失败，请稍后重试")]
    Integrity,
    #[error("无法加载 PP-OCRv6 Small 模型或字典，请检查共享模型目录")]
    Model,
    #[error("本地 PP-OCRv6 Small 识别失败，请重试")]
    Inference,
    #[error("本地 OCR 已取消")]
    Cancelled,
    #[error("本地 OCR 超时，请缩小聊天窗口后重试")]
    TimedOut,
}

/// Injection point for tests and embedders. The desktop uses only PP-OCRv6 Small.
#[async_trait]
pub trait OcrEngine: Send + Sync {
    fn name(&self) -> &str;
    /// Return physical pixel boxes relative to this frame. Implementations
    /// must not persist the image, upload it or log recognized text.
    async fn recognize(&self, image: &RgbaImage) -> Result<Vec<OcrBox>, OcrError>;
}

struct Frame(RgbaImage);

impl Drop for Frame {
    fn drop(&mut self) {
        self.0.as_mut().zeroize();
    }
}

type Sessions = Arc<Mutex<ppocr::Models>>;

enum LoadState {
    Preparing,
    Ready(Sessions),
    Failed(OcrError, Instant),
}

struct Paddle(Arc<StateMutex<LoadState>>);

impl Paddle {
    fn ready(models: ppocr::Models) -> Self {
        let sessions = Arc::new(Mutex::new(models));
        Self(Arc::new(StateMutex::new(LoadState::Ready(sessions))))
    }

    fn prepare(&self) {
        let state = self.0.clone();
        // A first download must not delay hotkey registration, draft editing or exit.
        std::thread::spawn(move || {
            let result = store::Files::prepare().and_then(ppocr::Models::load);
            *state.lock().unwrap() = match result {
                Ok(models) => LoadState::Ready(Arc::new(Mutex::new(models))),
                Err(err) => LoadState::Failed(err, Instant::now()),
            };
        });
    }

    fn sessions(&self) -> Result<Sessions, OcrError> {
        let mut state = self.0.lock().map_err(|_| OcrError::Model)?;
        match &*state {
            LoadState::Ready(sessions) => Ok(sessions.clone()),
            LoadState::Preparing => Err(OcrError::Preparing),
            LoadState::Failed(err, when) if when.elapsed() < Duration::from_secs(60) => {
                Err(err.clone())
            }
            LoadState::Failed(..) => {
                *state = LoadState::Preparing;
                self.prepare();
                Err(OcrError::Preparing)
            }
        }
    }
}

enum Backend {
    Paddle(Paddle),
    Injected(Box<dyn OcrEngine>),
    Unavailable(OcrError),
}

pub struct LocalOcrManager(Backend);

impl LocalOcrManager {
    pub fn new(engine: impl OcrEngine + 'static) -> Self {
        Self(Backend::Injected(Box::new(engine)))
    }

    pub async fn detect() -> Result<Self, OcrError> {
        let models =
            tokio::task::spawn_blocking(|| store::Files::prepare().and_then(ppocr::Models::load))
                .await
                .map_err(|_| OcrError::Model)??;
        Ok(Self(Backend::Paddle(Paddle::ready(models))))
    }

    /// Keep draft polishing available and report the original OCR error on demand.
    pub async fn for_desktop() -> Self {
        let cached = tokio::task::spawn_blocking(|| {
            store::Files::available()?
                .map(ppocr::Models::load)
                .transpose()
        })
        .await;
        match cached {
            Ok(Ok(Some(models))) => Self(Backend::Paddle(Paddle::ready(models))),
            Ok(Ok(None)) => {
                let paddle = Paddle(Arc::new(StateMutex::new(LoadState::Preparing)));
                paddle.prepare();
                Self(Backend::Paddle(paddle))
            }
            Ok(Err(err)) => Self(Backend::Unavailable(err)),
            Err(_) => Self(Backend::Unavailable(OcrError::Model)),
        }
    }

    pub fn ensure_available(&self) -> Result<(), OcrError> {
        match &self.0 {
            Backend::Unavailable(err) => Err(err.clone()),
            Backend::Paddle(paddle) => paddle.sessions().map(|_| ()),
            Backend::Injected(_) => Ok(()),
        }
    }

    pub fn backend_name(&self) -> &str {
        match &self.0 {
            Backend::Paddle(_) => ppocr::NAME,
            Backend::Injected(engine) => engine.name(),
            Backend::Unavailable(_) => "不可用",
        }
    }

    pub fn recognize(
        &self,
        image: RgbaImage,
    ) -> impl Future<Output = Result<Vec<OcrBox>, OcrError>> + '_ {
        self.recognize_at_scale(image, 1.0)
    }

    pub fn recognize_at_scale(
        &self,
        image: RgbaImage,
        scale: f64,
    ) -> impl Future<Output = Result<Vec<OcrBox>, OcrError>> + '_ {
        let full = Rect::new(0, 0, image.width() as i32, image.height() as i32);
        self.recognize_chat(image, full, scale)
    }

    /// Detect on the chat panel, read lines at native DPI and return their
    /// coordinates in physical pixels relative to the original window.
    pub fn recognize_chat(
        &self,
        image: RgbaImage,
        bounds: Rect,
        scale: f64,
    ) -> impl Future<Output = Result<Vec<OcrBox>, OcrError>> + '_ {
        let frame = Frame(image);
        async move {
            if !scale.is_finite() || scale <= 0.0 {
                return Err(OcrError::InvalidScale);
            }
            let (w, h) = frame.0.dimensions();
            let panel = bounds
                .intersection(Rect::new(0, 0, w as i32, h as i32))
                .ok_or(OcrError::EmptyImage)?;
            match &self.0 {
                Backend::Unavailable(err) => Err(err.clone()),
                Backend::Injected(engine) => engine.recognize(&frame.0).await,
                Backend::Paddle(paddle) => {
                    let models = paddle.sessions()?;
                    let cancel = CancellationToken::new();
                    let _guard = cancel.clone().drop_guard();
                    tokio::time::timeout(Duration::from_secs(20), async move {
                        // Cancel queued requests before they enter the blocking pool.
                        let mut models = models.lock_owned().await;
                        tokio::task::spawn_blocking(move || models.read(&frame.0, panel, &cancel))
                            .await
                            .map_err(|_| OcrError::Inference)?
                    })
                    .await
                    .map_err(|_| OcrError::TimedOut)?
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn invalid_frames_are_rejected_before_inference() {
        let manager = LocalOcrManager(Backend::Unavailable(OcrError::Runtime));
        assert_eq!(
            manager.recognize(RgbaImage::new(0, 20)).await.unwrap_err(),
            OcrError::EmptyImage
        );
        let image = || RgbaImage::new(40, 20);
        let outside = Rect::new(40, 10, 50, 20);
        assert_eq!(
            manager
                .recognize_chat(image(), outside, 1.5)
                .await
                .unwrap_err(),
            OcrError::EmptyImage
        );
        assert_eq!(
            manager
                .recognize_at_scale(image(), f64::NAN)
                .await
                .unwrap_err(),
            OcrError::InvalidScale
        );
    }

    #[tokio::test]
    async fn initialization_failure_stays_visible_on_every_request() {
        for failure in [OcrError::Runtime, OcrError::Model] {
            let manager = LocalOcrManager(Backend::Unavailable(failure.clone()));
            assert_eq!(manager.ensure_available().unwrap_err(), failure);
            for _ in 0..2 {
                let result = manager.recognize(RgbaImage::new(32, 16)).await;
                assert_eq!(result.unwrap_err(), failure);
            }
        }
    }
}
