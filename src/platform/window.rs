use std::cell::{Cell, RefCell};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{
    COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WAIT_FAILED, WPARAM,
};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::{
    CREATE_WAITABLE_TIMER_HIGH_RESOLUTION, CreateWaitableTimerExW, SetWaitableTimer,
    TIMER_ALL_ACCESS,
};
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, GetDpiForWindow, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, ReleaseCapture, SetCapture, VK_LBUTTON, VK_RBUTTON,
};
use windows::Win32::UI::Shell::NIN_SELECT;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{BOOL, Error, PCWSTR, Result, w};

use crate::cleaner::{Cleaner, CleanupReport, WM_APP_CLEAN_DONE};
use crate::config::{Config, DockMode};
use crate::monitor::{MetricsSnapshot, Monitor, WM_APP_METRICS_UPDATED};
use crate::render::{
    Action, Frame, Motion, Renderer, SIDE_HEIGHT, SIDE_WIDTH, TAB_HEIGHT, TOP_HEIGHT, TOP_WIDTH,
    theme,
};
use crate::state::{IslandState, ThemeMode};

use super::autostart::{Notice, SettingsWorker, WM_APP_SETTINGS};
use super::tray::{Command, Tray, WM_APP_TRAY};
use super::{Handle, Instance, WINDOW_CLASS, WM_APP_SHOW, fullscreen};

const NIN_KEYSELECT: u32 = NIN_SELECT | 1;
const INPUT_CLASS: PCWSTR = w!("XiLan.Input");
const POINTER_PERIOD: Duration = Duration::from_millis(30);
const FULLSCREEN_PERIOD: Duration = Duration::from_millis(500);
const RETRY_RENDER: Duration = Duration::from_millis(750);
const RETRY_TRAY: Duration = Duration::from_secs(3);

#[derive(Clone, Copy)]
enum Event {
    Exit,
    Reveal,
    Metrics,
    CleanDone,
    Settings,
    Theme,
    Layout,
    ResetRenderer,
    RestoreTray,
    Menu(POINT),
    Press(POINT),
    Release(POINT),
}

thread_local! {
    static EVENTS: RefCell<Vec<Event>> = const { RefCell::new(Vec::new()) };
    static TASKBAR_CREATED: Cell<u32> = const { Cell::new(0) };
}

unsafe extern "system" fn window_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let event = match msg {
        WM_MOUSEACTIVATE => return LRESULT(MA_NOACTIVATE as isize),
        WM_CLOSE => Event::Exit,
        WM_APP_SHOW => Event::Reveal,
        WM_APP_METRICS_UPDATED => Event::Metrics,
        WM_APP_CLEAN_DONE => Event::CleanDone,
        WM_APP_SETTINGS => Event::Settings,
        WM_DPICHANGED => Event::Layout,
        WM_DISPLAYCHANGE => Event::ResetRenderer,
        WM_POWERBROADCAST if wparam.0 == PBT_APMRESUMEAUTOMATIC as usize => Event::ResetRenderer,
        WM_THEMECHANGED => Event::Theme,
        WM_SETTINGCHANGE
            if lparam.0 != 0
                && unsafe {
                    PCWSTR(lparam.0 as _).as_wide() == w!("ImmersiveColorSet").as_wide()
                } =>
        {
            Event::Theme
        }
        WM_SETTINGCHANGE if wparam.0 == SPI_SETWORKAREA.0 as usize => Event::Layout,
        WM_LBUTTONDOWN | WM_LBUTTONUP => {
            let mut point = unpack_point(lparam.0 as usize);
            if !unsafe { ClientToScreen(hwnd, &mut point) }.as_bool() {
                return LRESULT(0);
            }
            if msg == WM_LBUTTONDOWN {
                Event::Press(point)
            } else {
                Event::Release(point)
            }
        }
        WM_APP_TRAY if (lparam.0 & 0xFFFF) as u32 == WM_CONTEXTMENU => {
            Event::Menu(unpack_point(wparam.0))
        }
        WM_APP_TRAY if matches!((lparam.0 & 0xFFFF) as u32, NIN_SELECT | NIN_KEYSELECT) => {
            Event::Reveal
        }
        _ if msg != 0 && msg == TASKBAR_CREATED.get() => Event::RestoreTray,
        _ => return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    };
    EVENTS.with_borrow_mut(|events| events.push(event));
    LRESULT(0)
}

fn unpack_point(value: usize) -> POINT {
    POINT {
        x: (value as u16 as i16) as i32,
        y: ((value >> 16) as u16 as i16) as i32,
    }
}

struct WindowClass {
    name: PCWSTR,
    instance: HINSTANCE,
}

impl WindowClass {
    fn register(name: PCWSTR, instance: HINSTANCE, background: HBRUSH) -> Result<Self> {
        let data = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(window_proc),
            hInstance: instance,
            hCursor: unsafe { LoadCursorW(None, IDC_ARROW)? },
            hbrBackground: background,
            lpszClassName: name,
            ..Default::default()
        };
        if unsafe { RegisterClassExW(&data) } == 0 {
            return Err(Error::from_thread());
        }
        Ok(Self { name, instance })
    }
}

