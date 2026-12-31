use serde::Serialize;
use std::sync::Mutex;
use std::time::Instant;

#[cfg(windows)]
mod windows;
#[cfg(target_os = "macos")]
mod macos;

#[cfg(not(any(windows, target_os = "macos")))]
compile_error!("kind-cook collects metrics on Windows and macOS only");

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Metrics {
    pub download_bps: f64,
    pub upload_bps: f64,
    pub cpu: f64,
    pub gpu: Option<f64>,
    pub memory: f64,
}

#[derive(Clone, Copy)]
pub struct CpuTimes {
    pub idle: u64,
    pub busy: u64,
}

pub trait Platform: Send {
    fn cpu_times(&mut self) -> Option<CpuTimes>;
    fn memory_percent(&mut self) -> f64;
    fn net_octets(&mut self) -> Option<(u64, u64)>;
    fn gpu_percent(&mut self) -> Option<f64>;
}

pub struct Sampler {
    inner: Mutex<Inner>,
}

struct Inner {
    platform: Box<dyn Platform>,
    last_at: Option<Instant>,
    last_cpu: Option<CpuTimes>,
    last_net: Option<(u64, u64)>,
}

impl Sampler {
    pub fn new() -> Self {
        let mut platform = open_platform();
        let _ = platform.gpu_percent();
        Self {
            inner: Mutex::new(Inner {
                last_cpu: platform.cpu_times(),
                last_net: platform.net_octets(),
                last_at: Some(Instant::now()),
                platform,
            }),
        }
    }

    pub fn sample(&self) -> Metrics {
        let mut inner = self.inner.lock().expect("sampler");
        let now = Instant::now();
        let elapsed = inner
            .last_at
            .map(|t| now.duration_since(t).as_secs_f64())
            .unwrap_or(1.0)
            .max(0.2);

        let cpu_now = inner.platform.cpu_times();
        let cpu = match (inner.last_cpu, cpu_now) {
            (Some(prev), Some(cur)) => cpu_percent(prev, cur),
            _ => 0.0,
        };

        let net_now = inner.platform.net_octets();
        let (download_bps, upload_bps) = match (inner.last_net, net_now) {
            (Some((prev_in, prev_out)), Some((cur_in, cur_out))) => (
                cur_in.saturating_sub(prev_in) as f64 / elapsed,
                cur_out.saturating_sub(prev_out) as f64 / elapsed,
            ),
            _ => (0.0, 0.0),
        };

        let gpu = inner.platform.gpu_percent();
        let memory = inner.platform.memory_percent();

        inner.last_at = Some(now);
        inner.last_cpu = cpu_now;
        inner.last_net = net_now;

        Metrics {
            download_bps,
            upload_bps,
            cpu,
            gpu,
            memory,
        }
    }
}

fn cpu_percent(prev: CpuTimes, cur: CpuTimes) -> f64 {
    let idle = cur.idle.saturating_sub(prev.idle);
    let busy = cur.busy.saturating_sub(prev.busy);
    let total = idle + busy;
    if total == 0 {
        return 0.0;
    }
    ((busy as f64 / total as f64) * 100.0).clamp(0.0, 100.0)
}

fn open_platform() -> Box<dyn Platform> {
    #[cfg(windows)]
    {
        Box::new(windows::WindowsPlatform::new())
    }
    #[cfg(target_os = "macos")]
    {
        Box::new(macos::MacPlatform::new())
    }
}
