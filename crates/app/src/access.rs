//! How large and how strong the window is drawn. Both follow Windows' accessibility settings until
//! something else is chosen here.

use slint::platform::WindowEvent;
use slint::{PhysicalSize, Window};
use windows::core::w;
use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTONEAREST};
use windows::Win32::System::Registry::{RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_DWORD};
use windows::Win32::UI::Accessibility::{HCF_HIGHCONTRASTON, HIGHCONTRASTW};
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::WindowsAndMessaging::{SystemParametersInfoW, SPI_GETHIGHCONTRAST, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS};

/// The sizes `Ctrl +` and `Ctrl -` step through, in percent.
const SIZES: [u16; 9] = [80, 90, 100, 110, 125, 150, 175, 200, 225];
/// The smallest window the layout works in, as in `main.slint`.
const SMALLEST: (f32, f32) = (640.0, 360.0);
/// The same with its frame and title bar.
const FRAMED: (f32, f32) = (660.0, 400.0);

/// The next larger or smaller size; the same one at the end.
pub fn step(now: u16, larger: bool) -> u16 {
    let next = if larger { SIZES.iter().find(|s| **s > now) } else { SIZES.iter().rev().find(|s| **s < now) };
    next.copied().unwrap_or(now.clamp(SIZES[0], SIZES[SIZES.len() - 1]))
}

/// Pixels of the screen per unit of the layout. `screen` is the monitor's size in pixels: the
/// smallest window has to fit on it.
fn scale(dpi: u32, percent: u16, screen: (f32, f32)) -> f32 {
    let plain = dpi as f32 / 96.0;
    let most = (screen.0 / FRAMED.0).min(screen.1 / FRAMED.1).max(plain);
    (plain * f32::from(percent) / 100.0).min(most)
}

/// The size of a window of `now` pixels once it is drawn at `scale`: larger if the layout would no
/// longer fit, with a pixel or two to spare for rounding.
fn room(now: PhysicalSize, scale: f32) -> PhysicalSize {
    let least = |units: f32| (units * scale).ceil() as u32 + 2;
    PhysicalSize::new(now.width.max(least(SMALLEST.0)), now.height.max(least(SMALLEST.1)))
}

/// Draws the window at `percent` of its usual size on the monitor it is on. Says whether that
/// changed anything.
pub fn resize(window: &Window, percent: u16) -> bool {
    let Some(handle) = handle(window) else { return false };
    // SAFETY: the window is open; it is asked on its own thread.
    let dpi = unsafe { GetDpiForWindow(handle) };
    let new = scale(dpi.max(96), percent, screen(handle));
    if (new - window.scale_factor()).abs() < 0.001 {
        return false;
    }
    let now = window.size();
    let _ = window.dispatch_event_with_result(WindowEvent::ScaleFactorChanged { scale_factor: new });
    let _ = window.dispatch_event_with_result(WindowEvent::Resized { size: now.to_logical(new) });
    // Not left to Slint: it would ask for a size in Windows' scale, not this one.
    let room = room(now, new);
    if room != now {
        window.set_size(room);
    }
    true
}

fn handle(window: &Window) -> Option<HWND> {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    match window.window_handle().window_handle().ok()?.as_raw() {
        RawWindowHandle::Win32(h) => Some(HWND(h.hwnd.get() as *mut _)),
        _ => None,
    }
}

fn screen(window: HWND) -> (f32, f32) {
    let mut info = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
    // SAFETY: `info` says its own size and outlives the call.
    let known = unsafe { GetMonitorInfoW(MonitorFromWindow(window, MONITOR_DEFAULTTONEAREST), &mut info) }.as_bool();
    if !known {
        return (f32::MAX, f32::MAX);
    }
    let r = info.rcWork;
    ((r.right - r.left) as f32, (r.bottom - r.top) as f32)
}

/// "Make text bigger" in Windows' settings, in percent.
pub fn windows_size() -> u16 {
    let (mut percent, mut size) = (0u32, 4u32);
    // SAFETY: a DWORD is asked for and there is room for one.
    let found = unsafe {
        let value = (&raw mut percent).cast();
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!("Software\\Microsoft\\Accessibility"),
            w!("TextScaleFactor"),
            RRF_RT_REG_DWORD,
            None,
            Some(value),
            Some(&mut size),
        )
    };
    if found.is_ok() {
        percent.clamp(100, 225) as u16
    } else {
        100
    }
}

/// Whether one of Windows' contrast themes is on.
pub fn windows_contrast() -> bool {
    let size = size_of::<HIGHCONTRASTW>() as u32;
    let mut theme = HIGHCONTRASTW { cbSize: size, ..Default::default() };
    // SAFETY: `theme` says its own size and outlives the call.
    let asked =
        unsafe { SystemParametersInfoW(SPI_GETHIGHCONTRAST, size, Some((&raw mut theme).cast()), SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0)) };
    asked.is_ok() && theme.dwFlags.contains(HCF_HIGHCONTRASTON)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_step_to_the_next_and_stop_at_the_ends() {
        assert_eq!(step(100, true), 110);
        assert_eq!(step(100, false), 90);
        assert_eq!(step(130, true), 150, "Windows' text size is not one of the steps");
        assert_eq!(step(130, false), 125);
        assert_eq!(step(225, true), 225);
        assert_eq!(step(80, false), 80);
        assert_eq!(step(9000, true), 225, "a settings file edited by hand");
        assert_eq!(step(0, false), 80);
    }

    #[test]
    fn the_size_multiplies_the_monitors() {
        let large = (3840.0, 2100.0);
        assert_eq!(scale(96, 100, large), 1.0);
        assert_eq!(scale(144, 100, large), 1.5);
        assert_eq!(scale(144, 200, large), 3.0);
        assert_eq!(scale(96, 80, large), 0.8);
    }

    #[test]
    fn a_window_grows_only_when_the_layout_no_longer_fits() {
        let now = PhysicalSize::new(1100, 720);
        assert_eq!(room(now, 1.5), now);
        assert_eq!(room(now, 1.75), PhysicalSize::new(1122, 720));
        assert_eq!(room(now, 2.25), PhysicalSize::new(1442, 812));
    }

    #[test]
    fn the_smallest_window_still_fits_on_the_screen() {
        let laptop = (1366.0, 728.0);
        assert_eq!(scale(96, 225, laptop), 728.0 / 400.0);
        assert_eq!(scale(96, 150, laptop), 1.5);
        assert_eq!(scale(192, 150, laptop), 2.0, "never smaller than Windows draws it");
    }
}
