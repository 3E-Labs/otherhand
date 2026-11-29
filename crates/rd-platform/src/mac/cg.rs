//! The few CoreGraphics, CoreFoundation and Accessibility calls the Mac host needs, looked up by
//! name when first used (dlopen/dlsym). Nothing here is linked at build time, so the build needs
//! no Apple SDK, and a call that a future macOS drops (Apple is retiring the old capture calls in
//! favour of ScreenCaptureKit) turns into a clear error instead of an app that will not start.

use anyhow::{Result, anyhow};
use std::ffi::{CString, c_char, c_int, c_void};
use std::sync::OnceLock;

unsafe extern "C" {
    fn dlopen(path: *const c_char, mode: c_int) -> *mut c_void;
    fn dlsym(handle: *mut c_void, name: *const c_char) -> *mut c_void;
}

const RTLD_NOW: c_int = 2;

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct CGPoint {
    pub x: f64,
    pub y: f64,
}
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct CGSize {
    pub width: f64,
    pub height: f64,
}
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct CGRect {
    pub origin: CGPoint,
    pub size: CGSize,
}

type Ptr = *mut c_void;
type CPtr = *const c_void;

pub struct Api {
    pub get_active_displays: unsafe extern "C" fn(u32, *mut u32, *mut u32) -> i32,
    pub display_bounds: unsafe extern "C" fn(u32) -> CGRect,
    pub display_is_main: unsafe extern "C" fn(u32) -> u32,
    pub display_copy_mode: unsafe extern "C" fn(u32) -> Ptr,
    pub mode_pixel_width: unsafe extern "C" fn(CPtr) -> usize,
    pub mode_pixel_height: unsafe extern "C" fn(CPtr) -> usize,
    pub display_create_image: Option<unsafe extern "C" fn(u32) -> Ptr>,
    pub window_list_create_image: Option<unsafe extern "C" fn(CGRect, u32, u32, u32) -> Ptr>,
    pub image_width: unsafe extern "C" fn(CPtr) -> usize,
    pub image_height: unsafe extern "C" fn(CPtr) -> usize,
    pub image_bytes_per_row: unsafe extern "C" fn(CPtr) -> usize,
    pub image_bits_per_pixel: unsafe extern "C" fn(CPtr) -> usize,
    pub image_bitmap_info: unsafe extern "C" fn(CPtr) -> u32,
    pub image_data_provider: unsafe extern "C" fn(CPtr) -> Ptr,
    pub provider_copy_data: unsafe extern "C" fn(CPtr) -> Ptr,
    pub data_length: unsafe extern "C" fn(CPtr) -> isize,
    pub data_ptr: unsafe extern "C" fn(CPtr) -> *const u8,
    pub release: unsafe extern "C" fn(CPtr),
    pub preflight_screen: unsafe extern "C" fn() -> bool,
    pub request_screen: unsafe extern "C" fn() -> bool,
    pub ax_trusted: unsafe extern "C" fn() -> bool,
    pub ax_trusted_with_options: unsafe extern "C" fn(CPtr) -> bool,
    pub ax_prompt_key: CPtr,
    pub cf_true: CPtr,
    pub dict_create: unsafe extern "C" fn(CPtr, *const CPtr, *const CPtr, isize, CPtr, CPtr) -> Ptr,
    pub dict_key_callbacks: CPtr,
    pub dict_value_callbacks: CPtr,
    pub mouse_event: unsafe extern "C" fn(CPtr, u32, CGPoint, u32) -> Ptr,
    pub key_event: unsafe extern "C" fn(CPtr, u16, bool) -> Ptr,
    pub set_unicode: unsafe extern "C" fn(Ptr, usize, *const u16),
    pub set_flags: unsafe extern "C" fn(Ptr, u64),
    pub set_int_field: unsafe extern "C" fn(Ptr, u32, i64),
    pub scroll_event: unsafe extern "C" fn(CPtr, u32, u32, i32, i32, i32) -> Ptr,
    pub post: unsafe extern "C" fn(u32, Ptr),
    pub event_create: unsafe extern "C" fn(CPtr) -> Ptr,
    pub event_location: unsafe extern "C" fn(CPtr) -> CGPoint,
}

// The function pointers are plain addresses of system functions.
unsafe impl Send for Api {}
unsafe impl Sync for Api {}

fn open(path: &str) -> Ptr {
    let c = CString::new(path).unwrap();
    unsafe { dlopen(c.as_ptr(), RTLD_NOW) }
}

fn sym(handles: &[Ptr], name: &str) -> Option<Ptr> {
    let c = CString::new(name).unwrap();
    for h in handles {
        let p = unsafe { dlsym(*h, c.as_ptr()) };
        if !p.is_null() {
            return Some(p);
        }
    }
    None
}

macro_rules! need {
    ($h:expr, $name:literal) => {
        unsafe { std::mem::transmute(sym($h, $name).ok_or_else(|| anyhow!("this macOS has no {}", $name))?) }
    };
}
macro_rules! maybe {
    ($h:expr, $name:literal) => {
        sym($h, $name).map(|p| unsafe { std::mem::transmute(p) })
    };
}

