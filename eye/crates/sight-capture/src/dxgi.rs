#![cfg(windows)]
//! DXGI Desktop Duplication (`IDXGIOutputDuplication`) screen capture for Windows.
//!
//! Captures GPU-composited desktops cleanly on multi-monitor setups where GDI `BitBlt`
//! can fail with `ERROR_ACCESS_DENIED` (Win32 error 5).

use std::ptr::slice_from_raw_parts;

use sight_core::RawFrame;
use windows::core::Interface;
use windows::Win32::Graphics::Direct3D::{D3D_DRIVER_TYPE_UNKNOWN, D3D_FEATURE_LEVEL_11_0};
use windows::Win32::Graphics::Direct3D11::{
    D3D11CreateDevice, ID3D11Device, ID3D11DeviceContext, ID3D11Texture2D, D3D11_CPU_ACCESS_READ,
    D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_MAPPED_SUBRESOURCE, D3D11_MAP_READ, D3D11_SDK_VERSION,
    D3D11_TEXTURE2D_DESC, D3D11_USAGE_STAGING,
};
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory1, IDXGIAdapter1, IDXGIFactory1, IDXGIOutput1, IDXGIOutputDuplication,
    DXGI_ERROR_NOT_FOUND, DXGI_ERROR_WAIT_TIMEOUT, DXGI_OUTDUPL_FRAME_INFO,
};

use crate::CaptureError;

pub struct DxgiDuplicator {
    device: ID3D11Device,
    context: ID3D11DeviceContext,
    duplication: IDXGIOutputDuplication,
    staging: Option<ID3D11Texture2D>,
    width: u32,
    height: u32,
    last_rgba: Option<Vec<u8>>,
}

// D3D11 / DXGI COM pointers are used exclusively under a `Mutex` in `Win32ScreenSource`.
unsafe impl Send for DxgiDuplicator {}

impl DxgiDuplicator {
    pub fn open(device_name: &str) -> Result<Self, CaptureError> {
        unsafe {
            let factory: IDXGIFactory1 = CreateDXGIFactory1()
                .map_err(|e| CaptureError::CaptureFailed(format!("CreateDXGIFactory1: {e}")))?;

            let mut chosen: Option<(IDXGIAdapter1, IDXGIOutput1)> = None;
            let mut fallback: Option<(IDXGIAdapter1, IDXGIOutput1)> = None;

            let mut adapter_idx = 0u32;
            loop {
                let adapter = match factory.EnumAdapters1(adapter_idx) {
                    Ok(a) => a,
                    Err(e) if e.code() == DXGI_ERROR_NOT_FOUND => break,
                    Err(e) => {
                        return Err(CaptureError::CaptureFailed(format!(
                            "EnumAdapters1({adapter_idx}): {e}"
                        )));
                    }
                };
                adapter_idx += 1;

                let mut output_idx = 0u32;
                loop {
                    let output = match adapter.EnumOutputs(output_idx) {
                        Ok(o) => o,
                        Err(e) if e.code() == DXGI_ERROR_NOT_FOUND => break,
                        Err(_) => break,
                    };
                    output_idx += 1;

                    let Ok(desc) = output.GetDesc() else {
                        continue;
                    };
                    let end = desc
                        .DeviceName
                        .iter()
                        .position(|&c| c == 0)
                        .unwrap_or(desc.DeviceName.len());
                    let name = String::from_utf16_lossy(&desc.DeviceName[..end]);
                    let Ok(output1) = output.cast::<IDXGIOutput1>() else {
                        continue;
                    };

                    if fallback.is_none() {
                        fallback = Some((adapter.clone(), output1.clone()));
                    }
                    if name.eq_ignore_ascii_case(device_name) {
                        chosen = Some((adapter.clone(), output1));
                        break;
                    }
                }
                if chosen.is_some() {
                    break;
                }
            }

            let (adapter, output1) = chosen.or(fallback).ok_or_else(|| {
                CaptureError::NotFound(format!("DXGI output for '{device_name}' not found"))
            })?;

            let feature_levels = [D3D_FEATURE_LEVEL_11_0];
            let mut device: Option<ID3D11Device> = None;
            let mut context: Option<ID3D11DeviceContext> = None;
            D3D11CreateDevice(
                &adapter,
                D3D_DRIVER_TYPE_UNKNOWN,
                windows::Win32::Foundation::HMODULE::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                Some(&feature_levels),
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                Some(&mut context),
            )
            .map_err(|e| CaptureError::CaptureFailed(format!("D3D11CreateDevice: {e}")))?;

            let device = device.ok_or_else(|| {
                CaptureError::CaptureFailed("D3D11CreateDevice returned null device".into())
            })?;
            let context = context.ok_or_else(|| {
                CaptureError::CaptureFailed("D3D11CreateDevice returned null context".into())
            })?;

            let duplication = output1
                .DuplicateOutput(&device)
                .map_err(|e| CaptureError::CaptureFailed(format!("DuplicateOutput: {e}")))?;

            Ok(Self {
                device,
                context,
                duplication,
                staging: None,
                width: 0,
                height: 0,
                last_rgba: None,
            })
        }
    }

