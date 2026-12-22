mod actions;

use crate::{
    backdrop::{Backdrop, FrameClock},
    config::{BackgroundMode, Binding, Config},
    dialogs,
    layout::{KEYS, Key},
    runtime::{Runtime, Status, WM_WORKER},
    view::{self, Hit},
    wide,
};
use std::{
    cell::{Cell, RefCell},
    io,
    mem::size_of,
    path::PathBuf,
    ptr::null_mut,
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Devices::HumanInterfaceDevice::HidD_GetHidGuid,
    Foundation::*,
    Graphics::Gdi::*,
    System::{
        Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize},
        LibraryLoader::GetModuleHandleW,
        Threading::CreateMutexW,
    },
    UI::{
        Controls::WM_MOUSELEAVE, HiDpi::*, Input::KeyboardAndMouse::*, Shell::*,
        WindowsAndMessaging::*,
    },
};

const CLASS: &str = "KeyWeft.MainWindow";
const TRAY: u32 = WM_APP + 1;
const EXIT: u32 = WM_APP + 4;
const REFRESH_ANIMATION: u32 = WM_APP + 5;
const RECONNECT_TIMER: usize = 1;
const COPY_TIMER: usize = 2;
pub const COPY_TOAST_DURATION: Duration = Duration::from_millis(1400);
pub const COPY_TOAST_MOTION: Duration = Duration::from_millis(160);

