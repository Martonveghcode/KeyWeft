use crate::{config::Binding, wide};
use std::{
    collections::HashMap,
    ffi::OsString,
    io,
    mem::size_of,
    os::windows::ffi::OsStringExt,
    path::{Path, PathBuf},
    process::Command,
    ptr::null_mut,
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Foundation::{CloseHandle, HWND, LPARAM},
    Graphics::Dwm::{DWMWA_CLOAKED, DwmGetWindowAttribute},
    System::{
        Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize},
        Threading::{
            GetProcessId, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
            QueryFullProcessImageNameW,
        },
    },
    UI::{
        Input::KeyboardAndMouse::{
            GetAsyncKeyState, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_KEYUP,
            SendInput, VK_CONTROL, VK_LWIN, VK_MENU, VK_RWIN, VK_SHIFT,
        },
        Shell::{
            ASSOCF_IS_PROTOCOL, ASSOCSTR_EXECUTABLE, AssocQueryStringW, SEE_MASK_NOASYNC,
            SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW, ShellExecuteExW,
        },
        WindowsAndMessaging::*,
    },
};

pub const POLL_INTERVAL: Duration = Duration::from_millis(50);
const REUSE_DELAY: Duration = Duration::from_millis(900);
const LAUNCH_TIMEOUT: Duration = Duration::from_secs(5);

pub struct PendingLaunch {
    origin: HWND,
    before: HashMap<HWND, Window>,
    process_id: Option<u32>,
    executable: Option<PathBuf>,
    started: Instant,
    tried_alt: bool,
}

struct Window {
    handle: HWND,
    process_id: u32,
    title: Vec<u16>,
}

pub fn open(binding: &Binding, origin: HWND) -> io::Result<PendingLaunch> {
    let before = windows().into_iter().map(|w| (w.handle, w)).collect();
    let (process_id, executable) = match binding {
        Binding::Executable(path) => {
            let path = Path::new(path);
            let mut command = Command::new(path);
            if let Some(directory) = path.parent() {
                command.current_dir(directory);
            }
            (Some(command.spawn()?.id()), Some(path.to_path_buf()))
        }
        Binding::File(path) => {
            if !Path::new(path).is_file() {
                return Err(io::Error::new(
                    io::ErrorKind::NotFound,
                    "Assigned file could not be found",
                ));
            }
            shell_open(path, false)?
        }
        Binding::Website(url) => shell_open(url, true)?,
        Binding::Text(_) => unreachable!("text assignments are handled by the keyboard worker"),
    };
    Ok(PendingLaunch {
        origin,
        before,
        process_id,
        executable,
        started: Instant::now(),
        tried_alt: false,
    })
}

fn shell_open(target: &str, website: bool) -> io::Result<(Option<u32>, Option<PathBuf>)> {
    // Shell verbs can dispatch to a running application without returning a process handle.
    let status = unsafe { CoInitializeEx(null_mut(), COINIT_APARTMENTTHREADED as u32) };
    let verb = wide("open");
    let path = wide(target);
    let executable = associated_executable(target, website, &verb);
    let mut launch = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOASYNC | SEE_MASK_NOCLOSEPROCESS,
        lpVerb: verb.as_ptr(),
        lpFile: path.as_ptr(),
        nShow: SW_SHOWNORMAL,
        ..Default::default()
    };
    let result = if unsafe { ShellExecuteExW(&mut launch) } != 0 {
        let process_id = if launch.hProcess.is_null() {
            None
        } else {
            let id = unsafe { GetProcessId(launch.hProcess) };
            unsafe { CloseHandle(launch.hProcess) };
            (id != 0).then_some(id)
        };
        Ok((process_id, executable))
    } else {
        Err(io::Error::last_os_error())
    };
    if status >= 0 {
        unsafe { CoUninitialize() };
    }
    result
}

fn associated_executable(target: &str, website: bool, verb: &[u16]) -> Option<PathBuf> {
    let (association, flags) = if website {
        (wide(target.split_once(':')?.0), ASSOCF_IS_PROTOCOL)
    } else {
        let mut extension = OsString::from(".");
        extension.push(Path::new(target).extension()?);
        (wide(extension), 0)
    };
    let mut executable = vec![0; 32768];
    let mut length = executable.len() as u32;
    let status = unsafe {
        AssocQueryStringW(
            flags,
            ASSOCSTR_EXECUTABLE,
            association.as_ptr(),
            verb.as_ptr(),
            executable.as_mut_ptr(),
            &mut length,
        )
    };
    (status == 0 && length > 1)
        .then(|| PathBuf::from(OsString::from_wide(&executable[..length as usize - 1])))
}