impl Drop for WindowClass {
    fn drop(&mut self) {
        let _ = unsafe { UnregisterClassW(self.name, Some(self.instance)) };
    }
}

struct OwnedWindow(HWND);

impl Drop for OwnedWindow {
    fn drop(&mut self) {
        let _ = unsafe { DestroyWindow(self.0) };
    }
}

struct Region(HRGN);

impl Drop for Region {
    fn drop(&mut self) {
        let _ = unsafe { DeleteObject(self.0.into()) };
    }
}

struct Windows {
    input: OwnedWindow,
    island: OwnedWindow,
    _classes: [WindowClass; 2],
    instance: HINSTANCE,
    region_key: Option<[i32; 5]>,
    island_visible: bool,
    input_visible: bool,
}

impl Windows {
    fn new(place: Placement) -> Result<Self> {
        let module = HINSTANCE(unsafe { GetModuleHandleW(PCWSTR::null())? }.0);
        let island_class = WindowClass::register(WINDOW_CLASS, module, HBRUSH::default())?;
        let input_class = WindowClass::register(
            INPUT_CLASS,
            module,
            HBRUSH(unsafe { GetStockObject(BLACK_BRUSH) }.0),
        )?;
        let common = WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_LAYERED;
        let create = |styles, class| unsafe {
            CreateWindowExW(
                styles,
                class,
                w!("XiLan"),
                WS_POPUP,
                place.x,
                place.y,
                place.width,
                place.height,
                None,
                None,
                Some(module),
                None,
            )
            .map(OwnedWindow)
        };
        let island = create(
            common | WS_EX_NOREDIRECTIONBITMAP | WS_EX_TRANSPARENT,
            WINDOW_CLASS,
        )?;
        let input = create(common, INPUT_CLASS)?;
        let taskbar = unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) };
        TASKBAR_CREATED.set(taskbar);
        unsafe {
            // A visible alpha of 1 lets USER32 hit test only the rounded input region.
            SetLayeredWindowAttributes(input.0, COLORREF(0), 1, LWA_ALPHA)?;
            let _ = ChangeWindowMessageFilterEx(island.0, WM_APP_TRAY, MSGFLT_ALLOW, None);
            if taskbar != 0 {
                let _ = ChangeWindowMessageFilterEx(island.0, taskbar, MSGFLT_ALLOW, None);
            }
        }
        Ok(Self {
            input,
            island,
            _classes: [input_class, island_class],
            instance: module,
            region_key: None,
            island_visible: false,
            input_visible: false,
        })
    }

    fn place(&self, place: Placement, resize: bool) -> Result<()> {
        let flags = SWP_NOZORDER
            | SWP_NOACTIVATE
            | if resize {
                SWP_NOOWNERZORDER
            } else {
                SWP_NOSIZE
            };
        unsafe {
            SetWindowPos(
                self.island.0,
                None,
                place.x,
                place.y,
                place.width,
                place.height,
                flags,
            )?;
            SetWindowPos(
                self.input.0,
                None,
                place.x,
                place.y,
                place.width,
                place.height,
                flags,
            )
        }
    }

    fn region(&mut self, frame: Frame, place: Placement) -> Result<()> {
        let r = frame.shape;
        let pixel = |value: f32| (value * place.scale).round() as i32;
        let outline = [
            pixel(r.x),
            pixel(r.y),
            pixel(r.x + r.w),
            pixel(r.y + r.h),
            pixel(r.radius * 2.0),
        ];
        if self.region_key == Some(outline) {
            return Ok(());
        }
        let [left, top, right, bottom, diameter] = outline;
        let region = Region(unsafe {
            CreateRoundRectRgn(left, top, right + 1, bottom + 1, diameter, diameter)
        });
        if region.0.is_invalid() || unsafe { SetWindowRgn(self.input.0, Some(region.0), true) } == 0
        {
            return Err(Error::from_thread());
        }
        // USER32 owns this region from this point on.
        std::mem::forget(region);
        self.region_key = Some(outline);
        Ok(())
    }

    fn visibility(&mut self, visible: bool, accept_input: bool) {
        unsafe {
            if self.island_visible != visible {
                let _ = ShowWindow(
                    self.island.0,
                    if visible { SW_SHOWNOACTIVATE } else { SW_HIDE },
                );
                self.island_visible = visible;
            }
            if self.input_visible != accept_input {
                let _ = ShowWindow(
                    self.input.0,
                    if accept_input {
                        SW_SHOWNOACTIVATE
                    } else {
                        SW_HIDE
                    },
                );
                self.input_visible = accept_input;
            }
        }
    }
}

#[derive(Clone, Copy)]
struct Display {
    bounds: RECT,
    work: RECT,
    device: [u16; 32],
    scale: f32,
    frame_period: Duration,
}

