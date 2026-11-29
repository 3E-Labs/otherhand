//! Screen capture: DXGI Desktop Duplication first, GDI as the fallback.

use super::DesktopFollower;
use crate::{Image, Screen, winmap};
use anyhow::{Context, Result, bail};
use rd_core::proto::Monitor;
use std::time::{Duration, Instant};
use windows::Win32::Foundation::HMODULE;
use windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_UNKNOWN;
use windows::Win32::Graphics::Direct3D11::{
    D3D11_CPU_ACCESS_READ, D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_MAP_READ, D3D11_MAPPED_SUBRESOURCE,
    D3D11_SDK_VERSION, D3D11_TEXTURE2D_DESC, D3D11_USAGE_STAGING, D3D11CreateDevice, ID3D11Device,
    ID3D11DeviceContext, ID3D11Texture2D,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_MODE_ROTATION_IDENTITY, DXGI_MODE_ROTATION_UNSPECIFIED, DXGI_SAMPLE_DESC};
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory1, DXGI_ERROR_ACCESS_LOST, DXGI_ERROR_WAIT_TIMEOUT, DXGI_OUTDUPL_FRAME_INFO, IDXGIAdapter1,
    IDXGIFactory1, IDXGIOutput, IDXGIOutput1, IDXGIOutputDuplication, IDXGIResource,
};
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BitBlt, CAPTUREBLT, CreateCompatibleDC, CreateDIBSection, DIB_RGB_COLORS,
    DeleteDC, DeleteObject, GetDC, GetMonitorInfoW, HGDIOBJ, MONITORINFO, ReleaseDC, SRCCOPY, SelectObject,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GetSystemMetrics, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN,
};
use windows::core::Interface;

/// How long the first capture of a screen waits for a frame that has a picture in it.
const FIRST_FRAME_LIMIT_MS: u64 = 1000;

struct Output {
    adapter: IDXGIAdapter1,
    output: IDXGIOutput,
    monitor: Monitor,
    /// DXGI hands rotated screens over unrotated; GDI is simpler for those.
    gdi_only: bool,
}

struct Dup {
    index: u32,
    context: ID3D11DeviceContext,
    device: ID3D11Device,
    dup: IDXGIOutputDuplication,
    staging: Option<(ID3D11Texture2D, u32, u32)>,
}

pub struct WinScreen {
    follower: DesktopFollower,
    outputs: Vec<Output>,
    dup: Option<Dup>,
    last: Option<(u32, Image)>,
    /// After a DXGI failure, use GDI until this time, then try DXGI again.
    dxgi_after: Instant,
    told: bool,
}

// The COM objects are only used from the thread that holds the screen at a
// time (the host moves it once into its capture thread).
unsafe impl Send for WinScreen {}

impl WinScreen {
    pub fn new() -> Result<WinScreen> {
        let mut s = WinScreen {
            follower: DesktopFollower::new(),
            outputs: Vec::new(),
            dup: None,
            last: None,
            dxgi_after: Instant::now(),
            told: false,
        };
        s.follower.follow();
        s.outputs = enumerate().unwrap_or_default();
        Ok(s)
    }

    pub fn describe(&self) -> String {
        if self.outputs.is_empty() {
            let (_, _, w, h) = virtual_screen();
            format!("Windows {w}x{h} (GDI capture)")
        } else {
            let list: Vec<String> = self.outputs.iter().map(|o| format!("{}x{}", o.monitor.width, o.monitor.height)).collect();
            format!("Windows, {} screen(s) {} (DXGI capture)", list.len(), list.join(", "))
        }
    }

