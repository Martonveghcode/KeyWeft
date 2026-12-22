#![cfg_attr(not(test), windows_subsystem = "windows")]

mod backdrop;
mod config;
mod dialogs;
mod hid;
mod import;
mod layout;
mod launch;
mod runtime;
mod ui;
mod view;

use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;

fn wide(value: impl AsRef<OsStr>) -> Vec<u16> {
    value.as_ref().encode_wide().chain([0]).collect()
}

fn main() {
    if let Err(error) = ui::run() {
        use windows_sys::Win32::UI::WindowsAndMessaging::{MB_ICONERROR, MessageBoxW};
        unsafe {
            MessageBoxW(
                std::ptr::null_mut(),
                wide(error.to_string()).as_ptr(),
                wide("KeyWeft").as_ptr(),
                MB_ICONERROR,
            );
        }
    }
}