    pub fn capture(&mut self, timestamp_ms: u64) -> Result<RawFrame, CaptureError> {
        unsafe {
            let mut frame_info = DXGI_OUTDUPL_FRAME_INFO::default();
            let mut resource = None;
            let timeout_ms = if self.last_rgba.is_some() { 50 } else { 250 };
            match self
                .duplication
                .AcquireNextFrame(timeout_ms, &mut frame_info, &mut resource)
            {
                Ok(()) => {}
                Err(e) if e.code() == DXGI_ERROR_WAIT_TIMEOUT => {
                    if let Some(cached) = &self.last_rgba {
                        return RawFrame::new(
                            self.width,
                            self.height,
                            cached.clone(),
                            timestamp_ms,
                        )
                        .map_err(CaptureError::InvalidFrame);
                    }
                    return Err(CaptureError::CaptureFailed(
                        "DXGI AcquireNextFrame timed out before first frame".into(),
                    ));
                }
                Err(e) => {
                    return Err(CaptureError::CaptureFailed(format!(
                        "DXGI AcquireNextFrame: {e}"
                    )));
                }
            }

            let res_result = (|| -> Result<RawFrame, CaptureError> {
                let res = resource.ok_or_else(|| {
                    CaptureError::CaptureFailed(
                        "DXGI AcquireNextFrame returned null resource".into(),
                    )
                })?;
                let tex: ID3D11Texture2D = res.cast().map_err(|e| {
                    CaptureError::CaptureFailed(format!("cast desktop resource to texture: {e}"))
                })?;
                let mut desc = D3D11_TEXTURE2D_DESC::default();
                tex.GetDesc(&mut desc);

                if self.staging.is_none() || self.width != desc.Width || self.height != desc.Height
                {
                    let mut staging_desc = desc;
                    staging_desc.Usage = D3D11_USAGE_STAGING;
                    staging_desc.BindFlags = 0;
                    staging_desc.CPUAccessFlags = D3D11_CPU_ACCESS_READ.0 as u32;
                    staging_desc.MiscFlags = 0;
                    let mut staging_tex: Option<ID3D11Texture2D> = None;
                    self.device
                        .CreateTexture2D(&staging_desc, None, Some(&mut staging_tex))
                        .map_err(|e| {
                            CaptureError::CaptureFailed(format!("CreateTexture2D staging: {e}"))
                        })?;
                    self.staging = staging_tex;
                    self.width = desc.Width;
                    self.height = desc.Height;
                }

                let staging = self.staging.as_ref().ok_or_else(|| {
                    CaptureError::CaptureFailed("missing DXGI staging texture".into())
                })?;
                self.context.CopyResource(staging, &tex);

                let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
                self.context
                    .Map(staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped))
                    .map_err(|e| CaptureError::CaptureFailed(format!("D3D11 Map: {e}")))?;

                let w = self.width as usize;
                let h = self.height as usize;
                let row_pitch = mapped.RowPitch as usize;
                let mut rgba = vec![0u8; w * h * 4];
                let src_base = mapped.pData as *const u8;
                for y in 0..h {
                    let src_row = &*slice_from_raw_parts(src_base.add(y * row_pitch), w * 4);
                    let dst_row = &mut rgba[y * w * 4..(y + 1) * w * 4];
                    for x in 0..w {
                        let i = x * 4;
                        dst_row[i] = src_row[i + 2];
                        dst_row[i + 1] = src_row[i + 1];
                        dst_row[i + 2] = src_row[i];
                        dst_row[i + 3] = 255;
                    }
                }
                self.context.Unmap(staging, 0);
                self.last_rgba = Some(rgba.clone());
                RawFrame::new(self.width, self.height, rgba, timestamp_ms)
                    .map_err(CaptureError::InvalidFrame)
            })();

            let _ = self.duplication.ReleaseFrame();
            res_result
        }
    }
}