thread_local! {
    static APP: RefCell<Option<App>> = const { RefCell::new(None) };
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Page {
    Keyboard,
    Settings,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Action {
    Page(Page),
    ExpandWindow,
    MinimizeWindow,
    CloseWindow,
    SelectKey(usize),
    SelectProfile,
    ToggleHypershift,
    HypershiftKey,
    New,
    Rename,
    SetLightColor,
    SetLightBrightness,
    ProfileBrightness,
    Assignment,
    AssignmentType(AssignmentType),
    AssignmentBrowse,
    AssignmentDelete,
    BackupFolder,
    CopyBackupPath,
    Backup,
    Restore,
    Synapse,
    Chroma,
    BackgroundMode(BackgroundMode),
    SolidColor,
    GradientColor(usize),
    SelectTheme,
    ThemeColor(usize),
    ResetTheme,
    SaveEdit,
    CancelEdit,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum AssignmentType {
    Website,
    Executable,
    File,
    Text,
}

impl AssignmentType {
    pub fn from_binding(binding: &Binding) -> Self {
        match binding {
            Binding::Website(_) => Self::Website,
            Binding::Executable(_) => Self::Executable,
            Binding::File(_) => Self::File,
            Binding::Text(_) => Self::Text,
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::Website => "Website",
            Self::Executable => "Executable",
            Self::File => "File",
            Self::Text => "Text",
        }
    }
}

#[derive(Clone, Copy)]
pub enum Field {
    Create,
    Rename,
    KeyBrightness,
    ProfileBrightness,
    Assignment,
}

impl Field {
    pub fn title(self) -> &'static str {
        match self {
            Self::Create => "New profile",
            Self::Rename => "Rename profile",
            Self::KeyBrightness => "Key brightness (%)",
            Self::ProfileBrightness => "Profile brightness (%)",
            Self::Assignment => "Key assignment",
        }
    }

    pub fn help(self) -> &'static str {
        match self {
            Self::Create | Self::Rename => "Choose a unique profile name.",
            Self::KeyBrightness | Self::ProfileBrightness => "Enter a whole number from 0 to 100.",
            Self::Assignment => "Choose what happens when you press this key.",
        }
    }
}

pub struct Editor {
    pub field: Field,
    control: HWND,
    font: HFONT,
    brush: HBRUSH,
    pub assignment_type: AssignmentType,
    pub drafts: [String; 4],
}

pub struct App {
    window: HWND,
    path: PathBuf,
    pub config: Config,
    unreadable: bool,
    pub page: Page,
    pub selected: usize,
    pub shifted: bool,
    pub editor: Option<Editor>,
    runtime: Option<Runtime>,
    pub backdrop: Backdrop,
    frame_clock: Option<FrameClock>,
    pub drawing: view::RenderCache,
    pub controls_dirty: Cell<bool>,
    pub copy_toast: Option<Instant>,
    pub notice: String,
    pub error: bool,
    pub hits: Vec<Hit>,
    pub hover: Option<Action>,
    pub keyboard_focus: Option<Action>,
    custom_colors: [u32; 16],
    tray: bool,
    icon: HICON,
    taskbar_message: u32,
    device_notification: HDEVNOTIFY,
}

impl App {
    fn new(window: HWND, path: PathBuf, icon: HICON, taskbar_message: u32) -> Self {
        let (config, notice, unreadable) = match Config::restore(&path) {
            Ok(config) => (config, String::new(), false),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                (Config::default(), String::new(), false)
            }
            Err(error) => (
                Config::default(),
                format!("Configuration could not be read. Restore a backup to recover. {error}"),
                true,
            ),
        };
        let runtime = Runtime::start(window);
        let (runtime, notice, error) = match runtime {
            Ok(runtime) => (Some(runtime), notice, unreadable),
            Err(error) => (
                None,
                format!("Could not start keyboard workers. {error}"),
                true,
            ),
        };
        let mut class = DEV_BROADCAST_DEVICEINTERFACE_W {
            dbcc_size: size_of::<DEV_BROADCAST_DEVICEINTERFACE_W>() as u32,
            dbcc_devicetype: DBT_DEVTYP_DEVICEINTERFACE,
            ..DEV_BROADCAST_DEVICEINTERFACE_W::default()
        };
        let device_notification = unsafe {
            HidD_GetHidGuid(&mut class.dbcc_classguid);
            RegisterDeviceNotificationW(
                window,
                (&class as *const DEV_BROADCAST_DEVICEINTERFACE_W).cast(),
                DEVICE_NOTIFY_WINDOW_HANDLE,
            )
        };
        let mut app = Self {
            window,
            path,
            config,
            unreadable,
            page: Page::Keyboard,
            selected: 0,
            shifted: false,
            editor: None,
            runtime,
            backdrop: Backdrop::default(),
            frame_clock: FrameClock::new(window),
            drawing: view::RenderCache::default(),
            controls_dirty: Cell::new(true),
            copy_toast: None,
            notice,
            error,
            hits: Vec::new(),
            hover: None,
            keyboard_focus: None,
            custom_colors: [0; 16],
            tray: false,
            icon,
            taskbar_message,
            device_notification,
        };
        if let Some(runtime) = &app.runtime {
            runtime.profile(app.config.active());
        }
        app.tray = app.add_tray();
        app
    }

    pub fn key(&self) -> Key {
        KEYS[self.selected]
    }

    fn set_notice(&mut self, message: impl Into<String>, error: bool) {
        self.notice = message.into();
        self.error = error;
    }

    fn commit(&mut self, next: Config, notice: impl Into<String>) -> bool {
        if self.unreadable {
            self.set_notice(
                "Restore a readable backup before changing this configuration.",
                true,
            );
            return false;
        }
        if next == self.config {
            return true;
        }
        if let Err(error) = next.commit(&self.path) {
            self.set_notice(format!("Could not save configuration. {error}"), true);
            return false;
        }
        let previous = self.config.active();
        let profile = next.active();
        if previous != profile
            && let Some(runtime) = &self.runtime
        {
            runtime.profile(profile);
        }
        if self.config.background.mode != next.background.mode {
            unsafe { PostMessageW(self.window, REFRESH_ANIMATION, 0, 0) };
        }
        self.config = next;
        self.set_notice(notice, false);
        true
    }

    fn worker_status(&mut self) {
        let messages: Vec<_> = self
            .runtime
            .iter()
            .flat_map(|runtime| runtime.status.try_iter())
            .collect();
        for status in messages {
            match status {
                Status::Hardware {
                    connected,
                    lighting,
                } => {
                    if let Err(error) = lighting {
                        let context = if connected {
                            "Lighting update failed"
                        } else {
                            "Keyboard unavailable"
                        };
                        self.set_notice(format!("{context}. {error}"), true);
                    }
                }
                Status::AssignmentError(error) => self.set_notice(error, true),
            }
        }
    }

    fn tray_data(&self) -> NOTIFYICONDATAW {
        NOTIFYICONDATAW {
            cbSize: size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: self.window,
            uID: 1,
            uFlags: NIF_ICON | NIF_MESSAGE | NIF_TIP,
            uCallbackMessage: TRAY,
            hIcon: self.icon,
            szTip: {
                let mut text = [0; 128];
                let label = wide("KeyWeft · BlackWidow V3");
                text[..label.len()].copy_from_slice(&label);
                text
            },
            ..NOTIFYICONDATAW::default()
        }
    }

    fn add_tray(&self) -> bool {
        unsafe { Shell_NotifyIconW(NIM_ADD, &self.tray_data()) != 0 }
    }

    fn show(&self) {
        unsafe {
            if IsIconic(self.window) != 0 {
                ShowWindow(self.window, SW_RESTORE)
            } else {
                ShowWindow(self.window, SW_SHOW)
            };
            SetForegroundWindow(self.window);
        }
    }

    fn invalidate(&self) {
        self.controls_dirty.set(true);
        unsafe { InvalidateRect(self.window, std::ptr::null(), 0) };
    }

    fn shutdown(&mut self) {
        self.end_edit();
        if self.tray {
            unsafe { Shell_NotifyIconW(NIM_DELETE, &self.tray_data()) };
        }
        if !self.device_notification.is_null() {
            unsafe { UnregisterDeviceNotification(self.device_notification) };
        }
        Runtime::pause_assignments(true);
    }
}

