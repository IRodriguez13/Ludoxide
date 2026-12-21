//! Finding the controllers and reading their reports, on Windows.

use super::{Model, State, model_at};
use std::fs::File;
use std::io::{self, Read};
use std::os::windows::io::AsRawHandle;
use windows::Win32::Devices::HumanInterfaceDevice::HidD_FlushQueue;
use windows::Win32::Foundation::HANDLE;
use windows::Win32::UI::Input::{GetRawInputDeviceInfoW, GetRawInputDeviceList, RAWINPUTDEVICELIST, RIDI_DEVICENAME, RIM_TYPEHID};

/// An open controller.
pub struct Pad {
    file: File,
    model: Model,
    /// Windows wants room for the longest report (547 bytes over Bluetooth).
    report: [u8; 1024],
}

impl Pad {
    pub fn open(path: &str, model: Model) -> io::Result<Self> {
        Ok(Self { file: File::open(path)?, model, report: [0; 1024] })
    }

    /// Wait for its next report. `None`: one that isn't about the buttons.
    /// An error: it was unplugged.
    pub fn read(&mut self) -> io::Result<Option<State>> {
        let n = self.file.read(&mut self.report)?;
        Ok(State::parse(self.model, &self.report[..n]))
    }

    /// Forget the reports waiting to be read, so the next one is what's held now.
    pub fn skip_old(&self) {
        // SAFETY: the handle is open for as long as `file` is.
        let _ = unsafe { HidD_FlushQueue(HANDLE(self.file.as_raw_handle())) };
    }
}

/// The path and model of every controller that's connected.
pub fn connected() -> impl Iterator<Item = (String, Model)> {
    hid_paths().into_iter().filter_map(|path| model_at(&path).map(|model| (path, model)))
}

/// The path of every HID device.
pub(crate) fn hid_paths() -> Vec<String> {
    let size = size_of::<RAWINPUTDEVICELIST>() as u32;
    let mut n = 0u32;
    // SAFETY: each call writes at most the length it's given, into a buffer
    // of that length.
    unsafe {
        GetRawInputDeviceList(None, &mut n, size);
        let mut list = vec![RAWINPUTDEVICELIST::default(); n as usize];
        let got = GetRawInputDeviceList(Some(list.as_mut_ptr()), &mut n, size);
        if got == u32::MAX {
            return Vec::new();
        }
        list.truncate(got as usize);
        list.iter()
            .filter(|d| d.dwType == RIM_TYPEHID)
            .filter_map(|d| {
                let mut name = [0u16; 512];
                let mut len = name.len() as u32;
                let got = GetRawInputDeviceInfoW(Some(d.hDevice), RIDI_DEVICENAME, Some(name.as_mut_ptr().cast()), &mut len);
                (got != u32::MAX).then(|| String::from_utf16_lossy(&name[..(got as usize).min(name.len())]).trim_end_matches('\0').to_string())
            })
            .collect()
    }
}
