#![cfg(windows)]
//! Windows.Graphics.Capture (WGC) screen capture backend for Windows 10 1903+ / Windows 11.
//!
//! Uses `IGraphicsCaptureItemInterop::CreateForMonitor` + `Direct3D11CaptureFramePool::CreateFreeThreaded`,
//! the official GPU capture pipeline used by OBS, Discord, and Windows Snipping Tool.
//! Unlike GDI `BitBlt`, WGC never fails with `ERROR_ACCESS_DENIED` on DRM/protected windows;
//! unlike DXGI Desktop Duplication, WGC immediately delivers an initial frame even on a static desktop.

use std::ptr::slice_from_raw_parts;
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

use sight_core::RawFrame;
use windows::core::{factory, Interface};
use windows::Foundation::TypedEventHandler;
use windows::Graphics::Capture::{
    Direct3D11CaptureFramePool, GraphicsCaptureItem, GraphicsCaptureSession,
};
use windows::Graphics::DirectX::Direct3D11::IDirect3DDevice;
use windows::Graphics::DirectX::DirectXPixelFormat;
use windows::Win32::Graphics::Direct3D::{D3D_DRIVER_TYPE_HARDWARE, D3D_FEATURE_LEVEL_11_0};
use windows::Win32::Graphics::Direct3D11::{
    D3D11CreateDevice, ID3D11Device, ID3D11DeviceContext, ID3D11Texture2D, D3D11_CPU_ACCESS_READ,
    D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_MAPPED_SUBRESOURCE, D3D11_MAP_READ, D3D11_SDK_VERSION,
    D3D11_TEXTURE2D_DESC, D3D11_USAGE_STAGING,
};
use windows::Win32::Graphics::Dxgi::IDXGIDevice;
use windows::Win32::Graphics::Gdi::HMONITOR;
use windows::Win32::System::WinRT::Direct3D11::{
    CreateDirect3D11DeviceFromDXGIDevice, IDirect3DDxgiInterfaceAccess,
};
use windows::Win32::System::WinRT::Graphics::Capture::IGraphicsCaptureItemInterop;
use windows::Win32::System::WinRT::{RoInitialize, RO_INIT_MULTITHREADED};

use crate::CaptureError;

struct SharedFrameState {
    latest: Option<(u32, u32, Vec<u8>)>,
    last_err: Option<String>,
    frame_seq: u64,
}

pub struct WgcMonitorCapture {
    _item: GraphicsCaptureItem,
    _pool: Direct3D11CaptureFramePool,
    session: GraphicsCaptureSession,
    shared: Arc<(Mutex<SharedFrameState>, Condvar)>,
}

// All WinRT/D3D11 handles are kept alive for the session lifetime and only dropped under a Mutex.
unsafe impl Send for WgcMonitorCapture {}

impl Drop for WgcMonitorCapture {
    fn drop(&mut self) {
        let _ = self.session.Close();
    }
}

