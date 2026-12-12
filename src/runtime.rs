use crate::{
    config::{Binding, Profile},
    hid::{Frame, Keyboard},
    layout::{MEDIA, PAUSE},
    wide,
};
use std::{
    cell::RefCell,
    collections::BTreeMap,
    io,
    mem::size_of,
    path::Path,
    process::Command,
    ptr::null_mut,
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicBool, AtomicU32, Ordering},
        mpsc::{self, Receiver, Sender, SyncSender},
    },
    thread,
};
use windows_sys::Win32::{
    Foundation::{HWND, LPARAM, LRESULT, WPARAM},
    System::Threading::{GetCurrentProcessId, GetCurrentThreadId},
    UI::{Input::KeyboardAndMouse::*, Shell::ShellExecuteW, WindowsAndMessaging::*},
};

pub const WM_WORKER: u32 = WM_APP + 2;
static INPUT_CONTEXT: OnceLock<InputContext> = OnceLock::new();
type Bindings = BTreeMap<u16, Binding>;

thread_local! {
    static KEY_STATE: RefCell<KeyState> = const { RefCell::new(KeyState {
        down: [false; 1024],
        suppressed: [false; 1024],
        held: None,
        generation: 0,
    }) };
}

struct KeyState {
    down: [bool; 1024],
    suppressed: [bool; 1024],
    held: Option<u16>,
    generation: u32,
}

pub enum Status {
    Hardware {
        connected: bool,
        firmware: Option<(u8, u8)>,
        lighting: Result<bool, String>,
    },
    AssignmentError(String),
}

struct InputContext {
    mappings: Arc<Mutex<LayerBindings>>,
    connected: Arc<AtomicBool>,
    generation: Arc<AtomicU32>,
    enabled: AtomicBool,
    actions: SyncSender<(Binding, usize)>,
    lighting: Sender<LightingRequest>,
}

pub struct Runtime {
    mappings: Arc<Mutex<LayerBindings>>,
    lighting: Sender<LightingRequest>,
    pub status: Receiver<Status>,
    hook_thread: u32,
}

enum LightingRequest {
    Profile(Box<LayerFrames>),
    Held(Option<u16>),
    Reconnect,
}

#[derive(Default, PartialEq, Eq)]
struct LayerBindings {
    trigger: Option<u16>,
    base: Bindings,
    shifted: Bindings,
}

impl LayerBindings {
    fn binding(&self, scan: u16, held: Option<u16>) -> Option<&Binding> {
        held.filter(|&key| Some(key) == self.trigger)
            .and_then(|_| self.shifted.get(&scan))
            .or_else(|| self.base.get(&scan))
    }
}

#[derive(Default)]
struct LayerFrames {
    trigger: Option<u16>,
    base: Option<Frame>,
    shifted: Option<Frame>,
}

