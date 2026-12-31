use std::cell::{Cell, RefCell};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{
    COLORREF, HANDLE, HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WAIT_FAILED, WAIT_OBJECT_0,
    WPARAM,
};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::{
    CREATE_WAITABLE_TIMER_HIGH_RESOLUTION, CreateWaitableTimerExW, SetWaitableTimer,
    TIMER_ALL_ACCESS,
};
use windows::Win32::UI::HiDpi::{
    GetDpiForMonitor, GetDpiForSystem, GetDpiForWindow, GetSystemMetricsForDpi, MDT_EFFECTIVE_DPI,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, GetCapture, ReleaseCapture, SetCapture, VK_ESCAPE, VK_LBUTTON, VK_RBUTTON,
};
use windows::Win32::UI::Shell::NIN_SELECT;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{BOOL, Error, PCWSTR, Result, w};

use crate::cleaner::{Cleaner, CleanupReport};
use crate::config::{Config, DockMode};
use crate::monitor::{MetricsSnapshot, Monitor, WM_APP_METRICS_UPDATED};
use crate::render::{
    Action, Frame, Highlight, LIFT_SHIFT, Motion, Renderer, SIDE_HEIGHT, SIDE_WIDTH, Spring,
    TOP_HEIGHT, TOP_WIDTH, theme,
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
    Settings,
    Theme,
    Layout,
    ResetRenderer,
    RestoreTray,
    Menu(POINT),
    Press(POINT),
    Move(POINT),
    Release(POINT),
    Cancel,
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
    // TrackPopupMenu runs a nested loop. Let the outer loop process cancellation
    // and exit even if the pointer is still over a disabled cleanup item.
    if matches!(msg, WM_CANCELMODE | WM_CLOSE) {
        let _ = unsafe { EndMenu() };
    }
    let event = match msg {
        WM_MOUSEACTIVATE => return LRESULT(MA_NOACTIVATE as isize),
        WM_CLOSE => Event::Exit,
        WM_APP_SHOW => Event::Reveal,
        WM_APP_METRICS_UPDATED => Event::Metrics,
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
        WM_CAPTURECHANGED | WM_CANCELMODE => Event::Cancel,
        WM_MOUSEMOVE if wparam.0 & 1 == 0 => return LRESULT(0),
        WM_LBUTTONDOWN | WM_LBUTTONUP | WM_MOUSEMOVE => {
            let mut point = unpack_point(lparam.0 as usize);
            if !unsafe { ClientToScreen(hwnd, &mut point) }.as_bool() {
                return LRESULT(0);
            }
            match msg {
                WM_LBUTTONDOWN => Event::Press(point),
                WM_LBUTTONUP => Event::Release(point),
                _ => Event::Move(point),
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

struct Icon {
    handle: HICON,
    owned: bool,
}

impl Icon {
    fn load(module: HINSTANCE, metric: SYSTEM_METRICS_INDEX) -> Result<Self> {
        let size = unsafe { GetSystemMetricsForDpi(metric, GetDpiForSystem()) };
        let resource = PCWSTR(101usize as _);
        unsafe {
            match LoadImageW(
                Some(module),
                resource,
                IMAGE_ICON,
                size,
                size,
                LR_DEFAULTCOLOR,
            ) {
                Ok(image) => Ok(Self {
                    handle: HICON(image.0),
                    owned: true,
                }),
                Err(_) => Ok(Self {
                    handle: LoadIconW(None, IDI_APPLICATION)?,
                    owned: false,
                }),
            }
        }
    }
}

impl Drop for Icon {
    fn drop(&mut self) {
        if self.owned {
            let _ = unsafe { DestroyIcon(self.handle) };
        }
    }
}

struct WindowClass {
    name: PCWSTR,
    instance: HINSTANCE,
}

impl WindowClass {
    fn register(
        name: PCWSTR,
        instance: HINSTANCE,
        background: HBRUSH,
        large: &Icon,
        small: &Icon,
    ) -> Result<Self> {
        let data = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(window_proc),
            hInstance: instance,
            hIcon: large.handle,
            hIconSm: small.handle,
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
    // Both classes and the tray borrow these handles until unregistered.
    _large_icon: Icon,
    small_icon: Icon,
    region_key: Option<[i32; 5]>,
    island_visible: bool,
    input_visible: bool,
}

impl Windows {
    fn new(place: Placement) -> Result<Self> {
        let module = HINSTANCE(unsafe { GetModuleHandleW(PCWSTR::null())? }.0);
        let large = Icon::load(module, SM_CXICON)?;
        let small = Icon::load(module, SM_CXSMICON)?;
        let island_class =
            WindowClass::register(WINDOW_CLASS, module, HBRUSH::default(), &large, &small)?;
        let input_class = WindowClass::register(
            INPUT_CLASS,
            module,
            HBRUSH(unsafe { GetStockObject(BLACK_BRUSH) }.0),
            &large,
            &small,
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
            _large_icon: large,
            small_icon: small,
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
        let (area, w, h) = if dock == DockMode::Top {
            (self.bounds, TOP_WIDTH, TOP_HEIGHT)
        } else {
            (self.work, SIDE_WIDTH, SIDE_HEIGHT)
        };
        let screen_width = (area.right - area.left).max(1);
        let screen_height = (area.bottom - area.top).max(1);
        let scale = self
            .scale
            .min(screen_width as f32 / w)
            .min(screen_height as f32 / h);
        let width = (w * scale).round() as i32;
        let height = (h * scale).round() as i32;
        let offset = |range: i32| (range as f32 * ratio.clamp(0.0, 1.0)).round() as i32;
        let x = match dock {
            DockMode::Top => area.left + offset(screen_width - width),
            DockMode::Left => area.left,
            DockMode::Right => area.right - width,
        };
        let y = if dock == DockMode::Top {
            area.top
        } else {
            area.top + offset(screen_height - height)
        };
        Placement {
            x,
            y,
            width,
            height,
            scale,
        }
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
    moved: bool,
    threshold: f32,
    release_pending: bool,
}

impl Press {
    fn missed_release(&mut self, down: bool) -> bool {
        // GetAsyncKeyState can see the button go up just before WM_LBUTTONUP
        // reaches this thread. Give the real click one more message pump turn.
        let pending = self.release_pending;
        self.release_pending = !down;
        pending && !down
    }

    fn track(&mut self, point: POINT) {
        let distance = (point.x - self.point.x)
            .abs()
            .max((point.y - self.point.y).abs());
        self.moved |= distance as f32 >= self.threshold;
    }

    fn along_side(self, display: Display, point: POINT) -> bool {
        ((point.x - self.point.x).abs() as f32) < 48.0 * display.scale
    }

    fn target(self, display: Display, point: POINT, origin: DockMode) -> (DockMode, f32) {
        let dock = if let Some(edge) = display.near_edge(point) {
            edge
        } else if origin != DockMode::Top
            && (self.along_side(display, point)
                || (point.y - display.bounds.top) as f32 >= 64.0 * display.scale)
        {
            origin
        } else {
            DockMode::Top
        };
        // Keep the original grab point in DIPs. When changing edges the new
        // shape is centered on the cursor along its available travel.
        let place = display.place(dock, 0.0);
        let (position, range) = if dock == DockMode::Top {
            let grab = if origin == dock {
                self.offset.0
            } else {
                TOP_WIDTH / 2.0
            };
            (
                point.x - place.x - (grab * place.scale).round() as i32,
                display.bounds.right - place.x - place.width,
            )
        } else {
            let grab = if origin != DockMode::Top {
                self.offset.1
            } else {
                SIDE_HEIGHT / 2.0
            };
            (
                point.y - place.y - (grab * place.scale).round() as i32,
                display.work.bottom - place.y - place.height,
            )
        };
        let ratio = if range > 0 {
            (position as f32 / range as f32).clamp(0.0, 1.0)
        } else {
            0.5
        };
        (dock, ratio)
    }
}

// The first 16 DIP are taken up by the glass itself. Give back the last
// 4 DIP of resistance gradually so the grabbed field follows the cursor.
fn side_pull(distance: f32, vertical: f32) -> (f32, f32) {
    let lift = distance.max((vertical * 0.2).min(4.0)).clamp(0.0, 16.0) / 16.0;
    let tension = ((32.0 - distance) * 0.25).clamp(0.0, 4.0);
    (lift, (distance - LIFT_SHIFT - tension).max(0.0))
}

struct Snap {
    from: Placement,
    to: Placement,
    lift: f32,
    remaining: Spring,
}

impl Snap {
    fn new(from: Placement, to: Placement, lift: f32) -> Self {
        let mut remaining = Spring::new(100.0);
        remaining.target = 0.0;
        Self {
            from,
            to,
            lift,
            remaining,
        }
    }

    fn step(&mut self, seconds: f32) -> (Placement, f32) {
        self.remaining.step(seconds * 1.6);
        let fraction = self.remaining.value / 100.0;
        // Retract the trailing corners only after the window reaches the edge.
        // Reflect a small overshoot inwards, even after a long throw.
        let dx = self.from.x - self.to.x;
        let inset = LIFT_SHIFT * self.to.scale;
        let travel = (dx.abs() as f32 + self.lift * inset) * fraction;
        let gap = if travel < 0.0 {
            (-travel).min(3.0 * self.to.scale)
        } else {
            travel
        };
        let mut place = self.to;
        let lift = (gap / inset).min(self.lift);
        place.x += dx.signum() * (gap - lift * inset).round() as i32;
        place.y += ((self.from.y - place.y) as f32 * fraction.abs()).round() as i32;
        (place, lift)
    }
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

    fn wait(&self, duration: Duration, animate: bool, cleanup: Option<HANDLE>) -> Result<bool> {
        if duration.is_zero() && cleanup.is_none() {
            return Ok(false);
        }
        let mut timeout = duration
            .as_nanos()
            .div_ceil(1_000_000)
            .min(u128::from(u32::MAX - 2)) as u32;
        let mut handles = [HANDLE::default(); 2];
        let mut count = 0;
        if let Some(worker) = cleanup {
            handles[0] = worker;
            count = 1;
        }
        if let Some(timer) = self.0.as_ref().filter(|_| animate && !duration.is_zero()) {
            let due_time = -(duration.as_nanos().div_ceil(100).min(i64::MAX as u128) as i64);
            if unsafe { SetWaitableTimer(timer.0, &due_time, 0, None, None, false) }.is_ok() {
                handles[count] = timer.0;
                count += 1;
                timeout += 2;
            }
        }
        let status = unsafe {
            MsgWaitForMultipleObjectsEx(
                Some(&handles[..count]),
                timeout,
                QS_ALLINPUT,
                MWMO_INPUTAVAILABLE,
            )
        };
        if status == WAIT_FAILED {
            return Err(Error::from_thread());
        }
        // A signaled thread handle means execution (including privilege restoration)
        // has ended. Only then may the UI collect the result without blocking.
        Ok(cleanup.is_some() && status == WAIT_OBJECT_0)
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
    lift: f32,
    snap: Option<Snap>,
    display: Display,
    place: Placement,
    theme: ThemeMode,
    transparency_enabled: bool,
    cursor: Option<POINT>,
    hover: Option<Highlight>,
    hover_since: Instant,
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
        let place = display.place(config.dock_mode, config.dock_ratio());
        let windows = Windows::new(place)?;
        let current_dpi = unsafe { GetDpiForWindow(windows.island.0) };
        if current_dpi != 0 {
            display.scale = current_dpi as f32 / 96.0;
        }
        let place = display.place(config.dock_mode, config.dock_ratio());
        windows.place(place, true)?;
        let transparency_enabled = theme::transparency_enabled();
        let renderer = Renderer::new(
            windows.island.0,
            place.width,
            place.height,
            transparency_enabled,
        )?;
        let tray = Tray::new(windows.island.0, windows.small_icon.handle);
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
            motion: Motion::new(config.dock_mode),
            lift: 0.0,
            snap: None,
            config,
            display,
            place,
            theme: theme::current(),
            transparency_enabled,
            cursor: None,
            hover: None,
            hover_since: now,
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
        let mut events = Vec::new();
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
            // Event handlers can synchronously queue more events. Retain both buffers.
            EVENTS.with_borrow_mut(|pending| std::mem::swap(pending, &mut events));
            for event in events.drain(..) {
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
            if timer.wait(
                deadline.saturating_duration_since(Instant::now()),
                self.next_frame.is_some() || self.press.is_some(),
                self.cleaner.handle(),
            )? && let Some(report) = self.cleaner.take_result()
            {
                if let Some(memory) = report.measurement {
                    self.metrics.set_memory(memory.total, memory.available);
                }
                self.state.finish_cleanup(report, Instant::now());
                self.dirty = true;
            }
        }
        Ok(())
    }

    fn frame(&self) -> Frame {
        self.motion
            .frame(&self.state)
            .pulled(self.lift, self.place.scale)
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
            Event::Reveal => {
                self.cancel_press()?;
                self.state.reveal(now);
            }
            Event::Metrics => {
                self.monitor.copy_to(&mut self.metrics);
                self.dirty = true;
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
            Event::Layout if self.press.is_some_and(|press| press.moved) => {}
            Event::Layout | Event::ResetRenderer => {
                self.cancel_press()?;
                self.snap = None;
                self.lift = 0.0;
                self.dirty = true;
                self.display = Display::resolve(&self.config.monitor_device)?;
                self.set_place(
                    self.display
                        .place(self.state.dock, self.config.dock_ratio()),
                )?;
                if matches!(event, Event::ResetRenderer) {
                    self.renderer = None;
                    self.retry_render = now;
                }
            }
            Event::RestoreTray => self.retry_tray = Some(now),
            Event::Menu(point) => {
                self.cancel_press()?;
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
                        unsafe { SetCapture(self.windows.input.0) };
                        if unsafe { GetCapture() } == self.windows.input.0 {
                            // A new press can interrupt a snap halfway home.
                            let shift = self.lift * LIFT_SHIFT;
                            let grab_x = match self.state.dock {
                                DockMode::Left => local.0 - shift,
                                DockMode::Right => local.0 + shift,
                                DockMode::Top => local.0,
                            };
                            self.press = Some(Press {
                                point,
                                offset: (grab_x, local.1),
                                action: self.action_at(point),
                                moved: false,
                                threshold: 4.0 * self.place.scale,
                                release_pending: false,
                            });
                            self.next_pointer = now;
                        }
                    }
                }
            }
            Event::Move(point) => {
                if let Some(press) = &mut self.press {
                    press.track(point);
                }
            }
            Event::Release(point) => self.release(point, true)?,
            Event::Cancel => self.cancel_press()?,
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
            self.state.cleaning(),
        )? {
            match command {
                Command::Island(action) => self.action(action, false)?,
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

    fn action(&mut self, action: Action, from_panel: bool) -> Result<()> {
        match action {
            Action::Dock(dock) => {
                let ratio = if dock == DockMode::Top {
                    self.config.top_x_ratio
                } else {
                    self.config.side_y_ratio
                };
                if self.state.dock == dock {
                    self.state.dock_at(dock);
                }
                self.dock(dock, self.display, ratio, false)?;
            }
            Action::Collapse => self.state.click_side(),
            Action::Minimize => self.state.minimize(),
            Action::Clean if !self.state.cleaning() => {
                match self.cleaner.start() {
                    Ok(true) => self.state.start_cleanup(from_panel),
                    Ok(false) => return Ok(()),
                    Err(error) => self.state.finish_cleanup(
                        CleanupReport {
                            last_error: error.raw_os_error().unwrap_or(-1),
                            ..Default::default()
                        },
                        Instant::now(),
                    ),
                }
                self.dirty = true;
            }
            Action::Clean | Action::Cleaning => {}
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
            if let Some(press) = &mut self.press {
                if unsafe { GetCapture() } != self.windows.input.0
                    || unsafe { GetAsyncKeyState(i32::from(VK_ESCAPE.0)) } < 0
                    || self.cursor.is_none()
                {
                    self.cancel_press()?;
                } else if let Some(point) = self.cursor {
                    let down = button_is_down();
                    if press.missed_release(down) {
                        // A background, no-activate window can miss the up event
                        // outside its region. Polling may finish a drag, never a click.
                        self.release(point, false)?;
                    } else if down {
                        self.drag(point)?;
                    }
                }
            }
        }
        let previous = (self.state.view, self.state.feedback.is_some());
        let hovered = self.cursor.is_some_and(|point| {
            let (x, y) = self.place.local(point);
            self.frame().shape.contains(x, y)
        });
        self.state.update(now, hovered, self.press.is_some());
        self.dirty |= previous != (self.state.view, self.state.feedback.is_some());
        self.motion.target(&self.state);
        if self.animating() && self.next_frame.is_none() {
            self.last_step = now;
            self.next_frame = Some(now + self.display.frame_period);
        }
        if self.next_frame.is_some_and(|next| now >= next) {
            let elapsed = now.saturating_duration_since(self.last_step).as_secs_f32();
            if let Some(snap) = &mut self.snap
                && self.press.is_none()
            {
                let (place, lift) = snap.step(elapsed);
                if !snap.remaining.animating() {
                    // The outline can settle on its last pixel well before the
                    // spring stops. Release the drag resources without redrawing it.
                    if snap.lift > 0.0
                        && let Some(renderer) = &self.renderer
                    {
                        renderer.trim();
                    }
                    self.snap = None;
                }
                self.move_pulled(place, lift)?;
            }
            if self.motion.animating() {
                self.motion.step(elapsed);
                self.dirty = true;
            }
            self.last_step = now;
            self.next_frame = self.animating().then(|| now + self.display.frame_period);
        }
        let action = self
            .cursor
            .and_then(|point| self.action_at(point))
            .filter(|action| {
                self.press
                    .is_none_or(|press| !press.moved && press.action == Some(*action))
            });
        if action != self.hover.map(|hover| hover.action) || self.press.is_some() {
            self.hover_since = now;
        }
        let hover = action.map(|action| Highlight {
            action,
            pressed: self.press.is_some(),
            show_hint: now - self.hover_since >= Duration::from_millis(450),
        });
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

    fn animating(&self) -> bool {
        self.motion.animating() || (self.snap.is_some() && self.press.is_none())
    }

    fn move_pulled(&mut self, place: Placement, lift: f32) -> Result<()> {
        let pixels = (LIFT_SHIFT * place.scale).round().max(1.0);
        let lift = (lift * pixels).round() / pixels;
        self.dirty |= self.lift != lift;
        self.lift = lift;
        self.set_place(place)
    }

    fn drag(&mut self, point: POINT) -> Result<()> {
        let Some(press) = &mut self.press else {
            return Ok(());
        };
        press.track(point);
        if !press.moved || press.action.is_some() {
            return Ok(());
        }
        self.snap = None;
        let bounds = self.display.bounds;
        let display = if (bounds.left..bounds.right).contains(&point.x)
            && (bounds.top..bounds.bottom).contains(&point.y)
        {
            self.display
        } else {
            Display::near(point)?
        };
        let origin = self.state.dock;
        let mut place = display.place(origin, 0.0);
        let x = point.x - (press.offset.0 * place.scale).round() as i32;
        place.y = (point.y - (press.offset.1 * place.scale).round() as i32)
            .clamp(display.bounds.top, display.bounds.bottom - place.height);
        if origin == DockMode::Top {
            place.x = x.clamp(display.bounds.left, display.bounds.right - place.width);
            if ((point.y - display.bounds.top) as f32) < 64.0 * display.scale {
                place.y = display.bounds.top;
            }
            return self.set_place(place);
        }
        if press.along_side(display, point) {
            place.y = place
                .y
                .clamp(display.work.top, display.work.bottom - place.height);
        }
        let sign = if origin == DockMode::Left { 1 } else { -1 };
        let distance = (x - place.x) as f32 * sign as f32 / place.scale;
        let vertical = (point.y - press.point.y).abs() as f32 / place.scale;
        let (lift, travel) = side_pull(distance, vertical);
        place.x += sign * (travel * place.scale).round() as i32;
        // Clamp the actual silhouette, not the transparent half of the HWND.
        let rect = self
            .motion
            .frame(&self.state)
            .pulled(lift, place.scale)
            .shape;
        if origin == DockMode::Left {
            place.x = place
                .x
                .min(display.bounds.right - ((rect.x + rect.w) * place.scale).ceil() as i32);
        } else {
            place.x = place
                .x
                .max(display.bounds.left - (rect.x * place.scale).floor() as i32);
        }
        self.move_pulled(place, lift)
    }

    fn cancel_press(&mut self) -> Result<()> {
        if self.press.take().is_some() {
            self.snap = None;
            self.lift = 0.0;
            if unsafe { GetCapture() } == self.windows.input.0 {
                let _ = unsafe { ReleaseCapture() };
            }
            self.set_place(
                self.display
                    .place(self.state.dock, self.config.dock_ratio()),
            )?;
            self.dirty = true;
        }
        Ok(())
    }

    fn release(&mut self, point: POINT, allow_click: bool) -> Result<()> {
        if unsafe { GetCapture() } != self.windows.input.0 {
            return self.cancel_press();
        }
        let Some(mut press) = self.press.take() else {
            return Ok(());
        };
        let _ = unsafe { ReleaseCapture() };
        self.next_pointer = Instant::now();
        press.track(point);
        if press.moved {
            if press.action.is_none() {
                let display = Display::near(point)?;
                let (dock, ratio) = press.target(display, point, self.state.dock);
                self.dock(dock, display, ratio, true)?;
            }
        } else if allow_click && press.action == self.action_at(point) {
            if let Some(action) = press.action {
                self.action(action, true)?;
            } else {
                let (x, y) = self.place.local(point);
                if self.frame().shape.contains(x, y) {
                    self.state.click_side();
                }
            }
        }
        Ok(())
    }

    fn dock(&mut self, dock: DockMode, display: Display, ratio: f32, dragged: bool) -> Result<()> {
        let target = display.place(dock, ratio);
        let mut from = self.place;
        let mut lift = self.lift;
        self.snap = None;
        if self.state.dock != dock {
            self.motion = Motion::new(dock);
            self.state.dock_at(dock);
            from = target;
            if dock == DockMode::Top {
                lift = 0.0;
                from.y += (12.0 * target.scale).round() as i32;
            } else {
                lift = 1.0;
            }
        }
        if dragged
            && from.scale == target.scale
            && (from.x != target.x || from.y != target.y || lift > 0.0)
        {
            self.snap = Some(Snap::new(from, target, lift));
            self.move_pulled(from, lift)?;
        } else {
            self.move_pulled(target, 0.0)?;
        }
        self.display = display;
        self.config.dock_mode = dock;
        self.config.monitor_device = display.device_name();
        match dock {
            DockMode::Top => self.config.top_x_ratio = ratio,
            DockMode::Left | DockMode::Right => self.config.side_y_ratio = ratio,
        }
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
        if resized && let Some(renderer) = &mut self.renderer {
            renderer.resize(place.width, place.height);
        }
        self.dirty |= resized || place.scale != self.place.scale;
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
    fn moving_past_the_threshold_cancels_a_click_even_after_returning() {
        for action in [None, Some(Action::Clean), Some(Action::Minimize)] {
            let mut press = Press {
                point: POINT { x: 82, y: 212 },
                offset: (0.0, 0.0),
                action,
                moved: false,
                threshold: 6.0,
                release_pending: false,
            };
            press.track(POINT { x: 77, y: 214 });
            assert!(!press.moved);
            press.track(POINT { x: 82, y: 218 });
            press.track(press.point);
            assert!(press.moved);
        }
    }

    #[test]
    fn pull_tracks_the_grab_without_a_jump_at_the_docking_threshold() {
        let mut previous = 0.0;
        for step in 0..300 {
            let distance = step as f32 / 4.0;
            let (lift, travel) = side_pull(distance, 0.0);
            let position = travel + LIFT_SHIFT * lift;
            assert!((0.0..=0.32).contains(&(position - previous)));
            assert!((0.0..=4.0).contains(&(distance - position)));
            if distance >= 32.0 {
                assert_eq!(position, distance);
            }
            previous = position;
        }
        assert_eq!(side_pull(-100.0, 90.0), (0.25, 0.0));
    }

    #[test]
    fn snap_finishes_on_pixel_bounds_at_all_refresh_rates() {
        for hz in [60, 120, 144, 240] {
            for dx in [-2100, -100, 0, 100, 2100] {
                let target = Placement {
                    x: -2180,
                    y: 40,
                    width: 318,
                    height: 345,
                    scale: 1.5,
                };
                let mut from = target;
                from.x += dx;
                from.y += 48;
                let mut snap = Snap::new(from, target, 1.0);
                for _ in 0..hz / 2 {
                    let (place, lift) = snap.step(1.0 / hz as f32);
                    assert!((0.0..=1.0).contains(&lift));
                    assert!((target.y..=from.y).contains(&place.y));
                    assert!((from.x.min(target.x)..=from.x.max(target.x)).contains(&place.x));
                    if place.x != target.x {
                        assert_eq!(lift, 1.0);
                    }
                }
                assert!(!snap.remaining.animating());
                let (place, lift) = snap.step(1.0);
                assert_eq!((place.x, place.y, lift), (target.x, target.y, 0.0));
            }
        }
    }

    #[test]
    fn polling_allows_the_real_release_message_to_arrive() {
        let mut press = Press {
            point: POINT::default(),
            offset: (0.0, 0.0),
            action: Some(Action::Clean),
            moved: false,
            threshold: 4.0,
            release_pending: false,
        };
        assert!(!press.missed_release(false));
        assert!(!press.missed_release(true));
        assert!(!press.missed_release(false));
        assert!(press.missed_release(false));
    }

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
            assert_eq!(left.y, display.work.top);
            assert_eq!(right.y + right.height, display.work.bottom);
            assert_eq!(
                display.near_edge(POINT { x: -2559, y: -5 }),
                Some(DockMode::Left)
            );
            assert_eq!(
                display.near_edge(POINT { x: -1, y: -5 }),
                Some(DockMode::Right)
            );
            assert_eq!(display.near_edge(POINT { x: -1900, y: -5 }), None);
            let press = Press {
                point: POINT { x: -2450, y: 128 },
                offset: (82.0, 92.0),
                action: None,
                moved: true,
                threshold: 4.0 * scale,
                release_pending: false,
            };
            for x in [-2430, -1820, -790, -120] {
                let (dock, ratio) = press.target(display, POINT { x, y: -20 }, DockMode::Top);
                assert_eq!(dock, DockMode::Top);
                let moved = display.place(dock, ratio);
                let expected = (x - (82.0 * scale).round() as i32)
                    .clamp(display.bounds.left, display.bounds.right - top.width);
                assert_eq!(moved.x, expected);
                assert_eq!(moved.y, display.bounds.top);
            }
            for (point, target) in [
                (POINT { x: -2450, y: 980 }, DockMode::Left),
                (POINT { x: -1, y: 500 }, DockMode::Right),
                (POINT { x: -800, y: -35 }, DockMode::Top),
            ] {
                let (dock, ratio) = press.target(display, point, DockMode::Left);
                assert_eq!(dock, target);
                assert!((0.0..=1.0).contains(&ratio));
            }
            let small = RECT {
                left: 10,
                right: 370,
                top: 0,
                bottom: 280,
            };
            let narrow = Display {
                bounds: small,
                work: small,
                ..display
            };
            for dock in [DockMode::Top, DockMode::Left, DockMode::Right] {
                let place = narrow.place(dock, 1.0);
                assert!(place.x >= small.left && place.x + place.width <= small.right);
                assert!(place.y >= small.top && place.y + place.height <= small.bottom);
            }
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
        let motion = Motion::new(DockMode::Top);
        let frame = motion.frame(&state);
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

        // Switch between the compact backing store and the full animation canvas
        // on one live device, including scale changes while compact.
        for scale in [1.0, 1.25, 1.5, 2.0, 1.0] {
            let mut display = display;
            display.scale = scale;
            for dock in [DockMode::Top, DockMode::Left, DockMode::Right] {
                let place = display.place(dock, 0.5);
                renderer.resize(place.width, place.height);
                let mut motion = Motion::new(dock);
                let mut state = IslandState::new(dock);
                use crate::state::View;
                for view in [
                    View::Compact,
                    View::Expanded,
                    View::Compact,
                    View::Bubble,
                    View::Compact,
                ] {
                    if dock == DockMode::Top && view == View::Bubble {
                        continue;
                    }
                    state.view = view;
                    motion.target(&state);
                    for elapsed in [0.09, 1.0] {
                        motion.step(elapsed);
                        renderer
                            .draw(
                                motion.frame(&state),
                                &MetricsSnapshot::default(),
                                ThemeMode::Dark,
                                scale,
                                None,
                            )
                            .unwrap();
                    }
                }
                assert_eq!(renderer.has_backdrop(), has_backdrop);
            }
        }
    }

    #[test]
    #[ignore = "requires Windows desktop composition"]
    fn recreates_composition_on_the_same_hwnd() {
        unsafe { SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
        let _runtime = crate::Runtime::start().unwrap();
        let place = Display::resolve("").unwrap().place(DockMode::Top, 0.5);
        let mut windows = Windows::new(place).unwrap();
        let state = IslandState::new(DockMode::Top);
        let motion = Motion::new(DockMode::Top);
        let frame = motion.frame(&state);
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
