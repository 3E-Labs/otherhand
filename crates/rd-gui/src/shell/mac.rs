//! The window layer on macOS: an AppKit window with one view that shows the
//! pixel buffer and reports mouse, scroll and key events.
//!
//! Built without an Apple SDK (see packaging/macos-stubs): it uses only
//! Objective-C messages through `objc2`, so the frameworks are looked up by
//! name when the app starts on the Mac.

use super::{Ev, FrameBuf, Handler, Mods, Shell, WindowSpec};
use crate::keymap;
use anyhow::Result;
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, ProtocolObject};
use objc2::{AllocAnyThread, DefinedClass, MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::{
    NSApplication, NSApplicationActivationPolicy, NSBackingStoreType, NSBitmapImageRep, NSCompositingOperation, NSEvent,
    NSEventModifierFlags, NSImage, NSPasteboard, NSView, NSWindow, NSWindowDelegate, NSWindowStyleMask,
};
use objc2_foundation::{
    MainThreadMarker, NSNotification, NSObjectProtocol, NSPoint, NSRect, NSSize, NSString, NSTimer, ns_string,
};
use rd_core::proto::Button;
use std::cell::{Cell, RefCell};

struct Ivars {
    handler: RefCell<Option<Box<dyn Handler>>>,
    pending: RefCell<Vec<Ev>>,
    fb: RefCell<FrameBuf>,
    last_size: Cell<(u32, u32, u32)>,
    flags: Cell<usize>,
    redraw: Cell<bool>,
    title: RefCell<Option<String>>,
    ticks: Cell<u32>,
}

define_class!(
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[name = "OtherhandView"]
    #[ivars = Ivars]
    struct FhView;

    impl FhView {
        #[unsafe(method(isFlipped))]
        fn is_flipped(&self) -> bool {
            true
        }

        #[unsafe(method(acceptsFirstResponder))]
        fn accepts_first_responder(&self) -> bool {
            true
        }

        #[unsafe(method(acceptsFirstMouse:))]
        fn accepts_first_mouse(&self, _e: Option<&NSEvent>) -> bool {
            true
        }

        #[unsafe(method(isOpaque))]
        fn is_opaque(&self) -> bool {
            true
        }

        #[unsafe(method(setFrameSize:))]
        fn set_frame_size(&self, size: NSSize) {
            let _: () = unsafe { msg_send![super(self), setFrameSize: size] };
            self.send_size();
        }

        #[unsafe(method(viewDidChangeBackingProperties))]
        fn backing_changed(&self) {
            self.send_size();
        }

        #[unsafe(method(drawRect:))]
        fn draw_rect(&self, _dirty: NSRect) {
            self.send_size();
            self.paint_now();
        }

        #[unsafe(method(tick:))]
        fn tick(&self, _timer: Option<&AnyObject>) {
            self.with_handler(|h, sh| h.tick(sh));
            if self.ivars().redraw.replace(false) {
                self.setNeedsDisplay(true);
            }
            // Test aid: OTHERHAND_SELFSHOT=/path/file.png writes what the window shows,
            // every two seconds, starting a second after it opened (needs no screen-recording permission).
            let n = self.ivars().ticks.get().saturating_add(1);
            self.ivars().ticks.set(n);
            if n % 120 == 60 {
                self.self_shot();
            }
        }

        #[unsafe(method(mouseDown:))]
        fn mouse_down(&self, e: &NSEvent) {
            self.button(e, Button::Left, true);
        }
        #[unsafe(method(mouseUp:))]
        fn mouse_up(&self, e: &NSEvent) {
            self.button(e, Button::Left, false);
        }
        #[unsafe(method(rightMouseDown:))]
        fn right_down(&self, e: &NSEvent) {
            self.button(e, Button::Right, true);
        }
        #[unsafe(method(rightMouseUp:))]
        fn right_up(&self, e: &NSEvent) {
            self.button(e, Button::Right, false);
        }
        #[unsafe(method(otherMouseDown:))]
        fn other_down(&self, e: &NSEvent) {
            self.button(e, Button::Middle, true);
        }
        #[unsafe(method(otherMouseUp:))]
        fn other_up(&self, e: &NSEvent) {
            self.button(e, Button::Middle, false);
        }
        #[unsafe(method(mouseMoved:))]
        fn mouse_moved(&self, e: &NSEvent) {
            self.motion(e);
        }
        #[unsafe(method(mouseDragged:))]
        fn mouse_dragged(&self, e: &NSEvent) {
            self.motion(e);
        }
        #[unsafe(method(rightMouseDragged:))]
        fn right_dragged(&self, e: &NSEvent) {
            self.motion(e);
        }
        #[unsafe(method(otherMouseDragged:))]
        fn other_dragged(&self, e: &NSEvent) {
            self.motion(e);
        }
        #[unsafe(method(mouseExited:))]
        fn mouse_exited(&self, _e: &NSEvent) {
            self.dispatch(Ev::Leave);
        }

        #[unsafe(method(scrollWheel:))]
        fn scroll_wheel(&self, e: &NSEvent) {
            let (mut dx, mut dy) = (e.scrollingDeltaX(), e.scrollingDeltaY());
            if e.hasPreciseScrollingDeltas() {
                // Trackpad: pixels, about 10 per line.
                dx /= 10.0;
                dy /= 10.0;
            }
            self.dispatch(Ev::Scroll { dx: dx as f32, dy: dy as f32 });
        }

        #[unsafe(method(keyDown:))]
        fn key_down(&self, e: &NSEvent) {
            self.key(e, true);
        }
        #[unsafe(method(keyUp:))]
        fn key_up(&self, e: &NSEvent) {
            self.key(e, false);
        }
        #[unsafe(method(performKeyEquivalent:))]
        fn perform_key_equivalent(&self, e: &NSEvent) -> bool {
            self.key_equivalent(e)
        }
        #[unsafe(method(flagsChanged:))]
        fn flags_changed(&self, e: &NSEvent) {
            let now = e.modifierFlags().bits() as usize;
            let before = self.ivars().flags.replace(now);
            let mods = mods_of(e.modifierFlags());
            let pairs = [
                (NSEventModifierFlags::Shift, keymap::KS_SHIFT, egui::Key::Escape),
                (NSEventModifierFlags::Control, keymap::KS_CONTROL_R, egui::Key::Escape),
                (NSEventModifierFlags::Option, keymap::KS_ALT, egui::Key::Escape),
                (NSEventModifierFlags::Command, keymap::KS_CONTROL, egui::Key::Escape),
            ];
            for (flag, sym, _) in pairs {
                let was = before & flag.bits() as usize != 0;
                let is = now & flag.bits() as usize != 0;
                if was != is {
                    self.dispatch(Ev::Key { sym: Some(sym), key: None, down: is, repeat: false, mods });
                }
            }
        }
    }

    unsafe impl NSObjectProtocol for FhView {}

    unsafe impl NSWindowDelegate for FhView {
        #[unsafe(method(windowShouldClose:))]
        fn window_should_close(&self, _w: &NSWindow) -> objc2::runtime::Bool {
            self.dispatch(Ev::Close);
            objc2::runtime::Bool::NO
        }
        #[unsafe(method(windowDidBecomeKey:))]
        fn did_become_key(&self, _n: &NSNotification) {
            self.dispatch(Ev::Focus(true));
        }
        #[unsafe(method(windowDidResignKey:))]
        fn did_resign_key(&self, _n: &NSNotification) {
            // Modifier keys released while we were not looking would stay down on the remote.
            let held = self.ivars().flags.replace(0);
            let mods = Mods::default();
            for (flag, sym) in [
                (NSEventModifierFlags::Shift, keymap::KS_SHIFT),
                (NSEventModifierFlags::Control, keymap::KS_CONTROL_R),
                (NSEventModifierFlags::Option, keymap::KS_ALT),
                (NSEventModifierFlags::Command, keymap::KS_CONTROL),
            ] {
                if held & flag.bits() as usize != 0 {
                    self.dispatch(Ev::Key { sym: Some(sym), key: None, down: false, repeat: false, mods });
                }
            }
            self.dispatch(Ev::Focus(false));
        }
    }
);

fn mods_of(f: NSEventModifierFlags) -> Mods {
    Mods {
        shift: f.contains(NSEventModifierFlags::Shift),
        ctrl: f.contains(NSEventModifierFlags::Control),
        alt: f.contains(NSEventModifierFlags::Option),
        logo: f.contains(NSEventModifierFlags::Command),
    }
}

struct MacShell<'a> {
    view: &'a FhView,
}