impl Display {
    fn resolve(device: &str) -> Result<Self> {
        let mut search = (device, None::<HMONITOR>);
        if !device.is_empty() {
            unsafe {
                let _ = EnumDisplayMonitors(
                    None,
                    None,
                    Some(find_display),
                    LPARAM((&mut search as *mut (&str, Option<HMONITOR>)) as isize),
                );
            }
        }
        let handle = search.1.unwrap_or_else(|| unsafe {
            MonitorFromPoint(POINT::default(), MONITOR_DEFAULTTOPRIMARY)
        });
        Self::read(handle)
    }

    fn near(point: POINT) -> Result<Self> {
        Self::read(unsafe { MonitorFromPoint(point, MONITOR_DEFAULTTONEAREST) })
    }

    fn read(handle: HMONITOR) -> Result<Self> {
        let info = display_info(handle)?;
        let mut dpi = 96u32;
        let mut unused = 96u32;
        let _ = unsafe { GetDpiForMonitor(handle, MDT_EFFECTIVE_DPI, &mut dpi, &mut unused) };
        let mut mode = DEVMODEW {
            dmSize: size_of::<DEVMODEW>() as u16,
            ..Default::default()
        };
        let frequency = unsafe {
            EnumDisplaySettingsW(
                PCWSTR(info.szDevice.as_ptr()),
                ENUM_CURRENT_SETTINGS,
                &mut mode,
            )
        };
        let hz = if frequency.as_bool() && mode.dmDisplayFrequency > 1 {
            mode.dmDisplayFrequency
        } else {
            60
        };
        Ok(Self {
            bounds: info.monitorInfo.rcMonitor,
            work: info.monitorInfo.rcWork,
            device: info.szDevice,
            scale: dpi.max(96) as f32 / 96.0,
            frame_period: Duration::from_secs_f64(1.0 / hz as f64),
        })
    }

    fn device_name(self) -> String {
        let length = self
            .device
            .iter()
            .position(|unit| *unit == 0)
            .unwrap_or(self.device.len());
        String::from_utf16_lossy(&self.device[..length])
    }

    fn place(self, dock: DockMode, ratio: f32) -> Placement {
        let pixel = |dip: f32| (dip * self.scale).round() as i32;
        if dock == DockMode::Top {
            let width = pixel(TOP_WIDTH);
            return Placement {
                x: self.bounds.left + (self.bounds.right - self.bounds.left - width) / 2,
                y: self.bounds.top,
                width,
                height: pixel(TOP_HEIGHT),
                side_anchor: SIDE_HEIGHT / 2.0,
                scale: self.scale,
            };
        }
        let width = pixel(SIDE_WIDTH);
        let height = pixel(SIDE_HEIGHT);
        let tab_half = pixel(TAB_HEIGHT / 2.0);
        let range = (self.work.bottom - self.work.top - 2 * tab_half).max(0);
        let center = self.work.top + tab_half + (range as f32 * ratio).round() as i32;
        let y = (center - height / 2).clamp(
            self.work.top,
            (self.work.bottom - height).max(self.work.top),
        );
        let x = if dock == DockMode::Left {
            self.bounds.left
        } else {
            self.bounds.right - width
        };
        Placement {
            x,
            y,
            width,
            height,
            side_anchor: (center - y) as f32 / self.scale,
            scale: self.scale,
        }
    }

    fn ratio(self, center_y: i32) -> f32 {
        let half = (TAB_HEIGHT * self.scale / 2.0).round() as i32;
        let height = (self.work.bottom - self.work.top - half * 2).max(1);
        ((center_y - self.work.top - half) as f32 / height as f32).clamp(0.0, 1.0)
    }

    fn near_edge(self, point: POINT) -> Option<DockMode> {
        let tolerance = 48.0 * self.scale;
        if ((point.x - self.work.left).max(0) as f32) < tolerance {
            Some(DockMode::Left)
        } else if ((self.work.right - point.x).max(0) as f32) < tolerance {
            Some(DockMode::Right)
        } else {
            None
        }
    }
}

fn display_info(handle: HMONITOR) -> Result<MONITORINFOEXW> {
    let mut info = MONITORINFOEXW::default();
    info.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
    unsafe { GetMonitorInfoW(handle, &mut info.monitorInfo).ok()? };
    Ok(info)
}

unsafe extern "system" fn find_display(
    handle: HMONITOR,
    _dc: HDC,
    _area: *mut RECT,
    state: LPARAM,
) -> BOOL {
    let (requested, result) = unsafe { &mut *(state.0 as *mut (&str, Option<HMONITOR>)) };
    if let Ok(info) = display_info(handle) {
        let end = info
            .szDevice
            .iter()
            .position(|unit| *unit == 0)
            .unwrap_or(info.szDevice.len());
        if String::from_utf16_lossy(&info.szDevice[..end]).eq_ignore_ascii_case(requested) {
            *result = Some(handle);
            return BOOL(0);
        }
    }
    BOOL(1)
}

