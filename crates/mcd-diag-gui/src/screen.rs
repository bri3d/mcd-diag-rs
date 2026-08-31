//! Default window height — as tall as the layout wants, capped by the monitor.
//!
//! The shell stacks the setup panel, a tab body, the status bar and the 120 px
//! protocol log; the Flash tab's own body is 500 px of fixed-height list plus
//! its option rows, so at the old 760 pt default the log fell off the bottom.
//! Asking for the full height unconditionally would instead open a window
//! taller than a 1080p screen, so [`default_height`] clamps to the primary
//! monitor's work area (the desktop minus the taskbar).
//!
//! std-only, one `imp` per platform: Windows reads `SPI_GETWORKAREA`; anywhere
//! else there is no query and the desired height is used as-is.

/// Height the layout wants, in logical points.
const DESIRED_HEIGHT: f32 = 1080.0;

/// Title bar and border the work area does not account for.
const CHROME: f32 = 48.0;

/// A work area shorter than this is not believable — treat it as no answer
/// rather than opening a sliver of a window.
const MIN_WORK_AREA: f32 = 400.0;

/// Window width. Set by the setup panel's widest row.
pub const WIDTH: f32 = 1100.0;

/// The default window height: [`DESIRED_HEIGHT`], or as much of it as fits on
/// the primary monitor.
pub fn default_height() -> f32 {
    match imp::work_area_height() {
        Some(h) if h >= MIN_WORK_AREA => DESIRED_HEIGHT.min(h - CHROME),
        _ => DESIRED_HEIGHT,
    }
}

#[cfg(windows)]
mod imp {
    //! `SPI_GETWORKAREA` reports the primary monitor's desktop minus the
    //! taskbar, in pixels; iced sizes windows in logical points, so it is
    //! divided by the system DPI scale. The two agree whichever way DPI
    //! awareness has gone by this point: an unaware process gets a virtualised
    //! (96 DPI) work area *and* `GetDpiForSystem` = 96, an aware one gets
    //! physical pixels and the real DPI.

    use std::ffi::c_void;

    #[repr(C)]
    struct Rect {
        left: i32,
        top: i32,
        right: i32,
        bottom: i32,
    }

    const SPI_GETWORKAREA: u32 = 0x0030;

    #[link(name = "user32")]
    unsafe extern "system" {
        fn SystemParametersInfoW(action: u32, param: u32, pv: *mut c_void, winini: u32) -> i32;
        fn GetDpiForSystem() -> u32;
    }

    pub fn work_area_height() -> Option<f32> {
        let mut rect = Rect {
            left: 0,
            top: 0,
            right: 0,
            bottom: 0,
        };
        let ok = unsafe {
            SystemParametersInfoW(
                SPI_GETWORKAREA,
                0,
                std::ptr::from_mut(&mut rect).cast::<c_void>(),
                0,
            )
        };
        if ok == 0 {
            return None;
        }
        let pixels = (rect.bottom - rect.top) as f32;
        let dpi = unsafe { GetDpiForSystem() } as f32;
        let scale = if dpi > 0.0 { dpi / 96.0 } else { 1.0 };
        (pixels > 0.0).then(|| pixels / scale)
    }
}

#[cfg(not(windows))]
mod imp {
    pub fn work_area_height() -> Option<f32> {
        None
    }
}
