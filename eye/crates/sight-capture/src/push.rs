use std::sync::{Arc, RwLock};

use sight_core::{RawFrame, RawFrameView};

use crate::{decode_encoded_frame, CaptureError, FrameSource, SourceDescriptor, SourceKind};

/// Thread-safe manual/HTTP frame push source.
pub struct PushSource {
    latest: RwLock<Option<Arc<RawFrame>>>,
}

impl PushSource {
    pub fn new() -> Self {
        Self {
            latest: RwLock::new(None),
        }
    }

    pub fn descriptor_template() -> SourceDescriptor {
        SourceDescriptor {
            id: "push:default".to_string(),
            kind: SourceKind::Push,
            name: "Push Frame Stream (Manual / HTTP Upload)".to_string(),
            width: None,
            height: None,
        }
    }
}

impl Default for PushSource {
    fn default() -> Self {
        Self::new()
    }
}

impl FrameSource for PushSource {
    fn kind(&self) -> SourceKind {
        SourceKind::Push
    }

    fn description(&self) -> SourceDescriptor {
        let mut desc = Self::descriptor_template();
        if let Ok(guard) = self.latest.read() {
            if let Some(frame) = guard.as_ref() {
                desc.width = Some(frame.width);
                desc.height = Some(frame.height);
            }
        }
        desc
    }

    fn capture_frame(&self) -> Result<RawFrame, CaptureError> {
        let guard = self
            .latest
            .read()
            .map_err(|_| CaptureError::CaptureFailed("push frame lock poisoned".to_string()))?;
        guard
            .as_deref()
            .cloned()
            .ok_or(CaptureError::NoFrameYet)
    }

    fn push_encoded_frame(
        &self,
        bytes: &[u8],
        timestamp_ms: u64,
    ) -> Result<Arc<RawFrame>, CaptureError> {
        let frame = Arc::new(decode_encoded_frame(bytes, timestamp_ms)?);
        self.store(Arc::clone(&frame))?;
        Ok(frame)
    }

    fn push_raw_frame(&self, frame: RawFrame) -> Result<(), CaptureError> {
        self.store(Arc::new(frame))
    }
}

impl PushSource {
    fn store(&self, frame: Arc<RawFrame>) -> Result<(), CaptureError> {
        let _ = RawFrameView::new(frame.width, frame.height, &frame.rgba)?;
        let mut guard = self
            .latest
            .write()
            .map_err(|_| CaptureError::CaptureFailed("push frame lock poisoned".to_string()))?;
        *guard = Some(frame);
        Ok(())
    }
}
