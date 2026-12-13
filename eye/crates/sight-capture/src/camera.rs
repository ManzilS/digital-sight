use crate::{CaptureError, FrameSource, SourceDescriptor};

#[cfg(windows)]
mod platform {
    use std::sync::mpsc::{self, Receiver, Sender};
    use std::sync::Mutex;
    use std::thread::{self, JoinHandle};

    use nokhwa::pixel_format::RgbFormat;
    use nokhwa::utils::{
        ApiBackend, CameraIndex, RequestedFormat, RequestedFormatType, Resolution,
    };
    use nokhwa::{query, Camera};
    use sight_core::RawFrame;

    use crate::{now_timestamp_ms, CaptureError, FrameSource, SourceDescriptor, SourceKind};

    pub fn list_cameras() -> Vec<SourceDescriptor> {
        let Ok(devices) = query(ApiBackend::Auto) else {
            return Vec::new();
        };

        devices
            .into_iter()
            .enumerate()
            .map(|(fallback_idx, info)| {
                let idx_label = match info.index() {
                    CameraIndex::Index(n) => n.to_string(),
                    CameraIndex::String(s) => s.clone(),
                };
                let name = info.human_name();
                SourceDescriptor {
                    id: format!("camera:{idx_label}"),
                    kind: SourceKind::Camera,
                    name: if name.trim().is_empty() {
                        format!("Camera {fallback_idx}")
                    } else {
                        name
                    },
                    width: None,
                    height: None,
                }
            })
            .collect()
    }

    enum CameraCmd {
        Capture,
        Shutdown,
    }

    struct CameraWorker {
        tx: Sender<CameraCmd>,
        rx: Receiver<Result<RawFrame, CaptureError>>,
        join: Option<JoinHandle<()>>,
    }

    impl Drop for CameraWorker {
        fn drop(&mut self) {
            let _ = self.tx.send(CameraCmd::Shutdown);
            if let Some(handle) = self.join.take() {
                let _ = handle.join();
            }
        }
    }

    pub struct CameraSource {
        descriptor: SourceDescriptor,
        worker: Mutex<CameraWorker>,
    }

    pub fn open_camera(
        device_index: usize,
        width: Option<u32>,
        height: Option<u32>,
    ) -> Result<Box<dyn FrameSource>, CaptureError> {
        let index_u32 = u32::try_from(device_index).map_err(|_| {
            CaptureError::InvalidArgument(format!(
                "camera device_index {device_index} out of range"
            ))
        })?;

        let cameras = query(ApiBackend::Auto).map_err(|err| {
            CaptureError::CaptureFailed(format!("failed to query cameras: {err}"))
        })?;
        if cameras.is_empty() {
            return Err(CaptureError::NotFound(
                "no camera devices are attached".to_string(),
            ));
        }

        let matched = cameras.get(device_index).ok_or_else(|| {
            CaptureError::NotFound(format!(
                "camera device index {device_index} not found ({} camera(s) available)",
                cameras.len()
            ))
        })?;

        let camera_index = matched.index().clone();
        let camera_name = {
            let human = matched.human_name();
            if human.trim().is_empty() {
                format!("Camera {index_u32}")
            } else {
                human
            }
        };

        let (init_tx, init_rx) = mpsc::channel::<Result<(u32, u32), CaptureError>>();
        let (cmd_tx, cmd_rx) = mpsc::channel::<CameraCmd>();
        let (frame_tx, frame_rx) = mpsc::channel::<Result<RawFrame, CaptureError>>();

        let join = thread::Builder::new()
            .name(format!("sight-camera-{index_u32}"))
            .spawn(move || {
                let requested = match (width, height) {
                    (Some(w), Some(h)) if w > 0 && h > 0 => RequestedFormat::new::<RgbFormat>(
                        RequestedFormatType::HighestResolution(Resolution::new(w, h)),
                    ),
                    _ => RequestedFormat::new::<RgbFormat>(
                        RequestedFormatType::AbsoluteHighestFrameRate,
                    ),
                };

                let mut camera = match Camera::new(camera_index, requested) {
                    Ok(cam) => cam,
                    Err(err) => {
                        let _ = init_tx.send(Err(CaptureError::CaptureFailed(format!(
                            "failed to open camera {index_u32}: {err}"
                        ))));
                        return;
                    }
                };

                if let Err(err) = camera.open_stream() {
                    let _ = init_tx.send(Err(CaptureError::CaptureFailed(format!(
                        "failed to start camera stream {index_u32}: {err}"
                    ))));
                    return;
                }

                let res = camera.resolution();
                let _ = init_tx.send(Ok((res.width_x, res.height_y)));

                while let Ok(cmd) = cmd_rx.recv() {
                    match cmd {
                        CameraCmd::Shutdown => break,
                        CameraCmd::Capture => {
                            let result = capture_once(&mut camera);
                            if frame_tx.send(result).is_err() {
                                break;
                            }
                        }
                    }
                }

                let _ = camera.stop_stream();
            })
            .map_err(|err| {
                CaptureError::CaptureFailed(format!("failed to spawn camera thread: {err}"))
            })?;

        let (resolved_w, resolved_h) = match init_rx.recv() {
            Ok(Ok(dims)) => dims,
            Ok(Err(err)) => {
                let _ = join.join();
                return Err(err);
            }
            Err(_) => {
                let _ = join.join();
                return Err(CaptureError::CaptureFailed(
                    "camera worker exited during initialization".to_string(),
                ));
            }
        };

        let descriptor = SourceDescriptor {
            id: format!("camera:{device_index}"),
            kind: SourceKind::Camera,
            name: camera_name,
            width: if resolved_w > 0 {
                Some(resolved_w)
            } else {
                width
            },
            height: if resolved_h > 0 {
                Some(resolved_h)
            } else {
                height
            },
        };

        Ok(Box::new(CameraSource {
            descriptor,
            worker: Mutex::new(CameraWorker {
                tx: cmd_tx,
                rx: frame_rx,
                join: Some(join),
            }),
        }))
    }

