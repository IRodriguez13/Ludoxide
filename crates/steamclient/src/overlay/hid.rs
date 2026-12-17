//! Games that read a PlayStation controller themselves, from its HID device
//! (Unity, SDL, the ones with built-in support): while the overlay is open
//! its reports say that nobody touches it. `input.rs` points the game's
//! imports of `ReadFile` and `GetOverlappedResult` here.

use super::sony;
use std::ffi::c_void;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use windows::Win32::Devices::HumanInterfaceDevice::{HIDD_ATTRIBUTES, HidD_GetAttributes};
use windows::Win32::Foundation::{ERROR_IO_INCOMPLETE, GetLastError, HANDLE, SetLastError};
use windows::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
use windows::core::{BOOL, s, w};

type ReadFileFn = unsafe extern "system" fn(HANDLE, *mut u8, u32, *mut u32, *mut c_void) -> BOOL;
type ResultFn = unsafe extern "system" fn(HANDLE, *mut c_void, *mut u32, BOOL) -> BOOL;

static READ_FILE: AtomicUsize = AtomicUsize::new(0);
static RESULT: AtomicUsize = AtomicUsize::new(0);

/// The longest report is 547 bytes; games that don't ask give a bit more.
const LONGEST: u32 = 1024;

/// Where short reads in progress put their data, by their OVERLAPPED.
static READING: Mutex<Vec<(usize, usize)>> = Mutex::new(Vec::new());

/// The functions to replace, with ours.
pub fn hooks() -> Vec<(usize, usize)> {
    let Ok(kernel32) = (unsafe { GetModuleHandleW(w!("kernel32.dll")) }) else { return Vec::new() };
    let all = [(s!("ReadFile"), &READ_FILE, read_file as *const () as usize), (s!("GetOverlappedResult"), &RESULT, overlapped_result as *const () as usize)];
    all.into_iter()
        .filter_map(|(name, slot, ours)| {
            let real = unsafe { GetProcAddress(kernel32, name) }? as usize;
            slot.store(real, Ordering::Release);
            Some((real, ours))
        })
        .collect()
}

unsafe extern "system" fn read_file(file: HANDLE, buffer: *mut u8, len: u32, read: *mut u32, overlapped: *mut c_void) -> BOOL {
    let real: ReadFileFn = unsafe { std::mem::transmute(READ_FILE.load(Ordering::Acquire)) };
    // Before the read: its error code must be the last one.
    if !overlapped.is_null() {
        reading(overlapped as usize, (len <= LONGEST).then_some(buffer as usize));
    }
    let ok = unsafe { real(file, buffer, len, read, overlapped) };
    if ok.as_bool() && len <= LONGEST && super::pad::paused() {
        unsafe { let_go(file, buffer, read.as_ref().copied().unwrap_or(len).min(len)) };
    }
    ok
}

unsafe extern "system" fn overlapped_result(file: HANDLE, overlapped: *mut c_void, done: *mut u32, wait: BOOL) -> BOOL {
    let real: ResultFn = unsafe { std::mem::transmute(RESULT.load(Ordering::Acquire)) };
    let ok = unsafe { real(file, overlapped, done, wait) };
    if !ok.as_bool() {
        let why = unsafe { GetLastError() };
        if why != ERROR_IO_INCOMPLETE {
            // Cancelled or unplugged: its buffer may be gone by the next time.
            reading(overlapped as usize, None);
        }
        // The game's next question.
        unsafe { SetLastError(why) };
    } else if let (Some(buffer), Some(n)) = (reading(overlapped as usize, None), unsafe { done.as_ref() })
        && super::pad::paused()
    {
        unsafe { let_go(file, buffer as *mut u8, *n) };
    }
    ok
}

/// Replace what's known of a read (by its OVERLAPPED); returns what was.
fn reading(overlapped: usize, buffer: Option<usize>) -> Option<usize> {
    let mut all = READING.lock().unwrap_or_else(|e| e.into_inner());
    let old = all.iter().position(|(o, _)| *o == overlapped).map(|i| all.swap_remove(i).1);
    if let Some(b) = buffer {
        // Some programs wait for their reads in other ways and never ask.
        if all.len() >= 64 {
            all.remove(0);
        }
        all.push((overlapped, b));
    }
    old
}

/// If `file` is a PlayStation controller, make its report neutral.
///
/// SAFETY: `n` bytes were just read from `file` into `buffer`.
unsafe fn let_go(file: HANDLE, buffer: *mut u8, n: u32) {
    let mut about = HIDD_ATTRIBUTES { Size: size_of::<HIDD_ATTRIBUTES>() as u32, ..Default::default() };
    if buffer.is_null() || !(2..=LONGEST).contains(&n) || !unsafe { HidD_GetAttributes(file, &mut about) } {
        return;
    }
    if let Some(model) = sony::model(about.VendorID, about.ProductID) {
        sony::let_go(model, unsafe { std::slice::from_raw_parts_mut(buffer, n as usize) });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remembers_reads_in_progress() {
        assert_eq!(reading(0x10, Some(1)), None);
        assert_eq!(reading(0x10, Some(2)), Some(1));
        assert_eq!(reading(0x10, None), Some(2));
        assert_eq!(reading(0x10, None), None);
        for i in 0..200 {
            reading(0x1000 + i, Some(i));
        }
        assert!(READING.lock().unwrap().len() <= 64);
        assert_eq!(reading(0x1000 + 199, None), Some(199));
    }
}