#[derive(Clone, Copy)]
struct Placement {
    x: i32,
    y: i32,
    width: i32,
    height: i32,
    side_anchor: f32,
    scale: f32,
}

impl Placement {
    fn local(self, point: POINT) -> (f32, f32) {
        (
            (point.x - self.x) as f32 / self.scale,
            (point.y - self.y) as f32 / self.scale,
        )
    }
}

#[derive(Clone, Copy)]
struct Press {
    point: POINT,
    offset: (f32, f32),
    action: Option<Action>,
    dragging: bool,
    starting_dock: DockMode,
    side_offset: i32,
}

struct FrameTimer(Option<Handle>);

impl FrameTimer {
    fn new() -> Self {
        Self(unsafe {
            CreateWaitableTimerExW(
                None,
                PCWSTR::null(),
                CREATE_WAITABLE_TIMER_HIGH_RESOLUTION,
                TIMER_ALL_ACCESS.0,
            )
            .ok()
            .map(Handle)
        })
    }

    fn wait(&self, duration: Duration, animate: bool) -> Result<()> {
        if duration.is_zero() {
            return Ok(());
        }
        let timeout = duration
            .as_nanos()
            .div_ceil(1_000_000)
            .min(u128::from(u32::MAX - 1)) as u32;
        let status = unsafe {
            if let Some(timer) = self.0.as_ref().filter(|_| animate) {
                let due_time = -(duration.as_nanos().div_ceil(100).min(i64::MAX as u128) as i64);
                if SetWaitableTimer(timer.0, &due_time, 0, None, None, false).is_ok() {
                    MsgWaitForMultipleObjectsEx(
                        Some(&[timer.0]),
                        timeout + 2,
                        QS_ALLINPUT,
                        MWMO_INPUTAVAILABLE,
                    )
                } else {
                    MsgWaitForMultipleObjectsEx(None, timeout, QS_ALLINPUT, MWMO_INPUTAVAILABLE)
                }
            } else {
                MsgWaitForMultipleObjectsEx(None, timeout, QS_ALLINPUT, MWMO_INPUTAVAILABLE)
            }
        };
        if status == WAIT_FAILED {
            Err(Error::from_thread())
        } else {
            Ok(())
        }
    }
}

struct App {
    renderer: Option<Renderer>,
    tray: Tray,
    monitor: Monitor,
    settings: SettingsWorker,
    windows: Windows,
    cleaner: Cleaner,
    metrics: MetricsSnapshot,
    config: Config,
    state: IslandState,
    motion: Motion,
    display: Display,
    place: Placement,
    theme: ThemeMode,
    transparency_enabled: bool,
    cursor: Option<POINT>,
    hover: Option<Action>,
    press: Option<Press>,
    autostart: Option<bool>,
    pending_menu: Option<POINT>,
    boot_update_pending: bool,
    next_pointer: Instant,
    next_fullscreen: Instant,
    next_frame: Option<Instant>,
    last_step: Instant,
    retry_render: Instant,
    retry_tray: Option<Instant>,
    dirty: bool,
    quit: bool,
    _instance: Instance,
}

impl App {
    fn new(instance: Instance, config: Config) -> Result<Self> {
        let mut display = Display::resolve(&config.monitor_device)?;
        let place = display.place(config.dock_mode, config.side_y_ratio);
        let windows = Windows::new(place)?;
        let current_dpi = unsafe { GetDpiForWindow(windows.island.0) };
        if current_dpi != 0 {
            display.scale = current_dpi as f32 / 96.0;
        }
        let place = display.place(config.dock_mode, config.side_y_ratio);
        windows.place(place, true)?;
        let transparency_enabled = theme::transparency_enabled();
        let renderer = Renderer::new(
            windows.island.0,
            place.width,
            place.height,
            transparency_enabled,
        )?;
        let tray = Tray::new(windows.island.0, windows.instance)?;
        let monitor = Monitor::start(windows.island.0).map_err(Error::from)?;
        let settings = SettingsWorker::start(windows.island.0).map_err(Error::from)?;
        let now = Instant::now();
        let retry_tray = tray.install().err().map(|_| now + RETRY_TRAY);
        instance.signal_ready()?;
        Ok(Self {
            _instance: instance,
            renderer: Some(renderer),
            tray,
            monitor,
            settings,
            windows,
            cleaner: Cleaner::default(),
            metrics: MetricsSnapshot::default(),
            state: IslandState::new(config.dock_mode),
            motion: Motion::new(config.dock_mode, place.side_anchor),
            config,
            display,
            place,
            theme: theme::current(),
            transparency_enabled,
            cursor: None,
            hover: None,
            press: None,
            autostart: None,
            pending_menu: None,
            boot_update_pending: false,
            next_pointer: now,
            next_fullscreen: now,
            next_frame: None,
            last_step: now,
            retry_render: now,
            retry_tray,
            dirty: true,
            quit: false,
        })
    }