impl PendingLaunch {
    pub fn finished(&mut self) -> bool {
        let elapsed = self.started.elapsed();
        if elapsed >= LAUNCH_TIMEOUT || (self.process_id.is_none() && self.executable.is_none()) {
            return true;
        }

        let foreground = unsafe { GetForegroundWindow() };
        let candidates = windows();
        // Shell activation can briefly foreground an untitled helper window.
        // Leave focus alone once a regular window has taken the foreground.
        if foreground != self.origin && candidates.iter().any(|w| w.handle == foreground) {
            return true;
        }
        let mut matches_executable = HashMap::new();
        let mut best = None;
        for window in candidates {
            let launched_process = self.process_id == Some(window.process_id);
            let matches = launched_process
                || self.executable.as_ref().is_some_and(|expected| {
                    *matches_executable
                        .entry(window.process_id)
                        .or_insert_with(|| {
                            process_executable(window.process_id).is_some_and(|path| {
                                path.as_os_str().eq_ignore_ascii_case(expected.as_os_str())
                            })
                        })
                });
            if !matches {
                continue;
            }
            let priority = match self.before.get(&window.handle) {
                Some(old) if old.process_id == window.process_id => {
                    if old.title != window.title {
                        2
                    } else if elapsed >= REUSE_DELAY {
                        1
                    } else {
                        continue;
                    }
                }
                _ if launched_process => 4,
                _ => 3,
            };
            if best.is_none_or(|(rank, _)| priority > rank) {
                best = Some((priority, window.handle));
            }
        }
        let Some((_, target)) = best else {
            return false;
        };
        if unsafe { GetForegroundWindow() } != foreground {
            return true;
        }
        if target == foreground {
            return true;
        }
        unsafe {
            if IsIconic(target) != 0 {
                ShowWindowAsync(target, SW_RESTORE);
            }
            if SetForegroundWindow(target) != 0 {
                return GetForegroundWindow() == target;
            }
        }

        // A swallowed shortcut may leave foreground permission with the previous app.
        // Try an Alt tap once, after finding the target and with modifiers released.
        if !self.tried_alt
            && [VK_MENU, VK_CONTROL, VK_SHIFT, VK_LWIN, VK_RWIN]
                .into_iter()
                .all(|key| unsafe { GetAsyncKeyState(i32::from(key)) >= 0 })
        {
            self.tried_alt = true;
            let input = [0, KEYEVENTF_KEYUP].map(|flags| INPUT {
                r#type: INPUT_KEYBOARD,
                Anonymous: INPUT_0 {
                    ki: KEYBDINPUT {
                        wVk: VK_MENU,
                        dwFlags: flags,
                        ..Default::default()
                    },
                },
            });
            unsafe {
                SendInput(
                    input.len() as u32,
                    input.as_ptr(),
                    size_of::<INPUT>() as i32,
                )
            };
        }
        false
    }
}

fn process_executable(id: u32) -> Option<PathBuf> {
    let process = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, id) };
    if process.is_null() {
        return None;
    }
    let mut path = vec![0; 32768];
    let mut length = path.len() as u32;
    let found = unsafe { QueryFullProcessImageNameW(process, 0, path.as_mut_ptr(), &mut length) };
    unsafe { CloseHandle(process) };
    (found != 0).then(|| PathBuf::from(OsString::from_wide(&path[..length as usize])))
}

fn windows() -> Vec<Window> {
    unsafe extern "system" fn collect(window: HWND, data: LPARAM) -> i32 {
        let mut cloaked = 0u32;
        if unsafe {
            IsWindowVisible(window) == 0
                || GetWindowLongW(window, GWL_EXSTYLE) as u32
                    & (WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE)
                    != 0
                || (DwmGetWindowAttribute(
                    window,
                    DWMWA_CLOAKED as u32,
                    (&mut cloaked as *mut u32).cast(),
                    size_of::<u32>() as u32,
                ) == 0
                    && cloaked != 0)
        } {
            return 1;
        }
        let mut title = [0; 512];
        let length = unsafe { GetWindowTextW(window, title.as_mut_ptr(), title.len() as i32) };
        let mut process_id = 0;
        unsafe { GetWindowThreadProcessId(window, &mut process_id) };
        if length > 0 && process_id != 0 {
            unsafe { &mut *(data as *mut Vec<Window>) }.push(Window {
                handle: window,
                process_id,
                title: title[..length as usize].to_vec(),
            });
        }
        1
    }

    let mut windows = Vec::new();
    unsafe { EnumWindows(Some(collect), &mut windows as *mut Vec<Window> as LPARAM) };
    windows
}