impl Runtime {
    pub fn start(window: HWND) -> io::Result<Self> {
        let window = window as usize;
        let (status_tx, status) = mpsc::channel();
        let notify = move |event| {
            let _ = status_tx.send(event);
            unsafe { PostMessageW(window as HWND, WM_WORKER, 0, 0) };
        };
        let (light_tx, light_rx) = mpsc::channel();
        let (action_tx, action_rx) = mpsc::sync_channel(64);
        let connected = Arc::new(AtomicBool::new(false));
        let generation = Arc::new(AtomicU32::new(0));
        let input_mappings = Arc::new(Mutex::new(LayerBindings::default()));
        INPUT_CONTEXT
            .set(InputContext {
                mappings: Arc::clone(&input_mappings),
                connected: Arc::clone(&connected),
                generation: Arc::clone(&generation),
                enabled: AtomicBool::new(true),
                actions: action_tx,
                lighting: light_tx.clone(),
            })
            .map_err(|_| io::Error::other("Assignment worker already exists"))?;
        let lighting_notify = notify.clone();
        thread::Builder::new()
            .name("keyboard-lighting".into())
            .spawn(move || {
                lighting_worker(light_rx, connected, generation, lighting_notify);
            })?;
        thread::Builder::new()
            .name("key-actions".into())
            .spawn(move || {
                while let Ok((binding, target)) = action_rx.recv() {
                    if let Err(error) = execute(&binding, target as HWND) {
                        notify(Status::AssignmentError(error.to_string()));
                    }
                }
            })?;
        let (ready_tx, ready_rx) = mpsc::sync_channel(1);
        thread::Builder::new()
            .name("keyboard-input".into())
            .spawn(move || unsafe {
                let mut msg = MSG::default();
                PeekMessageW(&mut msg, null_mut(), 0, 0, PM_NOREMOVE);
                let hook = SetWindowsHookExW(WH_KEYBOARD_LL, Some(key_hook), null_mut(), 0);
                let result = if hook.is_null() {
                    Err(io::Error::last_os_error())
                } else {
                    Ok(GetCurrentThreadId())
                };
                let _ = ready_tx.send(result);
                if !hook.is_null() {
                    while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
                        TranslateMessage(&msg);
                        DispatchMessageW(&msg);
                    }
                    UnhookWindowsHookEx(hook);
                }
            })?;
        let hook_thread = ready_rx.recv().map_err(io::Error::other)??;
        Ok(Self {
            mappings: input_mappings,
            lighting: light_tx,
            status,
            hook_thread,
        })
    }

    pub fn profile(&self, profile: &Profile) {
        let trigger = profile.hypershift.hold_key();
        if let Ok(mut active) = self.mappings.lock() {
            *active = LayerBindings {
                trigger,
                base: profile.bindings.clone(),
                shifted: profile.hypershift.bindings.clone(),
            };
            let lighting = !profile.lights.is_empty()
                || (trigger.is_some() && !profile.hypershift.lights.is_empty());
            let _ = self
                .lighting
                .send(LightingRequest::Profile(Box::new(LayerFrames {
                    trigger,
                    base: lighting.then(|| profile.frame(false)),
                    shifted: (lighting && trigger.is_some()).then(|| profile.frame(true)),
                })));
        }
    }

    pub fn reconnect(&self) {
        let _ = self.lighting.send(LightingRequest::Reconnect);
    }

    pub fn pause_assignments(paused: bool) {
        if let Some(context) = INPUT_CONTEXT.get() {
            context.enabled.store(!paused, Ordering::Relaxed);
        }
    }
}

impl Drop for Runtime {
    fn drop(&mut self) {
        unsafe { PostThreadMessageW(self.hook_thread, WM_QUIT, 0, 0) };
    }
}

fn lighting_worker(
    rx: Receiver<LightingRequest>,
    connected: Arc<AtomicBool>,
    generation: Arc<AtomicU32>,
    notify: impl Fn(Status),
) {
    let mut frames = Box::<LayerFrames>::default();
    let mut held = None;
    let mut last_frame = None;
    let mut previously_set = false;
    while let Ok(request) = rx.recv() {
        let mut force = !connected.load(Ordering::Relaxed);
        for request in std::iter::once(request).chain(rx.try_iter()) {
            match request {
                LightingRequest::Profile(profile) => frames = profile,
                LightingRequest::Held(key) => held = key,
                LightingRequest::Reconnect => force = true,
            }
        }
        let desired = if held.is_some() && held == frames.trigger {
            frames.shifted
        } else {
            frames.base
        };
        let frame = desired.or_else(|| previously_set.then(Frame::default));
        if !force && frame == last_frame {
            continue;
        }
        let keyboard = Keyboard::open();
        if connected.swap(keyboard.is_ok(), Ordering::Relaxed) && keyboard.is_err() {
            generation.fetch_add(1, Ordering::Relaxed);
            held = None;
        }
        let firmware = keyboard
            .as_ref()
            .ok()
            .and_then(|device| device.identify().ok());
        let lighting = keyboard.and_then(|keyboard| {
            if let Some(frame) = frame {
                keyboard.apply_frame(&frame)?;
                previously_set = desired.is_some();
                return Ok(true);
            }
            Ok(false)
        });
        last_frame = if lighting.is_ok() { frame } else { None };
        notify(Status::Hardware {
            connected: connected.load(Ordering::Relaxed),
            firmware,
            lighting: lighting.map_err(|error| error.to_string()),
        });
    }
}

fn scan_code(key: &KBDLLHOOKSTRUCT) -> usize {
    match key.vkCode {
        0x13 => PAUSE as usize,
        0x90 => 69, // Windows can flag Num Lock extended.
        0x2c => 0x137,
        0xae | 0xaf | 0xb3 => MEDIA as usize + key.vkCode as usize,
        _ => (key.scanCode & 0x7f) as usize | (usize::from(key.flags & LLKHF_EXTENDED != 0) << 8),
    }
}