    fn dxgi_capture(&mut self, m: &Monitor) -> Result<Option<Image>> {
        if self.dup.as_ref().is_none_or(|d| d.index != m.index) {
            self.dup = None;
            let o = self.outputs.get(m.index as usize).context("no such screen")?;
            let mut device = None;
            let mut context = None;
            unsafe {
                D3D11CreateDevice(
                    &o.adapter,
                    D3D_DRIVER_TYPE_UNKNOWN,
                    HMODULE::default(),
                    D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                    None,
                    D3D11_SDK_VERSION,
                    Some(&mut device),
                    None,
                    Some(&mut context),
                )
            }
            .context("D3D11CreateDevice")?;
            let device = device.context("no D3D11 device")?;
            let context = context.context("no D3D11 context")?;
            let o1: IDXGIOutput1 = o.output.cast()?;
            let dup = unsafe { o1.DuplicateOutput(&device) }.context("DuplicateOutput")?;
            self.dup = Some(Dup { index: m.index, context, device, dup, staging: None });
        }
        let d = self.dup.as_mut().unwrap();
        let mut info = DXGI_OUTDUPL_FRAME_INFO::default();
        let mut res: Option<IDXGIResource> = None;
        // Wait a little for a new frame; with no change, the last picture stands.
        let have_last = self.last.as_ref().is_some_and(|(i, _)| *i == m.index);
        let wait = if have_last { 20 } else { 500 };
        // With no earlier picture, the first frames of a new duplication can be
        // pointer-only (LastPresentTime 0) with an empty, all-black desktop image
        // (the first capture of the live test, and the first frame a viewer
        // got, came back black until the screen changed). Skip those for a bounded
        // time; after that the caller falls back to GDI.
        let started = Instant::now();
        loop {
            match unsafe { d.dup.AcquireNextFrame(wait, &mut info, &mut res) } {
                Ok(()) => {}
                Err(e) if e.code() == DXGI_ERROR_WAIT_TIMEOUT => return Ok(None),
                Err(e) if e.code() == DXGI_ERROR_ACCESS_LOST => {
                    self.dup = None;
                    bail!("the screen changed (mode switch or desktop switch); starting again");
                }
                Err(e) => return Err(e).context("AcquireNextFrame"),
            }
            if have_last {
                break;
            }
            match winmap::first_frame(info.LastPresentTime, started.elapsed().as_millis() as u64, FIRST_FRAME_LIMIT_MS) {
                winmap::FirstFrame::Use => break,
                winmap::FirstFrame::WaitMore => unsafe {
                    let _ = d.dup.ReleaseFrame();
                    res = None;
                },
                winmap::FirstFrame::GiveUp => {
                    unsafe {
                        let _ = d.dup.ReleaseFrame();
                    }
                    return Ok(None);
                }
            }
        }
        let out = (|| -> Result<Option<Image>> {
            if info.LastPresentTime == 0 && have_last {
                // Only the mouse moved.
                return Ok(None);
            }
            let tex: ID3D11Texture2D = res.context("no frame")?.cast()?;
            let mut desc = D3D11_TEXTURE2D_DESC::default();
            unsafe { tex.GetDesc(&mut desc) };
            if desc.Format != DXGI_FORMAT_B8G8R8A8_UNORM {
                bail!("unexpected screen format {:?}", desc.Format);
            }
            let (w, h) = (desc.Width, desc.Height);
            if d.staging.as_ref().is_none_or(|s| s.1 != w || s.2 != h) {
                let sd = D3D11_TEXTURE2D_DESC {
                    Width: w,
                    Height: h,
                    MipLevels: 1,
                    ArraySize: 1,
                    Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                    SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                    Usage: D3D11_USAGE_STAGING,
                    BindFlags: 0,
                    CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
                    MiscFlags: 0,
                };
                let mut t = None;
                unsafe { d.device.CreateTexture2D(&sd, None, Some(&mut t)) }.context("CreateTexture2D")?;
                d.staging = Some((t.context("no staging texture")?, w, h));
            }
            let staging = &d.staging.as_ref().unwrap().0;
            unsafe { d.context.CopyResource(staging, &tex) };
            let mut map = D3D11_MAPPED_SUBRESOURCE::default();
            unsafe { d.context.Map(staging, 0, D3D11_MAP_READ, 0, Some(&mut map)) }.context("Map")?;
            let pitch = map.RowPitch as usize;
            let bytes = unsafe { std::slice::from_raw_parts(map.pData as *const u8, pitch * h as usize) };
            let bgra = winmap::copy_rows(bytes, pitch, w, h);
            unsafe { d.context.Unmap(staging, 0) };
            Ok(Some(Image { width: w, height: h, bgra }))
        })();
        unsafe {
            let _ = d.dup.ReleaseFrame();
        }
        out
    }
}

impl Screen for WinScreen {
    fn monitors(&mut self) -> Result<Vec<Monitor>> {
        self.follower.follow();
        if let Ok(o) = enumerate()
            && !o.is_empty()
        {
            self.outputs = o;
            self.dup = None;
        }
        if self.outputs.is_empty() {
            let (x, y, w, h) = virtual_screen();
            return Ok(vec![Monitor { index: 0, name: "desktop".into(), x, y, width: w as u32, height: h as u32, primary: true }]);
        }
        Ok(self.outputs.iter().map(|o| o.monitor.clone()).collect())
    }