impl Shell for MacShell<'_> {
    fn set_title(&mut self, title: &str) {
        if let Some(w) = self.view.window() {
            w.setTitle(&NSString::from_str(title));
        }
    }
    fn clipboard_get(&mut self) -> Option<String> {
        let pb = NSPasteboard::generalPasteboard();
        pb.stringForType(ns_string!("public.utf8-plain-text")).map(|s| s.to_string())
    }
    fn clipboard_set(&mut self, text: &str) {
        let pb = NSPasteboard::generalPasteboard();
        pb.clearContents();
        pb.setString_forType(&NSString::from_str(text), ns_string!("public.utf8-plain-text"));
    }
    fn redraw(&mut self) {
        self.view.ivars().redraw.set(true);
    }
    fn quit(&mut self) {
        std::process::exit(0);
    }
}

impl FhView {
    /// Command shortcuts belong to the remote screen (Cmd+C, Cmd+V ...), not to a menu.
    /// Cmd+Q and Cmd+W close the window. Returns whether the key was taken.
    fn key_equivalent(&self, e: &NSEvent) -> bool {
        let mods = e.modifierFlags();
        if !mods.contains(NSEventModifierFlags::Command) {
            return false;
        }
        let ch = e.charactersIgnoringModifiers().map(|s| s.to_string()).unwrap_or_default();
        if mods.intersection(NSEventModifierFlags::DeviceIndependentFlagsMask) == NSEventModifierFlags::Command && (ch == "q" || ch == "w") {
            self.dispatch(Ev::Close);
            return true;
        }
        self.key(e, true);
        true
    }