fn load() -> Result<Api> {
    let handles = [
        open("/System/Library/Frameworks/CoreGraphics.framework/CoreGraphics"),
        open("/System/Library/Frameworks/CoreFoundation.framework/CoreFoundation"),
        open("/System/Library/Frameworks/ApplicationServices.framework/ApplicationServices"),
    ];
    let h = &handles[..];
    // Data symbols: dlsym gives the address of the variable.
    let data = |name: &str| -> Result<CPtr> { sym(h, name).map(|p| p as CPtr).ok_or_else(|| anyhow!("this macOS has no {name}")) };
    let ax_key = data("kAXTrustedCheckOptionPrompt")?;
    let cf_true = data("kCFBooleanTrue")?;
    Ok(Api {
        get_active_displays: need!(h, "CGGetActiveDisplayList"),
        display_bounds: need!(h, "CGDisplayBounds"),
        display_is_main: need!(h, "CGDisplayIsMain"),
        display_copy_mode: need!(h, "CGDisplayCopyDisplayMode"),
        mode_pixel_width: need!(h, "CGDisplayModeGetPixelWidth"),
        mode_pixel_height: need!(h, "CGDisplayModeGetPixelHeight"),
        display_create_image: maybe!(h, "CGDisplayCreateImage"),
        window_list_create_image: maybe!(h, "CGWindowListCreateImage"),
        image_width: need!(h, "CGImageGetWidth"),
        image_height: need!(h, "CGImageGetHeight"),
        image_bytes_per_row: need!(h, "CGImageGetBytesPerRow"),
        image_bits_per_pixel: need!(h, "CGImageGetBitsPerPixel"),
        image_bitmap_info: need!(h, "CGImageGetBitmapInfo"),
        image_data_provider: need!(h, "CGImageGetDataProvider"),
        provider_copy_data: need!(h, "CGDataProviderCopyData"),
        data_length: need!(h, "CFDataGetLength"),
        data_ptr: need!(h, "CFDataGetBytePtr"),
        release: need!(h, "CFRelease"),
        preflight_screen: need!(h, "CGPreflightScreenCaptureAccess"),
        request_screen: need!(h, "CGRequestScreenCaptureAccess"),
        ax_trusted: need!(h, "AXIsProcessTrusted"),
        ax_trusted_with_options: need!(h, "AXIsProcessTrustedWithOptions"),
        ax_prompt_key: unsafe { *(ax_key as *const CPtr) },
        cf_true: unsafe { *(cf_true as *const CPtr) },
        dict_create: need!(h, "CFDictionaryCreate"),
        dict_key_callbacks: data("kCFTypeDictionaryKeyCallBacks")?,
        dict_value_callbacks: data("kCFTypeDictionaryValueCallBacks")?,
        mouse_event: need!(h, "CGEventCreateMouseEvent"),
        key_event: need!(h, "CGEventCreateKeyboardEvent"),
        set_unicode: need!(h, "CGEventKeyboardSetUnicodeString"),
        set_flags: need!(h, "CGEventSetFlags"),
        set_int_field: need!(h, "CGEventSetIntegerValueField"),
        scroll_event: need!(h, "CGEventCreateScrollWheelEvent2"),
        post: need!(h, "CGEventPost"),
        event_create: need!(h, "CGEventCreate"),
        event_location: need!(h, "CGEventGetLocation"),
    })
}

pub fn api() -> Result<&'static Api> {
    static API: OnceLock<std::result::Result<Api, String>> = OnceLock::new();
    API.get_or_init(|| load().map_err(|e| format!("{e:#}"))).as_ref().map_err(|e| anyhow!("{e}"))
}

/// One display, as the system describes it.
#[derive(Clone, Copy, Debug)]
pub struct Display {
    pub id: u32,
    pub main: bool,
    /// Position and size in points (the unit the pointer uses).
    pub bounds: CGRect,
    /// Real pixels per point (2 on a Retina display).
    pub scale: f64,
    pub px_w: u32,
    pub px_h: u32,
}

pub fn displays() -> Result<Vec<Display>> {
    let a = api()?;
    let mut ids = [0u32; 16];
    let mut n = 0u32;
    let err = unsafe { (a.get_active_displays)(16, ids.as_mut_ptr(), &mut n) };
    if err != 0 {
        return Err(anyhow!("could not list the displays (error {err})"));
    }
    let mut v = Vec::new();
    for &id in &ids[..n as usize] {
        let bounds = unsafe { (a.display_bounds)(id) };
        let main = unsafe { (a.display_is_main)(id) } != 0;
        let mode = unsafe { (a.display_copy_mode)(id) };
        let (mut pw, mut ph) = (bounds.size.width as usize, bounds.size.height as usize);
        if !mode.is_null() {
            let (w, h) = unsafe { ((a.mode_pixel_width)(mode), (a.mode_pixel_height)(mode)) };
            if w > 0 && h > 0 {
                pw = w;
                ph = h;
            }
            unsafe { (a.release)(mode) };
        }
        let scale = if bounds.size.width > 0.0 { (pw as f64 / bounds.size.width).max(1.0) } else { 1.0 };
        v.push(Display { id, main, bounds, scale, px_w: pw as u32, px_h: ph as u32 });
    }
    // The main display first.
    v.sort_by_key(|d| !d.main);
    Ok(v)
}
