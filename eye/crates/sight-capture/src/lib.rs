mod camera;
mod codec;
#[cfg(windows)]
mod dxgi;
mod push;
#[cfg(windows)]
mod wgc;
#[cfg(windows)]
mod win32;

use std::fmt;
#[cfg(windows)]
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use sight_core::{CoreError, RawFrame};

pub use codec::{decode_encoded_frame, encode_frame_jpeg, encode_frame_png};
pub use push::PushSource;

#[derive(Debug)]
pub enum CaptureError {
    NotFound(String),
    NoFrameYet,
    UnsupportedOperation(String),
    UnsupportedPlatform(String),
    DecodeFailed(String),
    EncodeFailed(String),
    CaptureFailed(String),
    InvalidArgument(String),
    InvalidFrame(CoreError),
}

impl fmt::Display for CaptureError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotFound(msg) => write!(f, "capture source not found: {msg}"),
            Self::NoFrameYet => write!(f, "no frame has been pushed to this source yet"),
            Self::UnsupportedOperation(msg) => write!(f, "unsupported capture operation: {msg}"),
            Self::UnsupportedPlatform(msg) => write!(f, "unsupported platform: {msg}"),
            Self::DecodeFailed(msg) => write!(f, "frame decode failed: {msg}"),
            Self::EncodeFailed(msg) => write!(f, "frame encode failed: {msg}"),
            Self::CaptureFailed(msg) => write!(f, "frame capture failed: {msg}"),
            Self::InvalidArgument(msg) => write!(f, "invalid capture argument: {msg}"),
            Self::InvalidFrame(err) => write!(f, "invalid frame: {err}"),
        }
    }
}

impl std::error::Error for CaptureError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::InvalidFrame(err) => Some(err),
            _ => None,
        }
    }
}