    fn with_handler(&self, f: impl FnOnce(&mut dyn Handler, &mut dyn Shell)) {
        let iv = self.ivars();
        let Ok(mut slot) = iv.handler.try_borrow_mut() else { return };
        let Some(h) = slot.as_mut() else { return };
        let mut sh = MacShell { view: self };
        let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| f(h.as_mut(), &mut sh)));
        if r.is_err() {
            tracing::error!("the app code panicked in a window callback");
        }
    }

    fn dispatch(&self, ev: Ev) {
        let iv = self.ivars();
        if iv.handler.try_borrow_mut().is_err() {
            iv.pending.borrow_mut().push(ev);
            return;
        }
        let mut queue = std::mem::take(&mut *iv.pending.borrow_mut());
        queue.push(ev);
        for ev in queue {
            self.with_handler(|h, sh| h.event(ev, sh));
        }
        if iv.redraw.replace(false) {
            self.setNeedsDisplay(true);
        }
    }

    fn scale(&self) -> f64 {
        self.window().map(|w| w.backingScaleFactor()).unwrap_or(1.0)
    }

    fn send_size(&self) {
        let b = self.bounds();
        let s = self.scale();
        let size = ((b.size.width * s).round() as u32, (b.size.height * s).round() as u32, (s * 100.0) as u32);
        let iv = self.ivars();
        if size.0 > 0 && size.1 > 0 && iv.last_size.replace(size) != size {
            self.dispatch(Ev::Resize { w: size.0, h: size.1, scale: s as f32 });
        }
    }

    fn point(&self, e: &NSEvent) -> (f32, f32) {
        let p = self.convertPoint_fromView(e.locationInWindow(), None);
        let s = self.scale();
        ((p.x * s) as f32, (p.y * s) as f32)
    }

    fn motion(&self, e: &NSEvent) {
        let (x, y) = self.point(e);
        self.dispatch(Ev::Motion { x, y });
    }

    fn button(&self, e: &NSEvent, button: Button, down: bool) {
        let (x, y) = self.point(e);
        self.dispatch(Ev::Motion { x, y });
        self.dispatch(Ev::Button { button, down, x, y });
    }

    fn key(&self, e: &NSEvent, down: bool) {
        let mods = mods_of(e.modifierFlags());
        let repeat = down && e.isARepeat();
        let code = e.keyCode();
        let base: Option<char> = e
            .charactersIgnoringModifiers()
            .and_then(|s| s.to_string().chars().next())
            .filter(|c| !c.is_control() && !keymap::is_mac_function_char(*c));
        let (sym, key) = match keymap::mac_special(code) {
            Some((s, k)) => (Some(s), k),
            None => match base {
                Some(c) => (Some(rd_platform::keys::char_to_keysym(c)), keymap::egui_key_for_char(c)),
                None => (None, None),
            },
        };
        self.dispatch(Ev::Key { sym, key, down, repeat, mods });
        if down && !mods.logo && !mods.ctrl {
            if let Some(chars) = e.characters() {
                let s: String = chars.to_string().chars().filter(|c| !c.is_control() && !keymap::is_mac_function_char(*c)).collect();
                if !s.is_empty() {
                    self.dispatch(Ev::Text(s));
                }
            }
        }
    }

    fn self_shot(&self) {
        let Some(path) = std::env::var_os("OTHERHAND_SELFSHOT") else { return };
        let b = self.bounds();
        let Some(rep) = self.bitmapImageRepForCachingDisplayInRect(b) else { return };
        self.cacheDisplayInRect_toBitmapImageRep(b, &rep);
        let data = unsafe { rep.representationUsingType_properties(objc2_app_kit::NSBitmapImageFileType::PNG, &objc2_foundation::NSDictionary::new()) };
        if let Some(data) = data {
            let ok = data.writeToFile_atomically(&NSString::from_str(&path.to_string_lossy()), true);
            tracing::info!("self-shot written: {ok}");
        }
    }

    fn paint_now(&self) {
        let b = self.bounds();
        let s = self.scale();
        let (w, h) = ((b.size.width * s).round() as u32, (b.size.height * s).round() as u32);
        if w == 0 || h == 0 {
            return;
        }
        let iv = self.ivars();
        let mut fb = iv.fb.borrow_mut();
        fb.resize(w, h);
        self.with_handler(|handler, _| handler.paint(&mut fb));
        let mut plane: *mut u8 = fb.px.as_mut_ptr().cast();
        let rep = unsafe {
            NSBitmapImageRep::initWithBitmapDataPlanes_pixelsWide_pixelsHigh_bitsPerSample_samplesPerPixel_hasAlpha_isPlanar_colorSpaceName_bytesPerRow_bitsPerPixel(
                NSBitmapImageRep::alloc(),
                &mut plane,
                w as isize,
                h as isize,
                8,
                4,
                true,
                false,
                ns_string!("NSDeviceRGBColorSpace"),
                (w * 4) as isize,
                32,
            )
        };
        let Some(rep) = rep else { return };
        let img = NSImage::initWithSize(NSImage::alloc(), b.size);
        img.addRepresentation(&rep);
        unsafe {
            img.drawInRect_fromRect_operation_fraction_respectFlipped_hints(
                b,
                NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(0.0, 0.0)),
                NSCompositingOperation::Copy,
                1.0,
                true,
                None,
            );
        }
    }
}

