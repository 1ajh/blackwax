//! The audio outputs Windows has now.

use windows::Win32::Devices::FunctionDiscovery::PKEY_Device_FriendlyName;
use windows::Win32::Media::Audio::{eRender, IMMDeviceEnumerator, MMDeviceEnumerator, DEVICE_STATE_ACTIVE};
use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CoTaskMemFree, CLSCTX_ALL, COINIT_MULTITHREADED, STGM_READ};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Output {
    /// Windows' endpoint id, what the engine is told.
    pub id: String,
    pub name: String,
}

/// Every connected output. Call it off the UI thread: Windows can take a while to answer.
pub fn list() -> windows::core::Result<Vec<Output>> {
    // SAFETY: plain COM calls on interfaces held here; the id string is copied, then freed once.
    unsafe {
        // Already set up on this thread, one way or the other, is as good.
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let all: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        let found = all.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE)?;
        let mut out = Vec::new();
        for i in 0..found.GetCount()? {
            let device = found.Item(i)?;
            let raw = device.GetId()?;
            let id = raw.to_string().unwrap_or_default();
            CoTaskMemFree(Some(raw.0.cast()));
            let name = device.OpenPropertyStore(STGM_READ)?.GetValue(&PKEY_Device_FriendlyName)?.to_string();
            out.push(Output { id, name });
        }
        Ok(out)
    }
}
