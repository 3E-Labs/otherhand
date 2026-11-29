//! Fitting the remote screen into the viewer window, the same on every OS.

/// Scale and offset that fit a `rw` x `rh` picture inside a `ww` x `wh`
/// window, keeping its shape and centring it.
pub fn fit(ww: u32, wh: u32, rw: u32, rh: u32) -> (f64, i32, i32) {
    let (ww, wh, rw, rh) = (ww.max(1) as f64, wh.max(1) as f64, rw.max(1) as f64, rh.max(1) as f64);
    let s = (ww / rw).min(wh / rh);
    let ox = ((ww - rw * s) / 2.0) as i32;
    let oy = ((wh - rh * s) / 2.0) as i32;
    (s, ox, oy)
}

/// A window position to a remote pixel, clamped to the remote screen.
pub fn to_remote(x: i32, y: i32, ww: u32, wh: u32, rw: u32, rh: u32) -> (i32, i32) {
    let (s, ox, oy) = fit(ww, wh, rw, rh);
    let rx = (((x - ox) as f64) / s).round() as i32;
    let ry = (((y - oy) as f64) / s).round() as i32;
    (rx.clamp(0, rw.max(1) as i32 - 1), ry.clamp(0, rh.max(1) as i32 - 1))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn same_size_is_identity() {
        assert_eq!(fit(800, 600, 800, 600), (1.0, 0, 0));
        assert_eq!(to_remote(123, 456, 800, 600, 800, 600), (123, 456));
    }

    #[test]
    fn half_size_window() {
        let (s, ox, oy) = fit(960, 540, 1920, 1080);
        assert_eq!((s, ox, oy), (0.5, 0, 0));
        assert_eq!(to_remote(480, 270, 960, 540, 1920, 1080), (960, 540));
    }

    #[test]
    fn letterbox_and_clamp() {
        // A 4:3 screen in a wide window: bars left and right.
        let (s, ox, oy) = fit(1000, 300, 400, 300);
        assert_eq!((s, ox, oy), (1.0, 300, 0));
        assert_eq!(to_remote(300, 0, 1000, 300, 400, 300), (0, 0));
        // Clicks on the bars land on the nearest edge.
        assert_eq!(to_remote(0, 0, 1000, 300, 400, 300), (0, 0));
        assert_eq!(to_remote(999, 299, 1000, 300, 400, 300), (399, 299));
    }
}