fn update(window: HWND, f: impl FnOnce(&mut App)) -> bool {
    APP.with(|app| {
        if let Ok(mut app) = app.try_borrow_mut()
            && let Some(app) = app.as_mut().filter(|app| app.window == window)
        {
            f(app);
            true
        } else {
            false
        }
    })
}

fn hit(app: &App, param: LPARAM) -> Option<Action> {
    let x = param as i16 as i32;
    let y = (param >> 16) as i16 as i32;
    app.hits
        .iter()
        .rev()
        .find(|hit| {
            let rect = hit.rect;
            x >= rect.left && x < rect.right && y >= rect.top && y < rect.bottom
        })
        .map(|hit| hit.action)
}

fn frame_hit(window: HWND, param: LPARAM) -> LRESULT {
    let mut point = POINT {
        x: param as i16 as i32,
        y: (param >> 16) as i16 as i32,
    };
    let mut client = RECT::default();
    unsafe {
        ScreenToClient(window, &mut point);
        GetClientRect(window, &mut client);
        if IsZoomed(window) == 0 {
            let dpi = GetDpiForWindow(window).max(96);
            let padding = GetSystemMetricsForDpi(SM_CXPADDEDBORDER, dpi);
            let width = GetSystemMetricsForDpi(SM_CXSIZEFRAME, dpi) + padding;
            let height = GetSystemMetricsForDpi(SM_CYSIZEFRAME, dpi) + padding;
            let x = if point.x < width {
                HTLEFT
            } else if point.x >= client.right - width {
                HTRIGHT
            } else {
                HTCLIENT
            };
            let y = if point.y < height {
                HTTOP
            } else if point.y >= client.bottom - height {
                HTBOTTOM
            } else {
                HTCLIENT
            };
            let edge = match (x, y) {
                (HTLEFT, HTTOP) => HTTOPLEFT,
                (HTRIGHT, HTTOP) => HTTOPRIGHT,
                (HTLEFT, HTBOTTOM) => HTBOTTOMLEFT,
                (HTRIGHT, HTBOTTOM) => HTBOTTOMRIGHT,
                (HTCLIENT, vertical) => vertical,
                (horizontal, _) => horizontal,
            };
            if edge != HTCLIENT {
                return edge as LRESULT;
            }
        }
    }
    if view::drag_area(window, client.right, point) {
        HTCAPTION as LRESULT
    } else {
        HTCLIENT as LRESULT
    }
}

fn refresh_animation(window: HWND) {
    let mut animate = 1i32;
    unsafe {
        SystemParametersInfoW(
            SPI_GETCLIENTAREAANIMATION,
            0,
            (&mut animate as *mut i32).cast(),
            0,
        );
    }
    update(window, |app| {
        let enabled = animate != 0
            && app.frame_clock.is_some()
            && app.config.background.mode == BackgroundMode::Animated;
        let visible = unsafe { IsWindowVisible(window) != 0 && IsIconic(window) == 0 };
        let running = enabled && visible && unsafe { GetActiveWindow() == window };
        if let Some(clock) = &mut app.frame_clock {
            clock.set_enabled(running);
        }
        app.backdrop.set_motion(enabled, running);
        if visible {
            unsafe { InvalidateRect(window, std::ptr::null(), 0) };
        }
    });
}