impl From<CoreError> for CaptureError {
    fn from(value: CoreError) -> Self {
        Self::InvalidFrame(value)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SourceKind {
    Screen,
    Window,
    Camera,
    Push,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SourceDescriptor {
    pub id: String,
    pub kind: SourceKind,
    pub name: String,
    pub width: Option<u32>,
    pub height: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "mode", rename_all = "snake_case")]
pub enum CaptureConfig {
    Screen {
        #[serde(default)]
        monitor_id: Option<String>,
    },
    Window {
        target: String,
    },
    Camera {
        device_index: usize,
        #[serde(default)]
        width: Option<u32>,
        #[serde(default)]
        height: Option<u32>,
    },
    Push,
}

pub trait FrameSource: Send + Sync {
    fn kind(&self) -> SourceKind;
    fn description(&self) -> SourceDescriptor;
    fn capture_frame(&self) -> Result<RawFrame, CaptureError>;

    /// Decodes and stores a pushed frame. Returns the stored frame itself (shared, not a copy),
    /// so the caller can keep it without doubling memory.
    fn push_encoded_frame(
        &self,
        _bytes: &[u8],
        _timestamp_ms: u64,
    ) -> Result<std::sync::Arc<RawFrame>, CaptureError> {
        Err(CaptureError::UnsupportedOperation(
            "push_encoded_frame is only supported on push sources".to_string(),
        ))
    }

    fn push_raw_frame(&self, _frame: RawFrame) -> Result<(), CaptureError> {
        Err(CaptureError::UnsupportedOperation(
            "push_raw_frame is only supported on push sources".to_string(),
        ))
    }
}

/// Enumerate all available capture sources on this host (screens, windows, cameras, and built-in push).
pub fn list_available_sources() -> Vec<SourceDescriptor> {
    let mut sources = Vec::new();

    #[cfg(windows)]
    {
        sources.extend(win32::list_monitors());
        sources.extend(win32::list_windows());
    }

    sources.extend(camera::list_cameras());
    sources.push(PushSource::descriptor_template());
    sources
}

/// Open a visual-only capture source from the requested configuration.
pub fn open_source(config: CaptureConfig) -> Result<Box<dyn FrameSource>, CaptureError> {
    match config {
        CaptureConfig::Push => Ok(Box::new(PushSource::new())),
        CaptureConfig::Screen { monitor_id } => {
            #[cfg(windows)]
            {
                win32::open_screen(monitor_id)
            }
            #[cfg(not(windows))]
            {
                let _ = monitor_id;
                Err(CaptureError::UnsupportedPlatform(
                    "screen capture is currently implemented for Windows".to_string(),
                ))
            }
        }
        CaptureConfig::Window { target } => {
            #[cfg(windows)]
            {
                win32::open_window(target)
            }
            #[cfg(not(windows))]
            {
                let _ = target;
                Err(CaptureError::UnsupportedPlatform(
                    "window capture is currently implemented for Windows".to_string(),
                ))
            }
        }
        CaptureConfig::Camera {
            device_index,
            width,
            height,
        } => camera::open_camera(device_index, width, height),
    }
}

#[cfg(windows)]
pub(crate) fn now_timestamp_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_gradient_frame(width: u32, height: u32, timestamp_ms: u64) -> RawFrame {
        let mut rgba = Vec::with_capacity((width as usize) * (height as usize) * 4);
        for y in 0..height {
            for x in 0..width {
                let r = ((x * 255) / width.max(1)) as u8;
                let g = ((y * 255) / height.max(1)) as u8;
                let b = ((x + y) % 256) as u8;
                rgba.extend_from_slice(&[r, g, b, 255]);
            }
        }
        RawFrame::new(width, height, rgba, timestamp_ms).expect("valid gradient frame")
    }

    #[test]
    fn png_round_trip_is_lossless() {
        let original = sample_gradient_frame(32, 24, 1_700_000_042);
        let png = encode_frame_png(&original).expect("png encode");
        assert!(png.starts_with(&[137, 80, 78, 71, 13, 10, 26, 10]));

        let decoded = decode_encoded_frame(&png, 1_700_000_042).expect("png decode");
        assert_eq!(decoded, original);
    }

    #[test]
    fn jpeg_round_trip_preserves_dimensions_and_color_closely() {
        let original = RawFrame::solid(40, 30, [48, 160, 210, 255], 999);
        let jpeg = encode_frame_jpeg(&original, 92).expect("jpeg encode");
        assert!(jpeg.starts_with(&[0xFF, 0xD8, 0xFF]));

        let decoded = decode_encoded_frame(&jpeg, 999).expect("jpeg decode");
        assert_eq!(decoded.width, 40);
        assert_eq!(decoded.height, 30);
        assert_eq!(decoded.timestamp_ms, 999);
        let center = decoded.as_view().rgba_at(20, 15);
        assert!((center[0] as i16 - 48).abs() <= 6);
        assert!((center[1] as i16 - 160).abs() <= 6);
        assert!((center[2] as i16 - 210).abs() <= 6);
        assert_eq!(center[3], 255);
    }

    #[test]
    fn decode_rejects_empty_and_corrupt_bytes() {
        assert!(matches!(
            decode_encoded_frame(&[], 0),
            Err(CaptureError::DecodeFailed(_))
        ));
        assert!(matches!(
            decode_encoded_frame(b"not an image", 0),
            Err(CaptureError::DecodeFailed(_))
        ));
    }

    #[test]
    fn push_source_lifecycle_raw_and_encoded() {
        let source = open_source(CaptureConfig::Push).expect("open push source");
        assert_eq!(source.kind(), SourceKind::Push);
        assert_eq!(source.description().kind, SourceKind::Push);
        assert!(matches!(
            source.capture_frame(),
            Err(CaptureError::NoFrameYet)
        ));

        let raw = sample_gradient_frame(16, 12, 100);
        source.push_raw_frame(raw.clone()).expect("push raw");
        assert_eq!(source.capture_frame().expect("capture raw"), raw);
        assert_eq!(source.description().width, Some(16));
        assert_eq!(source.description().height, Some(12));

        let next = RawFrame::solid(20, 10, [255, 0, 128, 255], 200);
        let png = encode_frame_png(&next).expect("encode next");
        let pushed = source
            .push_encoded_frame(&png, 200)
            .expect("push encoded");
        assert_eq!(*pushed, next);
        assert_eq!(source.capture_frame().expect("capture next"), next);
    }

    #[test]
    fn list_available_sources_always_contains_push() {
        let sources = list_available_sources();
        assert!(sources.iter().any(|s| s.kind == SourceKind::Push));
    }

    #[test]
    fn capture_config_serde_tagged_mode() {
        let push_json = serde_json::to_string(&CaptureConfig::Push).expect("serialize push");
        assert_eq!(push_json, r#"{"mode":"push"}"#);

        let screen: CaptureConfig =
            serde_json::from_str(r#"{"mode":"screen","monitor_id":null}"#).expect("parse screen");
        assert_eq!(screen, CaptureConfig::Screen { monitor_id: None });

        let window: CaptureConfig =
            serde_json::from_str(r#"{"mode":"window","target":"Notepad"}"#).expect("parse window");
        assert_eq!(
            window,
            CaptureConfig::Window {
                target: "Notepad".to_string()
            }
        );

        let camera: CaptureConfig = serde_json::from_str(
            r#"{"mode":"camera","device_index":0,"width":1280,"height":720}"#,
        )
        .expect("parse camera");
        assert_eq!(
            camera,
            CaptureConfig::Camera {
                device_index: 0,
                width: Some(1280),
                height: Some(720)
            }
        );
    }
}
