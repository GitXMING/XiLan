mod cleaner;
mod config;
mod monitor;
mod platform;
mod render;
mod state;

use std::io::Write;
use std::thread;
use std::time::{Duration, Instant};

use windows::System::DispatcherQueueController;
use windows::Win32::System::Console::{
    ATTACH_PARENT_PROCESS, AttachConsole, GetStdHandle, STD_OUTPUT_HANDLE,
};
use windows::Win32::System::WinRT::{
    CreateDispatcherQueueController, DQTAT_COM_NONE, DQTYPE_THREAD_CURRENT, DispatcherQueueOptions,
    RO_INIT_SINGLETHREADED, RoInitialize, RoUninitialize,
};
use windows::Win32::UI::WindowsAndMessaging::{
    DispatchMessageW, MSG, MWMO_INPUTAVAILABLE, MsgWaitForMultipleObjectsEx, PM_REMOVE,
    PeekMessageW, QS_ALLINPUT, TranslateMessage,
};
use windows::core::{Error, Result};

struct Runtime(Option<DispatcherQueueController>);

impl Runtime {
    fn start() -> Result<Self> {
        unsafe {
            RoInitialize(RO_INIT_SINGLETHREADED)?;
            match CreateDispatcherQueueController(DispatcherQueueOptions {
                dwSize: size_of::<DispatcherQueueOptions>() as u32,
                threadType: DQTYPE_THREAD_CURRENT,
                apartmentType: DQTAT_COM_NONE,
            }) {
                Ok(controller) => Ok(Self(Some(controller))),
                Err(error) => {
                    RoUninitialize();
                    Err(error)
                }
            }
        }
    }
}

impl Drop for Runtime {
    fn drop(&mut self) {
        let controller = self.0.take().expect("dispatcher queue controller is live");
        if let Ok(shutdown) = controller.ShutdownQueueAsync() {
            let deadline = Instant::now() + Duration::from_secs(1);
            let mut message = MSG::default();
            while shutdown.Status().is_ok_and(|state| state.0 == 0) && Instant::now() < deadline {
                unsafe {
                    while PeekMessageW(&mut message, None, 0, 0, PM_REMOVE).as_bool() {
                        let _ = TranslateMessage(&message);
                        DispatchMessageW(&message);
                    }
                    MsgWaitForMultipleObjectsEx(None, 10, QS_ALLINPUT, MWMO_INPUTAVAILABLE);
                }
            }
        }
        drop(controller);
        unsafe { RoUninitialize() };
    }
}

fn debug_metrics() -> Result<()> {
    // GUI processes inherit redirected stdout when a caller supplies it.
    if unsafe { GetStdHandle(STD_OUTPUT_HANDLE) }.is_err() {
        let _ = unsafe { AttachConsole(ATTACH_PARENT_PROCESS) };
    }
    let mut sampler = monitor::Sampler::default();
    let mut snapshot = monitor::MetricsSnapshot::default();
    let mut output = std::io::stdout().lock();
    for index in 0..3 {
        if index != 0 {
            thread::sleep(Duration::from_secs(1));
        }
        sampler.sample(&mut snapshot);
        writeln!(output, "{snapshot:?}").map_err(Error::from)?;
    }
    Ok(())
}

pub fn run() -> Result<()> {
    if std::env::args_os()
        .skip(1)
        .any(|argument| argument == "--debug-metrics")
    {
        return debug_metrics();
    }
    let Some(instance) = platform::Instance::acquire()? else {
        return Ok(());
    };
    let config = config::Config::load();
    let _runtime = Runtime::start()?;
    platform::window::run(instance, config)
}