unsafe extern "system" fn window_proc(window: HWND, message: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    match message {
        WM_NCCALCSIZE => unsafe {
            if IsZoomed(window) != 0 {
                // Both forms of this message begin with the proposed client rectangle.
                let client = &mut *(l as *mut RECT);
                let monitor = MonitorFromRect(client, MONITOR_DEFAULTTONEAREST);
                let mut info = MONITORINFO {
                    cbSize: size_of::<MONITORINFO>() as u32,
                    ..MONITORINFO::default()
                };
                if GetMonitorInfoW(monitor, &mut info) != 0 {
                    *client = info.rcWork;
                }
            }
            0
        },
        WM_NCHITTEST => frame_hit(window, l),
        WM_PAINT => unsafe {
            let mut paint = PAINTSTRUCT::default();
            let dc = BeginPaint(window, &mut paint);
            update(window, |app| view::paint(app, window, dc));
            EndPaint(window, &paint);
            0
        },
        WM_ERASEBKGND => 1,
        WM_GETMINMAXINFO => unsafe {
            let limits = &mut *(l as *mut MINMAXINFO);
            let scale = view::scale(window);
            limits.ptMinTrackSize.x = (930. * scale) as i32;
            limits.ptMinTrackSize.y = (662. * scale) as i32;
            0
        },
        WM_DPICHANGED => unsafe {
            let rect = &*(l as *const RECT);
            SetWindowPos(
                window,
                null_mut(),
                rect.left,
                rect.top,
                rect.right - rect.left,
                rect.bottom - rect.top,
                SWP_NOZORDER | SWP_NOACTIVATE,
            );
            update(window, |app| app.refresh_editor_font());
            0
        },
        WM_SIZE => {
            unsafe { PostMessageW(window, REFRESH_ANIMATION, 0, 0) };
            update(window, |app| {
                app.resize_edit();
                app.invalidate();
            });
            0
        }
        WM_ACTIVATE | WM_SHOWWINDOW | WM_SETTINGCHANGE => {
            unsafe { PostMessageW(window, REFRESH_ANIMATION, 0, 0) };
            unsafe { DefWindowProcW(window, message, w, l) }
        }
        REFRESH_ANIMATION => {
            refresh_animation(window);
            0
        }
        WM_MOUSEMOVE => {
            update(window, |app| {
                let target = hit(app, l);
                if target.is_some() && app.hover.is_none() {
                    let mut track = TRACKMOUSEEVENT {
                        cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                        dwFlags: TME_LEAVE,
                        hwndTrack: window,
                        dwHoverTime: 0,
                    };
                    unsafe { TrackMouseEvent(&mut track) };
                }
                if target != app.hover {
                    app.hover = target;
                    app.invalidate();
                }
                let cursor = if target.is_some() {
                    IDC_HAND
                } else {
                    IDC_ARROW
                };
                unsafe { SetCursor(LoadCursorW(null_mut(), cursor)) };
            });
            0
        }
        WM_MOUSELEAVE | WM_NCMOUSEMOVE => {
            update(window, |app| {
                if app.hover.take().is_some() {
                    app.invalidate();
                }
            });
            unsafe { DefWindowProcW(window, message, w, l) }
        }
        WM_LBUTTONUP => {
            update(window, |app| {
                app.keyboard_focus = None;
                if let Some(action) = hit(app, l).filter(|action| *action != Action::CopyBackupPath)
                {
                    app.action(action);
                }
            });
            0
        }
        WM_LBUTTONDBLCLK => {
            update(window, |app| {
                if hit(app, l) == Some(Action::CopyBackupPath) {
                    app.action(Action::CopyBackupPath);
                }
            });
            0
        }
        WM_KEYDOWN => {
            update(window, |app| {
                if w == usize::from(VK_TAB) {
                    let index = app
                        .keyboard_focus
                        .and_then(|focus| app.hits.iter().position(|hit| hit.action == focus));
                    let len = app.hits.len();
                    if len > 0 {
                        let shift = unsafe { GetKeyState(i32::from(VK_SHIFT)) < 0 };
                        let start = index.map_or(if shift { 0 } else { len - 1 }, |i| i);
                        let next = (1..=len)
                            .map(|offset| {
                                if shift {
                                    (start + len - offset) % len
                                } else {
                                    (start + offset) % len
                                }
                            })
                            .find(|&i| Some(app.hits[i].action) != app.keyboard_focus);
                        if let Some(next) = next {
                            app.keyboard_focus = Some(app.hits[next].action);
                        }
                        app.invalidate();
                    }
                } else if matches!(w as u16, VK_RETURN | VK_SPACE)
                    && let Some(action) = app.keyboard_focus
                {
                    app.action(action);
                } else if w == usize::from(VK_ESCAPE) && app.editor.is_some() {
                    app.action(Action::CancelEdit);
                }
            });
            0
        }
        WM_CTLCOLOREDIT => {
            let mut brush = 0;
            update(window, |app| {
                if let Some(editor) = &app.editor {
                    unsafe {
                        let colors = &app.config.theme.colors;
                        SetTextColor(w as HDC, dialogs::colorref(colors[9]));
                        SetBkColor(w as HDC, dialogs::colorref(colors[5]));
                    }
                    brush = editor.brush as LRESULT;
                }
            });
            brush
        }
        WM_WORKER => {
            update(window, |app| {
                app.worker_status();
                app.invalidate();
            });
            0
        }
        WM_DEVICECHANGE if matches!(w as u32, DBT_DEVICEARRIVAL | DBT_DEVICEREMOVECOMPLETE) => {
            unsafe { SetTimer(window, RECONNECT_TIMER, 400, None) };
            1
        }
        WM_TIMER if w == RECONNECT_TIMER => {
            unsafe { KillTimer(window, RECONNECT_TIMER) };
            update(window, |app| {
                if let Some(runtime) = &app.runtime {
                    runtime.reconnect();
                }
            });
            0
        }
        WM_TIMER if w == COPY_TIMER => {
            update(window, |app| {
                let elapsed = app
                    .copy_toast
                    .map_or(COPY_TOAST_DURATION, |start| start.elapsed());
                let fade = COPY_TOAST_DURATION - COPY_TOAST_MOTION;
                let next = if elapsed >= COPY_TOAST_DURATION {
                    app.copy_toast = None;
                    None
                } else if (COPY_TOAST_MOTION..fade).contains(&elapsed) {
                    Some((fade - elapsed).as_millis() as u32 + 1)
                } else {
                    Some(16)
                };
                unsafe {
                    KillTimer(window, COPY_TIMER);
                    if let Some(ms) = next {
                        SetTimer(window, COPY_TIMER, ms, None);
                    }
                }
                app.invalidate();
            });
            0
        }
        WM_CLOSE => {
            if !update(window, |app| {
                if app.tray {
                    unsafe { ShowWindow(window, SW_HIDE) };
                } else {
                    unsafe { PostMessageW(window, EXIT, 0, 0) };
                }
            }) {
                return unsafe { DefWindowProcW(window, message, w, l) };
            }
            0
        }
        EXIT => {
            unsafe { DestroyWindow(window) };
            0
        }
        TRAY => {
            if l as u32 == WM_LBUTTONUP || l as u32 == WM_LBUTTONDBLCLK {
                update(window, |app| app.show());
            } else if l as u32 == WM_RBUTTONUP {
                let mut command = 0;
                update(window, |app| {
                    command = dialogs::menu(
                        app.window,
                        [(1, "Open KeyWeft".into()), (2, "Exit KeyWeft".into())],
                    );
                    if command == 1 {
                        app.show();
                    }
                });
                if command == 2 {
                    unsafe { DestroyWindow(window) };
                }
            }
            0
        }
        WM_DESTROY => {
            update(window, |app| app.shutdown());
            unsafe { PostQuitMessage(0) };
            0
        }
        _ => {
            let mut handled = false;
            update(window, |app| {
                if message == app.taskbar_message && message != 0 {
                    app.tray = app.add_tray();
                    handled = true;
                }
            });
            if handled {
                0
            } else {
                unsafe { DefWindowProcW(window, message, w, l) }
            }
        }
    }
}