unsafe extern "system" fn key_hook(code: i32, w: WPARAM, l: LPARAM) -> LRESULT {
    if code >= 0
        && let Some(context) = INPUT_CONTEXT.get()
    {
        let event = unsafe { &*(l as *const KBDLLHOOKSTRUCT) };
        if should_handle(event) {
            let scan = scan_code(event);
            let handled = KEY_STATE.with_borrow_mut(|state| {
                let generation = context.generation.load(Ordering::Relaxed);
                if state.generation != generation {
                    state.generation = generation;
                    state.down.fill(false);
                    state.suppressed.fill(false);
                    state.held = None;
                }
                let up = event.flags & LLKHF_UP != 0;
                if up {
                    state.down[scan] = false;
                    if state.held == Some(scan as u16) {
                        state.held = None;
                        let _ = context.lighting.send(LightingRequest::Held(None));
                    }
                    return std::mem::take(&mut state.suppressed[scan]);
                }
                if state.down[scan] {
                    return state.suppressed[scan];
                }
                state.down[scan] = true;
                if !context.connected.load(Ordering::Relaxed)
                    || !context.enabled.load(Ordering::Relaxed)
                {
                    return false;
                }
                let Ok(active) = context.mappings.try_lock() else {
                    return false;
                };
                let trigger = active.trigger == Some(scan as u16);
                let binding = active.binding(scan as u16, state.held);
                if !trigger && binding.is_none() {
                    return false;
                }
                let foreground = unsafe { GetForegroundWindow() };
                let mut pid = 0;
                unsafe { GetWindowThreadProcessId(foreground, &mut pid) };
                if foreground.is_null() || pid == unsafe { GetCurrentProcessId() } {
                    return false;
                }
                if [VK_CONTROL, VK_MENU, VK_LWIN, VK_RWIN]
                    .into_iter()
                    .any(|key| unsafe { GetAsyncKeyState(i32::from(key)) < 0 })
                {
                    return false;
                }
                if trigger && state.held.is_none() {
                    state.held = Some(scan as u16);
                    state.suppressed[scan] = true;
                    let _ = context.lighting.send(LightingRequest::Held(state.held));
                    return true;
                }
                let Some(binding) = binding else { return false };
                if context
                    .actions
                    .try_send((binding.clone(), foreground as usize))
                    .is_ok()
                {
                    state.suppressed[scan] = true;
                    return true;
                }
                false
            });
            if handled {
                return 1;
            }
        }
    }
    unsafe { CallNextHookEx(null_mut(), code, w, l) }
}

fn should_handle(event: &KBDLLHOOKSTRUCT) -> bool {
    #[cfg(test)]
    if event.dwExtraInfo == tests::TEST_KEY {
        return true;
    }
    event.flags & LLKHF_INJECTED == 0
}

fn execute(binding: &Binding, target: HWND) -> io::Result<()> {
    match binding {
        Binding::Text(text) => insert_text(text, target),
        Binding::Executable(path) => {
            let path = Path::new(path);
            let mut command = Command::new(path);
            if let Some(directory) = path.parent() {
                command.current_dir(directory);
            }
            command.spawn().map(|_| ())
        }
        Binding::File(path) => {
            if !Path::new(path).is_file() {
                return Err(io::Error::new(
                    io::ErrorKind::NotFound,
                    "Assigned file could not be found",
                ));
            }
            shell_open(path)
        }
        Binding::Website(url) => shell_open(url),
    }
}

fn shell_open(target: &str) -> io::Result<()> {
    // File and URL handlers may use COM to dispatch registered shell verbs.
    use windows_sys::Win32::System::Com::{
        COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize,
    };
    let status = unsafe { CoInitializeEx(null_mut(), COINIT_APARTMENTTHREADED as u32) };
    let code = unsafe {
        ShellExecuteW(
            null_mut(),
            wide("open").as_ptr(),
            wide(target).as_ptr(),
            null_mut(),
            null_mut(),
            SW_SHOWNORMAL,
        )
    } as isize;
    if status >= 0 {
        unsafe { CoUninitialize() };
    }
    if code > 32 {
        Ok(())
    } else {
        Err(io::Error::other(format!(
            "Windows could not open the assigned target (shell code {code})"
        )))
    }
}