    fn capture_once(camera: &mut Camera) -> Result<RawFrame, CaptureError> {
        let buffer = camera.frame().map_err(|err| {
            CaptureError::CaptureFailed(format!("camera frame read failed: {err}"))
        })?;
        let decoded = buffer.decode_image::<RgbFormat>().map_err(|err| {
            CaptureError::DecodeFailed(format!("camera frame decode failed: {err}"))
        })?;
        let w = decoded.width();
        let h = decoded.height();
        let rgb = decoded.into_raw();
        let mut rgba = Vec::with_capacity((w as usize) * (h as usize) * 4);
        for px in rgb.as_chunks::<3>().0 {
            rgba.push(px[0]);
            rgba.push(px[1]);
            rgba.push(px[2]);
            rgba.push(255);
        }
        RawFrame::new(w, h, rgba, now_timestamp_ms()).map_err(CaptureError::from)
    }

    impl FrameSource for CameraSource {
        fn kind(&self) -> SourceKind {
            SourceKind::Camera
        }

        fn description(&self) -> SourceDescriptor {
            self.descriptor.clone()
        }

        fn capture_frame(&self) -> Result<RawFrame, CaptureError> {
            let worker = self.worker.lock().map_err(|_| {
                CaptureError::CaptureFailed("camera worker lock poisoned".to_string())
            })?;
            worker.tx.send(CameraCmd::Capture).map_err(|_| {
                CaptureError::CaptureFailed("camera worker thread is no longer running".to_string())
            })?;
            worker.rx.recv().map_err(|_| {
                CaptureError::CaptureFailed(
                    "camera worker disconnected before sending frame".to_string(),
                )
            })?
        }
    }
}

#[cfg(not(windows))]
mod platform {
    use crate::{CaptureError, FrameSource, SourceDescriptor};

    pub fn list_cameras() -> Vec<SourceDescriptor> {
        Vec::new()
    }

    pub fn open_camera(
        _device_index: usize,
        _width: Option<u32>,
        _height: Option<u32>,
    ) -> Result<Box<dyn FrameSource>, CaptureError> {
        Err(CaptureError::UnsupportedPlatform(
            "camera capture is currently enabled on Windows (MSMF) builds".to_string(),
        ))
    }
}

pub fn list_cameras() -> Vec<SourceDescriptor> {
    platform::list_cameras()
}

pub fn open_camera(
    device_index: usize,
    width: Option<u32>,
    height: Option<u32>,
) -> Result<Box<dyn FrameSource>, CaptureError> {
    platform::open_camera(device_index, width, height)
}