impl WgcMonitorCapture {
    pub fn open_monitor(hmonitor_raw: isize) -> Result<Self, CaptureError> {
        unsafe {
            // Safe to call repeatedly; returns S_FALSE or RPC_E_CHANGED_MODE if already initialized.
            let _ = RoInitialize(RO_INIT_MULTITHREADED);

            let feature_levels = [D3D_FEATURE_LEVEL_11_0];
            let mut device: Option<ID3D11Device> = None;
            let mut context: Option<ID3D11DeviceContext> = None;
            D3D11CreateDevice(
                None,
                D3D_DRIVER_TYPE_HARDWARE,
                windows::Win32::Foundation::HMODULE::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                Some(&feature_levels),
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                Some(&mut context),
            )
            .map_err(|e| CaptureError::CaptureFailed(format!("WGC D3D11CreateDevice: {e}")))?;

            let device = device.ok_or_else(|| {
                CaptureError::CaptureFailed("WGC D3D11CreateDevice returned null device".into())
            })?;
            let context = context.ok_or_else(|| {
                CaptureError::CaptureFailed("WGC D3D11CreateDevice returned null context".into())
            })?;

            let dxgi_device: IDXGIDevice = device
                .cast()
                .map_err(|e| CaptureError::CaptureFailed(format!("WGC cast IDXGIDevice: {e}")))?;
            let inspectable = CreateDirect3D11DeviceFromDXGIDevice(&dxgi_device).map_err(|e| {
                CaptureError::CaptureFailed(format!(
                    "WGC CreateDirect3D11DeviceFromDXGIDevice: {e}"
                ))
            })?;
            let d3d_device: IDirect3DDevice = inspectable.cast().map_err(|e| {
                CaptureError::CaptureFailed(format!("WGC cast IDirect3DDevice: {e}"))
            })?;

            let interop =
                factory::<GraphicsCaptureItem, IGraphicsCaptureItemInterop>().map_err(|e| {
                    CaptureError::CaptureFailed(format!("WGC IGraphicsCaptureItemInterop: {e}"))
                })?;
            let item: GraphicsCaptureItem = interop
                .CreateForMonitor(HMONITOR(hmonitor_raw as *mut _))
                .map_err(|e| CaptureError::CaptureFailed(format!("WGC CreateForMonitor: {e}")))?;

            let size = item
                .Size()
                .map_err(|e| CaptureError::CaptureFailed(format!("WGC item.Size: {e}")))?;
            if size.Width <= 0 || size.Height <= 0 {
                return Err(CaptureError::CaptureFailed(format!(
                    "WGC monitor reported invalid size {}x{}",
                    size.Width, size.Height
                )));
            }

            let pool = Direct3D11CaptureFramePool::CreateFreeThreaded(
                &d3d_device,
                DirectXPixelFormat::B8G8R8A8UIntNormalized,
                2,
                size,
            )
            .map_err(|e| CaptureError::CaptureFailed(format!("WGC CreateFreeThreaded: {e}")))?;

            let session = pool.CreateCaptureSession(&item).map_err(|e| {
                CaptureError::CaptureFailed(format!("WGC CreateCaptureSession: {e}"))
            })?;
            // Best-effort: hide capture border & cursor so OCR/vision stays clean.
            let _ = session.SetIsCursorCaptureEnabled(false);
            let _ = session.SetIsBorderRequired(false);

            let shared = Arc::new((
                Mutex::new(SharedFrameState {
                    latest: None,
                    last_err: None,
                    frame_seq: 0,
                }),
                Condvar::new(),
            ));

            let cb_shared = Arc::clone(&shared);
            let cb_device = device.clone();
            let cb_context = context.clone();
            let staging_slot: Mutex<Option<(u32, u32, ID3D11Texture2D)>> = Mutex::new(None);

            pool.FrameArrived(&TypedEventHandler::<Direct3D11CaptureFramePool, _>::new(
                move |pool_opt, _| {
                    let Some(pool_ref) = pool_opt.as_ref() else {
                        return Ok(());
                    };
                    let Ok(frame) = pool_ref.TryGetNextFrame() else {
                        return Ok(());
                    };
                    let res = copy_wgc_frame(&cb_device, &cb_context, &staging_slot, &frame);
                    let _ = frame.Close();
                    let (lock, cv) = &*cb_shared;
                    if let Ok(mut guard) = lock.lock() {
                        match res {
                            Ok((w, h, rgba)) => {
                                guard.latest = Some((w, h, rgba));
                                guard.last_err = None;
                                guard.frame_seq = guard.frame_seq.wrapping_add(1);
                            }
                            Err(msg) => {
                                guard.last_err = Some(msg);
                            }
                        }
                        cv.notify_all();
                    }
                    Ok(())
                },
            ))
            .map_err(|e| CaptureError::CaptureFailed(format!("WGC FrameArrived: {e}")))?;

            session
                .StartCapture()
                .map_err(|e| CaptureError::CaptureFailed(format!("WGC StartCapture: {e}")))?;

            Ok(Self {
                _item: item,
                _pool: pool,
                session,
                shared,
            })
        }
    }