    fn capture(&mut self, m: &Monitor) -> Result<Image> {
        if self.follower.follow() {
            // A new desktop (lock screen, UAC prompt, or back): start over.
            self.dup = None;
            self.last = None;
        }
        let use_dxgi = !self.outputs.is_empty()
            && Instant::now() >= self.dxgi_after
            && self.outputs.get(m.index as usize).is_some_and(|o| !o.gdi_only);
        if use_dxgi {
            match self.dxgi_capture(m) {
                Ok(Some(img)) => {
                    self.last = Some((m.index, Image { width: img.width, height: img.height, bgra: img.bgra.clone() }));
                    return Ok(img);
                }
                Ok(None) => {
                    if let Some((i, img)) = &self.last
                        && *i == m.index
                    {
                        return Ok(Image { width: img.width, height: img.height, bgra: img.bgra.clone() });
                    }
                }
                Err(e) => {
                    if !self.told {
                        eprintln!("screen capture: DXGI unavailable ({e:#}); using GDI for now");
                        self.told = true;
                    }
                    self.dup = None;
                    self.dxgi_after = Instant::now() + Duration::from_secs(2);
                }
            }
        }
        let img = gdi_capture(m.x, m.y, m.width, m.height)?;
        self.last = Some((m.index, Image { width: img.width, height: img.height, bgra: img.bgra.clone() }));
        Ok(img)
    }
}

fn enumerate() -> Result<Vec<Output>> {
    let factory: IDXGIFactory1 = unsafe { CreateDXGIFactory1() }?;
    let mut out = Vec::new();
    let mut ai = 0;
    while let Ok(adapter) = unsafe { factory.EnumAdapters1(ai) } {
        let mut oi = 0;
        while let Ok(output) = unsafe { adapter.EnumOutputs(oi) } {
            let desc = unsafe { output.GetDesc() }?;
            if desc.AttachedToDesktop.as_bool() {
                let r = desc.DesktopCoordinates;
                let mut mi = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
                let primary = unsafe { GetMonitorInfoW(desc.Monitor, &mut mi) }.as_bool() && mi.dwFlags & 1 != 0;
                let end = desc.DeviceName.iter().position(|&c| c == 0).unwrap_or(desc.DeviceName.len());
                let name = String::from_utf16_lossy(&desc.DeviceName[..end]);
                let gdi_only = desc.Rotation != DXGI_MODE_ROTATION_IDENTITY && desc.Rotation != DXGI_MODE_ROTATION_UNSPECIFIED;
                out.push(Output {
                    adapter: adapter.clone(),
                    output,
                    monitor: Monitor {
                        index: out.len() as u32,
                        name,
                        x: r.left,
                        y: r.top,
                        width: (r.right - r.left) as u32,
                        height: (r.bottom - r.top) as u32,
                        primary,
                    },
                    gdi_only,
                });
            }
            oi += 1;
        }
        ai += 1;
    }
    // Primary first is not required, but index order must be stable.
    Ok(out)
}

/// The whole virtual desktop: x, y, width, height.
fn virtual_screen() -> (i32, i32, i32, i32) {
    unsafe {
        (
            GetSystemMetrics(SM_XVIRTUALSCREEN),
            GetSystemMetrics(SM_YVIRTUALSCREEN),
            GetSystemMetrics(SM_CXVIRTUALSCREEN).max(1),
            GetSystemMetrics(SM_CYVIRTUALSCREEN).max(1),
        )
    }
}

/// Copy a rectangle of the desktop with GDI.
fn gdi_capture(x: i32, y: i32, w: u32, h: u32) -> Result<Image> {
    unsafe {
        let screen = GetDC(None);
        if screen.is_invalid() {
            bail!("GetDC failed (no desktop for this thread?)");
        }
        let mem = CreateCompatibleDC(Some(screen));
        let bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w as i32,
                biHeight: -(h as i32),
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits: *mut core::ffi::c_void = std::ptr::null_mut();
        let result = (|| -> Result<Image> {
            let bmp = CreateDIBSection(Some(screen), &bmi, DIB_RGB_COLORS, &mut bits, None, 0).context("CreateDIBSection")?;
            let old = SelectObject(mem, HGDIOBJ(bmp.0));
            let r = BitBlt(mem, 0, 0, w as i32, h as i32, Some(screen), x, y, SRCCOPY | CAPTUREBLT);
            SelectObject(mem, old);
            let img = r.context("BitBlt").map(|_| {
                let bytes = std::slice::from_raw_parts(bits as *const u8, (w * h * 4) as usize);
                Image { width: w, height: h, bgra: winmap::copy_rows(bytes, w as usize * 4, w, h) }
            });
            let _ = DeleteObject(HGDIOBJ(bmp.0));
            img
        })();
        let _ = DeleteDC(mem);
        ReleaseDC(None, screen);
        result
    }
}