pub fn run(spec: WindowSpec, handler: Box<dyn Handler>) -> Result<()> {
    let mtm = MainThreadMarker::new().ok_or_else(|| anyhow::anyhow!("the window must start on the main thread"))?;
    let app = NSApplication::sharedApplication(mtm);
    app.setActivationPolicy(if spec.banner { NSApplicationActivationPolicy::Accessory } else { NSApplicationActivationPolicy::Regular });

    let frame = NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(spec.width as f64, spec.height as f64));
    let style = if spec.banner {
        NSWindowStyleMask::Borderless
    } else {
        NSWindowStyleMask::Titled | NSWindowStyleMask::Closable | NSWindowStyleMask::Miniaturizable | NSWindowStyleMask::Resizable
    };
    let window = unsafe { NSWindow::initWithContentRect_styleMask_backing_defer(NSWindow::alloc(mtm), frame, style, NSBackingStoreType::Buffered, false) };
    unsafe { window.setReleasedWhenClosed(false) };
    window.setTitle(&NSString::from_str(&spec.title));
    window.setContentMinSize(NSSize::new(spec.min_width as f64, spec.min_height as f64));
    window.setAcceptsMouseMovedEvents(true);

    let iv = Ivars {
        handler: RefCell::new(Some(handler)),
        pending: RefCell::new(Vec::new()),
        fb: RefCell::new(FrameBuf::new(1, 1)),
        last_size: Cell::new((0, 0, 0)),
        flags: Cell::new(0),
        redraw: Cell::new(true),
        title: RefCell::new(None),
        ticks: Cell::new(0),
    };
    let this = FhView::alloc(mtm).set_ivars(iv);
    let view: Retained<FhView> = unsafe { msg_send![super(this), initWithFrame: frame] };
    window.setContentView(Some(&view));
    window.setDelegate(Some(ProtocolObject::from_ref(&*view)));
    if spec.banner {
        // Top centre of the main screen, above other windows, on every Space. It takes clicks (its
        // Stop button), and never the keyboard from whoever is working: a borderless window cannot
        // become the key window.
        if let Some(screen) = objc2_app_kit::NSScreen::mainScreen(mtm) {
            let vf = screen.visibleFrame();
            let x = vf.origin.x + (vf.size.width - spec.width as f64) / 2.0;
            let y = vf.origin.y + vf.size.height - spec.height as f64 - 4.0;
            window.setFrameOrigin(NSPoint::new(x, y));
        }
        window.setLevel(25);
        window.setIgnoresMouseEvents(false);
        window.setHidesOnDeactivate(false);
        window.setCollectionBehavior(objc2_app_kit::NSWindowCollectionBehavior::CanJoinAllSpaces | objc2_app_kit::NSWindowCollectionBehavior::Stationary | objc2_app_kit::NSWindowCollectionBehavior::FullScreenAuxiliary);
        window.orderFrontRegardless();
    } else {
        window.center();
        window.makeKeyAndOrderFront(None);
        window.makeFirstResponder(Some(&view));
        #[allow(deprecated)]
        app.activateIgnoringOtherApps(true);
    }

    let _timer = unsafe { NSTimer::scheduledTimerWithTimeInterval_target_selector_userInfo_repeats(0.016, &view, sel!(tick:), None, true) };
    view.send_size();
    view.setNeedsDisplay(true);
    app.run();
    Ok(())
}
