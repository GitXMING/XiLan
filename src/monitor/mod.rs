mod cpu;
mod gpu;
pub mod memory;
mod network;

use std::sync::{Arc, RwLock, mpsc};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_APP};

pub const WM_APP_METRICS_UPDATED: u32 = WM_APP + 2;
const PERIOD: Duration = Duration::from_secs(1);

#[derive(Clone, Debug, Default)]
pub struct GpuEntry {
    pub name: Arc<str>,
    pub luid: u64,
    pub usage_percent: f32,
    pub is_discrete: bool,
}

#[derive(Clone, Debug, Default)]
pub struct MetricsSnapshot {
    pub cpu_percent: f32,
    pub mem_percent: f32,
    pub mem_used_bytes: u64,
    pub mem_total_bytes: u64,
    pub gpu_primary_percent: f32,
    pub gpus: Vec<GpuEntry>,
    pub net_down_bps: u64,
    pub net_up_bps: u64,
}

impl MetricsSnapshot {
    pub fn refresh_memory(&mut self) {
        if let Ok(memory) = memory::status() {
            self.mem_total_bytes = memory.ullTotalPhys;
            self.mem_used_bytes = memory.ullTotalPhys.saturating_sub(memory.ullAvailPhys);
            if self.mem_total_bytes != 0 {
                self.mem_percent =
                    (100.0 * self.mem_used_bytes as f64 / self.mem_total_bytes as f64) as f32;
            }
        }
    }
}

#[derive(Default)]
pub struct Sampler {
    cpu: cpu::Cpu,
    network: network::Network,
    gpu: gpu::Gpu,
}

impl Sampler {
    pub fn sample(&mut self, output: &mut MetricsSnapshot) {
        output.cpu_percent = self.cpu.sample().unwrap_or(0.0);
        output.refresh_memory();
        (output.net_down_bps, output.net_up_bps) =
            self.network.sample(Instant::now()).unwrap_or_default();
        self.gpu.sample(&mut output.gpus);
        output.gpu_primary_percent = output
            .gpus
            .iter()
            .map(|gpu| gpu.usage_percent)
            .fold(0.0, f32::max);
    }
}

pub struct Monitor {
    snapshot: Arc<RwLock<MetricsSnapshot>>,
    stop: mpsc::Sender<()>,
    thread: Option<JoinHandle<()>>,
}

impl Monitor {
    pub fn start(hwnd: HWND) -> std::io::Result<Self> {
        let (stop, receiver) = mpsc::channel();
        let snapshot = Arc::new(RwLock::new(MetricsSnapshot::default()));
        let shared = Arc::clone(&snapshot);
        let target = hwnd.0 as usize;
        let thread = thread::Builder::new()
            .name("XiLan sampler".into())
            .spawn(move || {
                let mut sampler = Sampler::default();
                let mut sample = MetricsSnapshot::default();
                loop {
                    let start = Instant::now();
                    sampler.sample(&mut sample);
                    std::mem::swap(
                        &mut *shared.write().unwrap_or_else(|error| error.into_inner()),
                        &mut sample,
                    );
                    let _ = unsafe {
                        PostMessageW(
                            Some(HWND(target as _)),
                            WM_APP_METRICS_UPDATED,
                            WPARAM(0),
                            LPARAM(0),
                        )
                    };
                    match receiver.recv_timeout(PERIOD.saturating_sub(start.elapsed())) {
                        Err(mpsc::RecvTimeoutError::Timeout) => {}
                        _ => break,
                    }
                }
            })?;
        Ok(Self {
            snapshot,
            stop,
            thread: Some(thread),
        })
    }

    pub fn copy_to(&self, output: &mut MetricsSnapshot) {
        let sample = self
            .snapshot
            .read()
            .unwrap_or_else(|error| error.into_inner());
        let mut gpus = std::mem::take(&mut output.gpus);
        gpus.clone_from(&sample.gpus);
        *output = MetricsSnapshot { gpus, ..*sample };
    }
}

impl Drop for Monitor {
    fn drop(&mut self) {
        let _ = self.stop.send(());
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn samples_live_windows_counters() {
        let mut sampler = Sampler::default();
        let mut output = MetricsSnapshot::default();
        sampler.sample(&mut output);
        thread::sleep(PERIOD);
        sampler.sample(&mut output);
        assert!(output.mem_total_bytes > 0);
        assert!(output.mem_used_bytes <= output.mem_total_bytes);
        assert!((0.0..=100.0).contains(&output.cpu_percent));
        assert!((0.0..=100.0).contains(&output.mem_percent));
        assert_eq!(
            output.gpu_primary_percent,
            output
                .gpus
                .iter()
                .map(|gpu| gpu.usage_percent)
                .fold(0.0, f32::max)
        );
        for gpu in &output.gpus {
            assert!((0.0..=100.0).contains(&gpu.usage_percent));
            let name = gpu.name.to_ascii_lowercase();
            assert!(
                !["oray", "gameviewer", "virtual"]
                    .iter()
                    .any(|excluded| name.contains(excluded))
            );
        }
        println!("{output:#?}");
    }
}