    pub fn capture(&self, timestamp_ms: u64) -> Result<RawFrame, CaptureError> {
        let (lock, cv) = &*self.shared;
        let mut guard = lock
            .lock()
            .map_err(|_| CaptureError::CaptureFailed("WGC frame lock poisoned".into()))?;

        if guard.latest.is_none() {
            let (new_guard, _) = cv
                .wait_timeout_while(guard, Duration::from_millis(1500), |st| {
                    st.latest.is_none() && st.last_err.is_none()
                })
                .map_err(|_| CaptureError::CaptureFailed("WGC frame condvar poisoned".into()))?;
            guard = new_guard;
        }

        if let Some((w, h, ref rgba)) = guard.latest {
            return RawFrame::new(w, h, rgba.clone(), timestamp_ms)
                .map_err(CaptureError::InvalidFrame);
        }
        if let Some(ref err) = guard.last_err {
            return Err(CaptureError::CaptureFailed(format!(
                "WGC frame error: {err}"
            )));
        }
        Err(CaptureError::CaptureFailed(
            "WGC timed out waiting for first frame (1500ms)".into(),
        ))
    }
}

fn copy_wgc_frame(
    device: &ID3D11Device,
    context: &ID3D11DeviceContext,
    staging_slot: &Mutex<Option<(u32, u32, ID3D11Texture2D)>>,
    frame: &windows::Graphics::Capture::Direct3D11CaptureFrame,
) -> Result<(u32, u32, Vec<u8>), String> {
    unsafe {
        let surface = frame.Surface().map_err(|e| format!("Surface: {e}"))?;
        let access: IDirect3DDxgiInterfaceAccess = surface
            .cast()
            .map_err(|e| format!("cast IDirect3DDxgiInterfaceAccess: {e}"))?;
        let tex: ID3D11Texture2D = access
            .GetInterface()
            .map_err(|e| format!("GetInterface ID3D11Texture2D: {e}"))?;

        let mut desc = D3D11_TEXTURE2D_DESC::default();
        tex.GetDesc(&mut desc);
        let w = desc.Width;
        let h = desc.Height;
        if w == 0 || h == 0 {
            return Err("WGC texture has zero dimensions".into());
        }

        let mut slot = staging_slot
            .lock()
            .map_err(|_| "staging lock poisoned".to_string())?;
        let need_new = match slot.as_ref() {
            Some((sw, sh, _)) => *sw != w || *sh != h,
            None => true,
        };
        if need_new {
            let mut staging_desc = desc;
            staging_desc.Usage = D3D11_USAGE_STAGING;
            staging_desc.BindFlags = 0;
            staging_desc.CPUAccessFlags = D3D11_CPU_ACCESS_READ.0 as u32;
            staging_desc.MiscFlags = 0;
            let mut staging_tex: Option<ID3D11Texture2D> = None;
            device
                .CreateTexture2D(&staging_desc, None, Some(&mut staging_tex))
                .map_err(|e| format!("CreateTexture2D staging: {e}"))?;
            let staging_tex =
                staging_tex.ok_or_else(|| "CreateTexture2D returned null".to_string())?;
            *slot = Some((w, h, staging_tex));
        }

        let (_, _, staging) = slot.as_ref().ok_or_else(|| "missing staging".to_string())?;
        context.CopyResource(staging, &tex);

        let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
        context
            .Map(staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped))
            .map_err(|e| format!("Map staging: {e}"))?;

        let w_us = w as usize;
        let h_us = h as usize;
        let row_pitch = mapped.RowPitch as usize;
        let mut rgba = vec![0u8; w_us * h_us * 4];
        let src_base = mapped.pData as *const u8;
        for y in 0..h_us {
            let src_row = &*slice_from_raw_parts(src_base.add(y * row_pitch), w_us * 4);
            let dst_row = &mut rgba[y * w_us * 4..(y + 1) * w_us * 4];
            for x in 0..w_us {
                let i = x * 4;
                dst_row[i] = src_row[i + 2];
                dst_row[i + 1] = src_row[i + 1];
                dst_row[i + 2] = src_row[i];
                dst_row[i + 3] = 255;
            }
        }
        context.Unmap(staging, 0);
        Ok((w, h, rgba))
    }
}