fn insert_text(text: &str, target: HWND) -> io::Result<()> {
    if unsafe { GetForegroundWindow() } != target {
        return Err(io::Error::other(
            "Text insertion was cancelled because focus changed",
        ));
    }
    let text = text.replace("\r\n", "\n").replace('\r', "\n");
    let mut inputs = Vec::with_capacity(text.len() * 2);
    for unit in text.encode_utf16() {
        let (key, scan, flags) = match unit {
            10 => (VK_RETURN, 0, 0),
            9 => (VK_TAB, 0, 0),
            _ => (0, unit, KEYEVENTF_UNICODE),
        };
        for release in [0, KEYEVENTF_KEYUP] {
            inputs.push(INPUT {
                r#type: INPUT_KEYBOARD,
                Anonymous: INPUT_0 {
                    ki: KEYBDINPUT {
                        wVk: key,
                        wScan: scan,
                        dwFlags: flags | release,
                        ..KEYBDINPUT::default()
                    },
                },
            });
        }
    }
    let count = unsafe {
        SendInput(
            inputs.len() as u32,
            inputs.as_ptr(),
            size_of::<INPUT>() as i32,
        )
    };
    if count == inputs.len() as u32 {
        Ok(())
    } else {
        Err(io::Error::other(
            "Windows did not deliver the full text. Elevated apps and secure fields can block insertion.",
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    pub(super) const TEST_KEY: usize = 0x4f4b0321;

    #[test]
    #[ignore = "requires the connected keyboard and a focused external test text box"]
    fn background_text_dispatch() {
        let target = std::env::var("OPENKEYBOARD_TEST_TEXT_WINDOW").unwrap();
        let target = unsafe { FindWindowW(std::ptr::null(), wide(target).as_ptr()) };
        assert!(!target.is_null() && unsafe { GetForegroundWindow() } == target);
        let phrase = "Standard Hypershift Standard ";
        let runtime = Runtime::start(null_mut()).unwrap();
        let path = std::env::var_os("OPENKEYBOARD_TEST_PROFILE_PATH").unwrap();
        let settings = crate::config::Config::restore(Path::new(&path)).unwrap();
        let mut profile = settings.active().clone();
        profile
            .bindings
            .insert(66, Binding::Text("Standard ".into()));
        profile.hypershift.trigger = Some(0x11d);
        profile
            .hypershift
            .bindings
            .insert(66, Binding::Text("Hypershift ".into()));
        profile.lights.insert(
            1,
            crate::config::Light {
                color: [15, 20, 25],
                brightness: 100,
            },
        );
        profile.hypershift.lights.insert(
            1,
            crate::config::Light {
                color: [150, 40, 4],
                brightness: 100,
            },
        );
        runtime.profile(&profile);
        let lighting_ack = || {
            assert!(matches!(
                runtime
                    .status
                    .recv_timeout(std::time::Duration::from_secs(3))
                    .unwrap(),
                Status::Hardware {
                    connected: true,
                    lighting: Ok(true),
                    ..
                }
            ))
        };
        lighting_ack();
        let key = |scan, flags| INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wScan: scan,
                    dwFlags: flags | KEYEVENTF_SCANCODE,
                    dwExtraInfo: TEST_KEY,
                    ..KEYBDINPUT::default()
                },
            },
        };
        let send = |events: &[INPUT]| {
            assert_eq!(
                unsafe {
                    SendInput(
                        events.len() as u32,
                        events.as_ptr(),
                        size_of::<INPUT>() as i32,
                    )
                },
                events.len() as u32
            )
        };
        let tap = || send(&[key(66, 0), key(66, 0), key(66, KEYEVENTF_KEYUP)]);
        tap();
        send(&[key(29, KEYEVENTF_EXTENDEDKEY)]);
        lighting_ack();
        tap();
        send(&[key(29, KEYEVENTF_EXTENDEDKEY | KEYEVENTF_KEYUP)]);
        lighting_ack();
        tap();
        if let Ok(Status::AssignmentError(error)) = runtime
            .status
            .recv_timeout(std::time::Duration::from_millis(300))
        {
            panic!("{error}");
        }
        let mut result = [0u16; 128];
        let mut child = unsafe { GetWindow(target, GW_CHILD) };
        while !child.is_null() {
            let length = unsafe {
                SendMessageW(
                    child,
                    WM_GETTEXT,
                    result.len(),
                    result.as_mut_ptr() as LPARAM,
                )
            };
            if String::from_utf16_lossy(&result[..length as usize]) == phrase {
                return;
            }
            child = unsafe { GetWindow(child, GW_HWNDNEXT) };
        }
        panic!("The witness window did not receive exactly one copy of the assigned text");
    }
}