    fn run(mut self) -> Result<()> {
        let timer = FrameTimer::new();
        let mut message = MSG::default();
        while !self.quit {
            while unsafe { PeekMessageW(&mut message, None, 0, 0, PM_REMOVE) }.as_bool() {
                if message.message == WM_QUIT {
                    return Ok(());
                }
                unsafe {
                    let _ = TranslateMessage(&message);
                    DispatchMessageW(&message);
                }
            }
            for event in EVENTS.with_borrow_mut(std::mem::take) {
                self.event(event)?;
                if self.quit {
                    return Ok(());
                }
            }
            let now = Instant::now();
            self.update(now)?;
            let mut deadline = self.next_pointer.min(self.next_fullscreen);
            for pending in [
                self.next_frame,
                self.state.deadline(),
                self.retry_tray,
                self.renderer.is_none().then_some(self.retry_render),
            ]
            .into_iter()
            .flatten()
            {
                deadline = deadline.min(pending);
            }
            timer.wait(
                deadline.saturating_duration_since(Instant::now()),
                self.next_frame.is_some(),
            )?;
        }
        Ok(())
    }

    fn frame(&self) -> Frame {
        self.motion.frame(&self.state, self.place.side_anchor)
    }

    fn action_at(&self, point: POINT) -> Option<Action> {
        let (x, y) = self.place.local(point);
        let frame = self.frame();
        if self.state.suppressed || !frame.shape.contains(x, y) {
            return None;
        }
        frame
            .buttons()
            .into_iter()
            .flatten()
            .find_map(|(rect, action)| rect.contains(x, y).then_some(action))
    }

    fn event(&mut self, event: Event) -> Result<()> {
        let now = Instant::now();
        match event {
            Event::Exit => self.quit = true,
            Event::Reveal => self.state.reveal(now),
            Event::Metrics => {
                self.monitor.copy_to(&mut self.metrics);
                self.dirty = true;
            }
            Event::CleanDone => {
                if let Some(report) = self.cleaner.take_result() {
                    self.metrics.refresh_memory();
                    self.state.finish_cleanup(report, now);
                    self.dirty = true;
                }
            }
            Event::Settings => {
                let mut menu = None;
                for notice in self.settings.notices() {
                    match notice {
                        Notice::ConfigError(error) => self
                            .tray
                            .report_error(&format!("保存停靠配置失败：{error}")),
                        Notice::Autostart { result, requested } => {
                            self.boot_update_pending = false;
                            match result {
                                Ok(enabled) => self.autostart = Some(enabled),
                                Err(error) if requested.is_some() => self
                                    .tray
                                    .report_error(&format!("更新开机静默自启失败：{error}")),
                                Err(_) => self.autostart = None,
                            }
                            menu = self.pending_menu.take();
                        }
                    }
                }
                if let Some(point) = menu {
                    self.show_menu(point)?;
                }
            }
            Event::Theme => {
                self.theme = theme::current();
                self.transparency_enabled = theme::transparency_enabled();
                if self.renderer.as_mut().is_some_and(|renderer| {
                    renderer
                        .set_transparency_enabled(self.transparency_enabled)
                        .is_err()
                }) {
                    self.renderer = None;
                    self.retry_render = now;
                }
                self.dirty = true;
            }
            Event::Layout | Event::ResetRenderer
                if !self.press.is_some_and(|press| press.dragging) =>
            {
                let display = Display::resolve(&self.config.monitor_device)?;
                self.display = display;
                self.set_place(display.place(self.state.dock, self.config.side_y_ratio))?;
                if matches!(event, Event::ResetRenderer) {
                    self.renderer = None;
                    self.retry_render = now;
                }
            }
            Event::Layout | Event::ResetRenderer => {}
            Event::RestoreTray => self.retry_tray = Some(now),
            Event::Menu(point) => {
                self.pending_menu = Some(point);
                if !self.boot_update_pending {
                    self.boot_update_pending = true;
                    self.settings.autostart(None);
                }
            }
            Event::Press(point) => {
                if self.press.is_none() {
                    let frame = self.frame();
                    let local = self.place.local(point);
                    if !self.state.suppressed && frame.shape.contains(local.0, local.1) {
                        self.press = Some(Press {
                            point,
                            offset: local,
                            action: self.action_at(point),
                            dragging: false,
                            starting_dock: self.state.dock,
                            side_offset: point.y
                                - self.place.y
                                - (self.place.side_anchor * self.place.scale).round() as i32,
                        });
                        unsafe { SetCapture(self.windows.input.0) };
                        self.next_pointer = now;
                    }
                }
            }
            Event::Release(point) => self.release(point)?,
        }
        Ok(())
    }