pub fn run() -> io::Result<()> {
    let path = std::env::current_exe()?.with_file_name("KeyWeft.json");
    let legacy = path.with_file_name("OpenKeyboard.json");
    if !path.exists() && legacy.exists() {
        Config::restore(&legacy)?;
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
        {
            Ok(mut target) => {
                use std::io::Write;
                let result = std::fs::read(&legacy)
                    .and_then(|bytes| target.write_all(&bytes))
                    .and_then(|()| target.sync_all());
                drop(target);
                if let Err(error) = result {
                    let _ = std::fs::remove_file(&path);
                    return Err(error);
                }
            }
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => (),
            Err(error) => return Err(error),
        }
    }
    unsafe {
        let lock = CreateMutexW(std::ptr::null(), 0, wide("Local\\KeyWeft.024e").as_ptr());
        if lock.is_null() {
            return Err(io::Error::last_os_error());
        }
        if GetLastError() == ERROR_ALREADY_EXISTS {
            CloseHandle(lock);
            return Ok(());
        }
        SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let com = CoInitializeEx(null_mut(), COINIT_APARTMENTTHREADED as u32);
        let result = message_loop(path);
        if com >= 0 {
            CoUninitialize();
        }
        CloseHandle(lock);
        result
    }
}

fn message_loop(path: PathBuf) -> io::Result<()> {
    let _typefaces = view::InterFonts::load()?;
    unsafe {
        let instance = GetModuleHandleW(std::ptr::null());
        // The icon resource is shared by Explorer, the taskbar, and the tray.
        let icon = LoadIconW(instance, std::ptr::without_provenance::<u16>(1));
        let icon = if icon.is_null() {
            LoadIconW(null_mut(), IDI_APPLICATION)
        } else {
            icon
        };
        let class = wide(CLASS);
        let wc = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            style: CS_DBLCLKS,
            lpfnWndProc: Some(window_proc),
            hInstance: instance,
            hCursor: LoadCursorW(null_mut(), IDC_ARROW),
            hIcon: icon,
            hIconSm: icon,
            lpszClassName: class.as_ptr(),
            ..WNDCLASSEXW::default()
        };
        if RegisterClassExW(&wc) == 0 {
            return Err(io::Error::last_os_error());
        }
        let mut workarea = RECT::default();
        SystemParametersInfoW(SPI_GETWORKAREA, 0, (&mut workarea as *mut RECT).cast(), 0);
        let scale = GetDpiForSystem().max(96) as f32 / 96.;
        let width = ((1180. * scale) as i32).min(workarea.right - workarea.left - 20);
        let height = ((738. * scale) as i32).min(workarea.bottom - workarea.top - 10);
        let window = CreateWindowExW(
            0,
            class.as_ptr(),
            wide("KeyWeft").as_ptr(),
            WS_OVERLAPPEDWINDOW | WS_CLIPCHILDREN,
            workarea.left + (workarea.right - workarea.left - width) / 2,
            workarea.top + (workarea.bottom - workarea.top - height) / 2,
            width,
            height,
            null_mut(),
            null_mut(),
            instance,
            std::ptr::null(),
        );
        if window.is_null() {
            return Err(io::Error::last_os_error());
        }
        let message = RegisterWindowMessageW(wide("TaskbarCreated").as_ptr());
        APP.with_borrow_mut(|app| *app = Some(App::new(window, path, icon, message)));
        let mut tray_available = false;
        update(window, |app| tray_available = app.tray);
        if !tray_available {
            DestroyWindow(window);
            return Err(io::Error::other("Could not create the KeyWeft tray icon."));
        }
        view::set_window_appearance(window);
        let mut msg = MSG::default();
        let result = loop {
            let code = GetMessageW(&mut msg, null_mut(), 0, 0);
            if code == -1 {
                break Err(io::Error::last_os_error());
            }
            if code == 0 {
                break Ok(());
            }
            if msg.message == WM_KEYDOWN
                && msg.hwnd != window
                && matches!(msg.wParam as u16, VK_RETURN | VK_ESCAPE)
            {
                let mut consumed = false;
                update(window, |app| {
                    if let Some(editor) = &app.editor
                        && editor.control == msg.hwnd
                    {
                        let escape = msg.wParam as u16 == VK_ESCAPE;
                        let multiline = matches!(editor.field, Field::Assignment);
                        if escape || !multiline || GetKeyState(i32::from(VK_CONTROL)) < 0 {
                            app.action(if escape {
                                Action::CancelEdit
                            } else {
                                Action::SaveEdit
                            });
                            consumed = true;
                        }
                    }
                });
                if consumed {
                    continue;
                }
            }
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        };
        APP.with_borrow_mut(|app| {
            app.take();
        });
        result
    }
}
