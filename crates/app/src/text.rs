//! Text is smoothed the way Windows is set to: ClearType or plain grey.

use slint::platform::software_renderer::{set_text_smoothing, TextSmoothing};
use windows::Win32::UI::WindowsAndMessaging::{
    SystemParametersInfoW, SPI_GETFONTSMOOTHING, SPI_GETFONTSMOOTHINGORIENTATION, SPI_GETFONTSMOOTHINGTYPE, SYSTEM_PARAMETERS_INFO_ACTION,
    SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS,
};

const CLEARTYPE: u32 = 2;
const BLUE_FIRST: u32 = 0;

/// Call on the UI thread before the window is made.
pub fn follow_windows() {
    set_text_smoothing(choose(ask(SPI_GETFONTSMOOTHING), ask(SPI_GETFONTSMOOTHINGTYPE), ask(SPI_GETFONTSMOOTHINGORIENTATION)));
}

fn choose(on: Option<u32>, kind: Option<u32>, order: Option<u32>) -> TextSmoothing {
    match (on, kind, order) {
        (Some(1..), Some(CLEARTYPE), Some(BLUE_FIRST)) => TextSmoothing::Bgr,
        (Some(1..), Some(CLEARTYPE), _) => TextSmoothing::Rgb,
        _ => TextSmoothing::Grey,
    }
}

fn ask(what: SYSTEM_PARAMETERS_INFO_ACTION) -> Option<u32> {
    let mut value = 0u32;
    // SAFETY: each of the three questions above writes one 32-bit number.
    unsafe { SystemParametersInfoW(what, 0, Some((&raw mut value).cast()), SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0)) }.ok()?;
    Some(value)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cleartype_is_used_only_where_windows_uses_it() {
        assert_eq!(choose(Some(1), Some(2), Some(1)), TextSmoothing::Rgb);
        assert_eq!(choose(Some(1), Some(2), Some(0)), TextSmoothing::Bgr);
        assert_eq!(choose(Some(1), Some(1), Some(1)), TextSmoothing::Grey, "standard smoothing");
        assert_eq!(choose(Some(0), Some(2), Some(1)), TextSmoothing::Grey, "smoothing is off");
        assert_eq!(choose(None, None, None), TextSmoothing::Grey);
    }
}