    fn show_menu(&mut self, point: POINT) -> Result<()> {
        let point = if point.x == -1 && point.y == -1 {
            cursor().unwrap_or_default()
        } else {
            point
        };
        if let Some(command) = self.tray.menu(
            point,
            self.state.dock,
            self.config.hide_on_fullscreen,
            self.autostart,
            self.state.feedback.is_some(),
        )? {
            match command {
                Command::Island(action) => self.action(action)?,
                Command::Exit => self.quit = true,
                Command::Fullscreen => {
                    self.config.hide_on_fullscreen = !self.config.hide_on_fullscreen;
                    self.settings.save(self.config.clone());
                    self.next_fullscreen = Instant::now();
                }
                Command::Autostart => {
                    if let Some(enabled) = self.autostart {
                        self.boot_update_pending = true;
                        self.settings.autostart(Some(!enabled));
                    }
                }
            }
        }
        Ok(())
    }

    fn action(&mut self, action: Action) -> Result<()> {
        match action {
            Action::Dock(dock) => self.dock(dock, self.display, self.config.side_y_ratio)?,
            Action::Clean if self.state.feedback.is_none() => {
                match self.cleaner.start(self.windows.island.0) {
                    Ok(true) => self.state.start_cleanup(),
                    Ok(false) => {}
                    Err(_) => {
                        self.state.start_cleanup();
                        self.state
                            .finish_cleanup(CleanupReport::default(), Instant::now());
                    }
                }
                self.dirty = true;
            }
            Action::Clean => {}
        }
        Ok(())
    }

    fn update(&mut self, now: Instant) -> Result<()> {
        if now >= self.next_fullscreen {
            self.next_fullscreen = now + FULLSCREEN_PERIOD;
            let suppressed = self.config.hide_on_fullscreen
                && self.press.is_none()
                && fullscreen::active(self.windows.island.0, self.windows.input.0);
            if self.state.suppressed != suppressed {
                self.state.suppress(suppressed);
                self.dirty = true;
            }
        }
        if self.retry_tray.is_some_and(|retry| now >= retry) {
            self.retry_tray = self.tray.install().err().map(|_| now + RETRY_TRAY);
        }
        if now >= self.next_pointer {
            self.next_pointer = now
                + if self.press.is_some() {
                    self.display.frame_period
                } else {
                    POINTER_PERIOD
                };
            self.cursor = cursor();
            if let (Some(press), Some(point)) = (self.press, self.cursor) {
                if button_is_down() {
                    self.drag(press, point)?;
                } else {
                    self.release(point)?;
                }
            }
        }
        let previous = (self.state.expanded, self.state.feedback.is_some());
        let hovered = self.cursor.is_some_and(|point| {
            let (x, y) = self.place.local(point);
            self.frame().hover_hit(x, y, !self.state.expanded)
        });
        self.state.update(now, hovered, self.press.is_some());
        self.dirty |= previous != (self.state.expanded, self.state.feedback.is_some());
        self.motion.target(&self.state, self.place.side_anchor, now);
        if self.motion.animating() && self.next_frame.is_none() {
            self.last_step = now;
            self.next_frame = Some(now + self.display.frame_period);
        }
        if self.next_frame.is_some_and(|next| now >= next) {
            self.motion
                .step(now.saturating_duration_since(self.last_step).as_secs_f32());
            self.last_step = now;
            self.next_frame = self
                .motion
                .animating()
                .then(|| now + self.display.frame_period);
            self.dirty = true;
        }
        let hover = self.cursor.and_then(|point| self.action_at(point));
        if self.hover != hover {
            self.hover = hover;
            self.dirty = true;
        }
        if self.renderer.is_none() && now >= self.retry_render {
            self.renderer = Renderer::new(
                self.windows.island.0,
                self.place.width,
                self.place.height,
                self.transparency_enabled,
            )
            .ok();
            self.retry_render = now + RETRY_RENDER;
            self.dirty = self.renderer.is_some();
        }
        let frame = self.frame();
        if self.dirty && frame.opacity > 0.0 {
            if let Some(renderer) = self.renderer.as_mut() {
                if renderer
                    .draw(frame, &self.metrics, self.theme, self.place.scale, hover)
                    .is_err()
                {
                    self.renderer = None;
                    self.retry_render = now + RETRY_RENDER;
                }
            }
        }
        let visible = frame.opacity > 0.0 && self.renderer.is_some();
        let interactive =
            visible && !self.state.suppressed && self.windows.region(frame, self.place).is_ok();
        self.windows.visibility(visible, interactive);
        self.dirty = false;
        Ok(())
    }

    fn drag(&mut self, mut press: Press, point: POINT) -> Result<()> {
        if press.action.is_some() {
            return Ok(());
        }
        let dx = (point.x - press.point.x).abs();
        let dy = (point.y - press.point.y).abs();
        if !press.dragging && (dx.max(dy) as f32) < 4.0 * self.place.scale {
            return Ok(());
        }
        press.dragging = true;
        self.press = Some(press);
        let display = Display::near(point)?;
        let mut place = display.place(
            press.starting_dock,
            display.ratio(point.y - press.side_offset),
        );
        if press.starting_dock == DockMode::Top || dx as f32 >= 48.0 * display.scale {
            place.x = point.x - (press.offset.0 * display.scale).round() as i32;
            place.y = point.y - (press.offset.1 * display.scale).round() as i32;
            if press.starting_dock != DockMode::Top {
                place.side_anchor = self.place.side_anchor;
            }
        } else if !self.state.expanded {
            self.motion.move_side_anchor(place.side_anchor);
        }
        self.set_place(place)
    }

