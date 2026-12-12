use crate::{config::Color, wide};
use std::{ffi::OsString, os::windows::ffi::OsStringExt, path::PathBuf, ptr::null_mut};
use windows_sys::Win32::{
    Foundation::{HWND, POINT},
    System::Com::CoTaskMemFree,
    UI::{Controls::Dialogs::*, Shell::*, WindowsAndMessaging::*},
};

pub fn from_colorref(raw: u32) -> Color {
    let [r, g, b, _] = raw.to_le_bytes();
    [r, g, b]
}

pub fn colorref(color: Color) -> u32 {
    u32::from_le_bytes([color[0], color[1], color[2], 0])
}

pub fn color(window: HWND, current: Color, custom: &mut [u32; 16]) -> Option<Color> {
    let mut settings = CHOOSECOLORW {
        lStructSize: std::mem::size_of::<CHOOSECOLORW>() as u32,
        hwndOwner: window,
        rgbResult: colorref(current),
        lpCustColors: custom.as_mut_ptr(),
        Flags: CC_RGBINIT | CC_FULLOPEN,
        ..CHOOSECOLORW::default()
    };
    (unsafe { ChooseColorW(&mut settings) } != 0).then(|| from_colorref(settings.rgbResult))
}

pub enum Files {
    Backup,
    Synapse,
    Chroma,
    Executable,
    Any,
}

pub fn file(window: HWND, files: Files, save: bool) -> Result<Option<PathBuf>, String> {
    let (label, pattern, title) = match files {
        Files::Backup if save => ("KeyWeft backup", "*.json", "Back up all profiles"),
        Files::Backup => ("KeyWeft backup", "*.json", "Restore an KeyWeft backup"),
        Files::Synapse => (
            "Razer Synapse 4 profile",
            "*.synapse4",
            "Import a Synapse 4 profile",
        ),
        Files::Chroma => (
            "Razer Chroma Studio lighting",
            "*.ChromaEffects",
            "Import Chroma Studio lighting",
        ),
        Files::Executable => ("Windows executable", "*.exe", "Assign an executable"),
        Files::Any => ("All files", "*.*", "Assign a file"),
    };
    let filter = wide(format!(
        "{label} ({pattern})\0{pattern}\0All files (*.*)\0*.*\0"
    ));
    let title = wide(title);
    let extension = wide("json");
    let mut name = vec![0u16; 32768];
    if save {
        let suggested = wide("KeyWeft-backup.json");
        name[..suggested.len()].copy_from_slice(&suggested);
    }
    let mut picker = OPENFILENAMEW {
        lStructSize: std::mem::size_of::<OPENFILENAMEW>() as u32,
        hwndOwner: window,
        lpstrFilter: filter.as_ptr(),
        nFilterIndex: 1,
        lpstrFile: name.as_mut_ptr(),
        nMaxFile: name.len() as u32,
        lpstrTitle: title.as_ptr(),
        lpstrDefExt: if save {
            extension.as_ptr()
        } else {
            std::ptr::null()
        },
        Flags: OFN_EXPLORER
            | OFN_PATHMUSTEXIST
            | OFN_NOCHANGEDIR
            | if save {
                OFN_OVERWRITEPROMPT
            } else {
                OFN_FILEMUSTEXIST
            },
        ..OPENFILENAMEW::default()
    };
    let result = unsafe {
        if save {
            GetSaveFileNameW(&mut picker)
        } else {
            GetOpenFileNameW(&mut picker)
        }
    };
    if result == 0 {
        let code = unsafe { CommDlgExtendedError() };
        return if code == 0 {
            Ok(None)
        } else {
            Err(format!("Windows file picker failed ({code:04X})"))
        };
    }
    let end = name.iter().position(|&n| n == 0).unwrap_or(name.len());
    Ok(Some(PathBuf::from(OsString::from_wide(&name[..end]))))
}

pub fn folder(window: HWND, current: Option<&std::path::Path>) -> Option<PathBuf> {
    unsafe extern "system" fn initialize(window: HWND, msg: u32, _: isize, initial: isize) -> i32 {
        if msg == BFFM_INITIALIZED && initial != 0 {
            unsafe { SendMessageW(window, BFFM_SETSELECTIONW, 1, initial) };
        }
        0
    }

    let title = wide("Choose a folder for complete automatic profile backups.");
    let mut display = [0; 260];
    let initial = current.map(wide);
    let browse = BROWSEINFOW {
        hwndOwner: window,
        pszDisplayName: display.as_mut_ptr(),
        lpszTitle: title.as_ptr(),
        ulFlags: BIF_RETURNONLYFSDIRS | BIF_NEWDIALOGSTYLE | BIF_EDITBOX,
        lpfn: Some(initialize),
        lParam: initial.as_ref().map_or(0, |path| path.as_ptr() as isize),
        ..BROWSEINFOW::default()
    };
    unsafe {
        let item = SHBrowseForFolderW(&browse);
        if item.is_null() {
            return None;
        }
        let mut path = vec![0u16; 32768];
        let success = SHGetPathFromIDListEx(item, path.as_mut_ptr(), path.len() as u32, 0) != 0;
        CoTaskMemFree(item.cast());
        let end = path.iter().position(|&n| n == 0)?;
        success.then(|| PathBuf::from(OsString::from_wide(&path[..end])))
    }
}

pub fn menu(window: HWND, choices: impl IntoIterator<Item = (u32, String)>) -> u32 {
    unsafe {
        let menu = CreatePopupMenu();
        if menu.is_null() {
            return 0;
        }
        for (command, label) in choices {
            if command == 0 {
                AppendMenuW(menu, MF_SEPARATOR, 0, std::ptr::null());
            } else {
                AppendMenuW(
                    menu,
                    MF_STRING,
                    command as usize,
                    wide(label.replace('&', "&&")).as_ptr(),
                );
            }
        }
        let mut at = POINT::default();
        GetCursorPos(&mut at);
        SetForegroundWindow(window);
        let command = TrackPopupMenu(
            menu,
            TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON,
            at.x,
            at.y,
            0,
            window,
            null_mut(),
        );
        DestroyMenu(menu);
        PostMessageW(window, WM_NULL, 0, 0);
        command as u32
    }
}