    fn release(&mut self, point: POINT) -> Result<()> {
        let Some(press) = self.press.take() else {
            return Ok(());
        };
        let _ = unsafe { ReleaseCapture() };
        if !press.dragging {
            if let Some(action) = press
                .action
                .filter(|action| Some(*action) == self.action_at(point))
            {
                self.action(action)?;
            }
            return Ok(());
        }
        let display = Display::near(point)?;
        let ratio = display.ratio(
            point.y
                - if press.starting_dock == DockMode::Top {
                    0
                } else {
                    press.side_offset
                },
        );
        if let Some(dock) = display.near_edge(point) {
            self.dock(dock, display, ratio)
        } else if press.starting_dock == DockMode::Top
            || ((point.y - display.bounds.top).max(0) as f32) < 64.0 * display.scale
        {
            self.dock(DockMode::Top, display, self.config.side_y_ratio)
        } else {
            self.dock(press.starting_dock, self.display, self.config.side_y_ratio)
        }
    }

    fn dock(&mut self, dock: DockMode, display: Display, ratio: f32) -> Result<()> {
        let place = display.place(dock, ratio);
        if self.state.dock != dock || dock != DockMode::Top {
            self.motion = Motion::new(dock, place.side_anchor);
        }
        self.state.dock_at(dock);
        self.display = display;
        self.set_place(place)?;
        self.config.dock_mode = dock;
        self.config.monitor_device = display.device_name();
        self.config.side_y_ratio = ratio;
        self.settings.save(self.config.clone());
        self.dirty = true;
        Ok(())
    }

    fn set_place(&mut self, place: Placement) -> Result<()> {
        let resized = self.place.width != place.width || self.place.height != place.height;
        let moved = self.place.x != place.x || self.place.y != place.y;
        if moved || resized {
            self.windows.place(place, resized)?;
        }
        if resized
            && self
                .renderer
                .as_mut()
                .is_some_and(|renderer| renderer.resize(place.width, place.height).is_err())
        {
            self.renderer = None;
            self.retry_render = Instant::now();
        }
        self.dirty |= resized
            || place.scale != self.place.scale
            || place.side_anchor != self.place.side_anchor;
        self.place = place;
        Ok(())
    }
}

fn cursor() -> Option<POINT> {
    let mut point = POINT::default();
    unsafe { GetCursorPos(&mut point).ok()? };
    Some(point)
}

fn button_is_down() -> bool {
    unsafe {
        let button = if GetSystemMetrics(SM_SWAPBUTTON) == 0 {
            VK_LBUTTON
        } else {
            VK_RBUTTON
        };
        GetAsyncKeyState(i32::from(button.0)) < 0
    }
}

pub fn run(instance: Instance, config: Config) -> Result<()> {
    App::new(instance, config)?.run()
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::Graphics::Dwm::DwmFlush;
    use windows::Win32::UI::HiDpi::{
        DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetThreadDpiAwarenessContext,
    };

    #[test]
    fn places_top_and_side_on_scaled_displays() {
        for scale in [1.0, 1.25, 1.5, 2.0] {
            let display = Display {
                bounds: RECT {
                    left: -2560,
                    top: -50,
                    right: 0,
                    bottom: 1390,
                },
                work: RECT {
                    left: -2560,
                    top: -50,
                    right: 0,
                    bottom: 1350,
                },
                device: [0; 32],
                scale,
                frame_period: Duration::from_millis(7),
            };
            let top = display.place(DockMode::Top, 0.5);
            assert!((2 * top.x + top.width + 2560).abs() <= 1);
            assert_eq!(top.y, -50);
            let left = display.place(DockMode::Left, 0.0);
            let right = display.place(DockMode::Right, 1.0);
            assert_eq!(left.x, -2560);
            assert_eq!(right.x + right.width, 0);
            assert_eq!(left.side_anchor, TAB_HEIGHT / 2.0);
            assert!((right.side_anchor - (SIDE_HEIGHT - TAB_HEIGHT / 2.0)).abs() <= 1.0 / scale);
            assert_eq!(
                display.near_edge(POINT { x: -2559, y: -5 }),
                Some(DockMode::Left)
            );
            assert_eq!(
                display.near_edge(POINT { x: -1, y: -5 }),
                Some(DockMode::Right)
            );
            assert_eq!(display.near_edge(POINT { x: -1900, y: -5 }), None);
        }
    }

    #[test]
    #[ignore = "requires an interactive Windows desktop"]
    fn desktop_composition_and_native_hit_testing() {
        unsafe { SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
        let _runtime = crate::Runtime::start().unwrap();
        let display = Display::resolve("").unwrap();
        let place = display.place(DockMode::Top, 0.5);
        let mut windows = Windows::new(place).unwrap();
        let mut renderer =
            Renderer::new(windows.island.0, place.width, place.height, true).unwrap();
        let state = IslandState::new(DockMode::Top);
        let motion = Motion::new(DockMode::Top, place.side_anchor);
        let frame = motion.frame(&state, place.side_anchor);
        renderer
            .draw(
                frame,
                &MetricsSnapshot::default(),
                ThemeMode::Dark,
                place.scale,
                None,
            )
            .unwrap();
        windows.region(frame, place).unwrap();
        windows.visibility(true, true);
        unsafe {
            DwmFlush().unwrap();
        }
        let at = |x: f32, y: f32| POINT {
            x: place.x + (x * place.scale).round() as i32,
            y: place.y + (y * place.scale).round() as i32,
        };
        assert_eq!(
            unsafe { WindowFromPoint(at(TOP_WIDTH / 2.0, 25.0)) },
            windows.input.0
        );
        for point in [at(1.0, 1.0), at(34.0, 9.0), at(TOP_WIDTH / 2.0, 99.0)] {
            let target = unsafe { WindowFromPoint(point) };
            assert_ne!(target, windows.island.0);
            assert_ne!(target, windows.input.0);
        }
        let has_backdrop = renderer.has_backdrop();
        println!("Composition backdrop active: {has_backdrop}");
        renderer.set_transparency_enabled(false).unwrap();
        assert!(!renderer.has_backdrop());
        renderer
            .draw(
                frame,
                &MetricsSnapshot::default(),
                ThemeMode::Light,
                place.scale,
                None,
            )
            .unwrap();
        renderer.set_transparency_enabled(true).unwrap();
        assert_eq!(renderer.has_backdrop(), has_backdrop);
        println!("Composition visibility updated without rebuilding the HWND");
        windows.visibility(false, false);
    }

    #[test]
    #[ignore = "requires Windows desktop composition"]
    fn recreates_composition_on_the_same_hwnd() {
        unsafe { SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
        let _runtime = crate::Runtime::start().unwrap();
        let place = Display::resolve("").unwrap().place(DockMode::Top, 0.5);
        let mut windows = Windows::new(place).unwrap();
        let state = IslandState::new(DockMode::Top);
        let motion = Motion::new(DockMode::Top, place.side_anchor);
        let frame = motion.frame(&state, place.side_anchor);
        let mut renderer =
            Renderer::new(windows.island.0, place.width, place.height, true).unwrap();
        let has_backdrop = renderer.has_backdrop();
        renderer
            .draw(
                frame,
                &MetricsSnapshot::default(),
                ThemeMode::Dark,
                place.scale,
                None,
            )
            .unwrap();
        windows.visibility(true, false);
        unsafe { DwmFlush().unwrap() };
        for attempt in 1..=8 {
            drop(renderer);
            renderer = Renderer::new(windows.island.0, place.width, place.height, true)
                .unwrap_or_else(|error| {
                    panic!("recreate renderer {attempt} on the same HWND: {error}")
                });
            assert_eq!(renderer.has_backdrop(), has_backdrop);
            renderer
                .draw(
                    frame,
                    &MetricsSnapshot::default(),
                    ThemeMode::Light,
                    place.scale,
                    None,
                )
                .unwrap();
        }
        println!(
            "Composition recreated eight times on the same HWND, backdrop active: {has_backdrop}"
        );
        windows.visibility(false, false);
    }

    #[test]
    #[ignore = "requires an interactive Windows desktop and Explorer tray"]
    fn runs_native_app_message_loop_and_single_instance() {
        // This thread-aware context matches the production executable's manifest.
        unsafe { SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
        let _runtime = crate::Runtime::start().unwrap();
        let instance = Instance::acquire()
            .unwrap()
            .expect("XiLan is already running");
        let app = App::new(
            instance,
            Config {
                hide_on_fullscreen: false,
                ..Config::default()
            },
        )
        .unwrap();
        assert!(
            app.retry_tray.is_none(),
            "Explorer tray icon was not registered"
        );
        let mut delay = 3;
        if let Some(seconds) = std::env::var("XILAN_SMOKE_SECONDS")
            .ok()
            .and_then(|value| value.parse::<u64>().ok())
        {
            delay = seconds.clamp(2, 60);
        }
        let target = app.windows.island.0.0 as usize;
        println!("XiLan smoke PID {} for {delay} seconds", std::process::id());
        let duplicate = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(250));
            let rejected = Instance::acquire().is_ok_and(|instance| instance.is_none());
            std::thread::sleep(Duration::from_secs(delay));
            unsafe {
                PostMessageW(Some(HWND(target as _)), WM_CLOSE, WPARAM(0), LPARAM(0)).unwrap()
            };
            rejected
        });
        app.run().unwrap();
        assert!(duplicate.join().unwrap());
    }
}
