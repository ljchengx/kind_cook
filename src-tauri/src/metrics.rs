use serde::Serialize;
use std::collections::HashMap;
use std::sync::Mutex;
use std::time::Instant;

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Metrics {
    pub download_bps: f64,
    pub upload_bps: f64,
    pub cpu: f64,
    pub gpu: Option<f64>,
    pub memory: f64,
}

pub struct Sampler {
    inner: Mutex<Inner>,
}

struct Inner {
    last_at: Option<Instant>,
    last_cpu: Option<CpuTimes>,
    last_net: Option<(u64, u64)>,
    gpu: GpuQuery,
}

#[derive(Clone, Copy)]
struct CpuTimes {
    idle: u64,
    kernel: u64,
    user: u64,
}

impl Sampler {
    pub fn new() -> Self {
        let mut gpu = GpuQuery::open();
        gpu.prime();
        Self {
            inner: Mutex::new(Inner {
                last_at: Some(Instant::now()),
                last_cpu: read_cpu_times(),
                last_net: read_net_octets(),
                gpu,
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

        let cpu_now = read_cpu_times();
        let cpu = match (inner.last_cpu, cpu_now) {
            (Some(prev), Some(cur)) => cpu_percent(prev, cur),
            _ => 0.0,
        };

        let net_now = read_net_octets();
        let (download_bps, upload_bps) = match (inner.last_net, net_now) {
            (Some((prev_in, prev_out)), Some((cur_in, cur_out))) => (
                cur_in.saturating_sub(prev_in) as f64 / elapsed,
                cur_out.saturating_sub(prev_out) as f64 / elapsed,
            ),
            _ => (0.0, 0.0),
        };

        let gpu = inner.gpu.read();
        let memory = read_memory_percent();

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
    let kernel = cur.kernel.saturating_sub(prev.kernel);
    let user = cur.user.saturating_sub(prev.user);
    let total = kernel + user;
    if total == 0 {
        return 0.0;
    }
    let busy = total.saturating_sub(idle);
    ((busy as f64 / total as f64) * 100.0).clamp(0.0, 100.0)
}

#[cfg(windows)]
fn filetime_u64(ft: windows::Win32::Foundation::FILETIME) -> u64 {
    ((ft.dwHighDateTime as u64) << 32) | ft.dwLowDateTime as u64
}

#[cfg(windows)]
fn read_cpu_times() -> Option<CpuTimes> {
    use windows::Win32::Foundation::FILETIME;
    use windows::Win32::System::Threading::GetSystemTimes;
    let mut idle = FILETIME::default();
    let mut kernel = FILETIME::default();
    let mut user = FILETIME::default();
    unsafe { GetSystemTimes(Some(&mut idle), Some(&mut kernel), Some(&mut user)) }.ok()?;
    Some(CpuTimes {
        idle: filetime_u64(idle),
        kernel: filetime_u64(kernel),
        user: filetime_u64(user),
    })
}

#[cfg(not(windows))]
fn read_cpu_times() -> Option<CpuTimes> {
    None
}

#[cfg(windows)]
fn read_memory_percent() -> f64 {
    use windows::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
    let mut status = MEMORYSTATUSEX {
        dwLength: std::mem::size_of::<MEMORYSTATUSEX>() as u32,
        ..Default::default()
    };
    if unsafe { GlobalMemoryStatusEx(&mut status) }.is_err() {
        return 0.0;
    }
    status.dwMemoryLoad as f64
}

#[cfg(not(windows))]
fn read_memory_percent() -> f64 {
    0.0
}

#[cfg(windows)]
fn read_net_octets() -> Option<(u64, u64)> {
    use windows::Win32::NetworkManagement::IpHelper::{FreeMibTable, GetIfTable2, MIB_IF_TABLE2};
    use windows::Win32::NetworkManagement::Ndis::IfOperStatusUp;

    let mut table: *mut MIB_IF_TABLE2 = std::ptr::null_mut();
    unsafe { GetIfTable2(&mut table) }.ok().ok()?;
    if table.is_null() {
        return None;
    }

    let mut inbound = 0u64;
    let mut outbound = 0u64;
    unsafe {
        let count = (*table).NumEntries as usize;
        let rows = std::slice::from_raw_parts((*table).Table.as_ptr(), count);
        for row in rows {
            if row.OperStatus != IfOperStatusUp {
                continue;
            }
            // 24 = software loopback
            if row.Type == 24 {
                continue;
            }
            inbound = inbound.saturating_add(row.InOctets);
            outbound = outbound.saturating_add(row.OutOctets);
        }
        FreeMibTable(table as *const _);
    }
    Some((inbound, outbound))
}

#[cfg(not(windows))]
fn read_net_octets() -> Option<(u64, u64)> {
    None
}

struct GpuQuery {
    #[cfg(windows)]
    query: Option<isize>,
    #[cfg(windows)]
    counter: Option<isize>,
    available: bool,
}

impl GpuQuery {
    fn open() -> Self {
        #[cfg(windows)]
        {
            match open_gpu_query() {
                Some((query, counter)) => Self {
                    query: Some(query.0 as isize),
                    counter: Some(counter.0 as isize),
                    available: true,
                },
                None => Self {
                    query: None,
                    counter: None,
                    available: false,
                },
            }
        }
        #[cfg(not(windows))]
        {
            Self { available: false }
        }
    }

    fn prime(&mut self) {
        let _ = self.read();
    }

    fn read(&mut self) -> Option<f64> {
        if !self.available {
            return None;
        }
        #[cfg(windows)]
        {
            let query = windows::Win32::System::Performance::PDH_HQUERY(self.query? as *mut _);
            let counter = windows::Win32::System::Performance::PDH_HCOUNTER(self.counter? as *mut _);
            read_gpu_percent(query, counter)
        }
        #[cfg(not(windows))]
        {
            None
        }
    }
}

#[cfg(windows)]
fn open_gpu_query() -> Option<(
    windows::Win32::System::Performance::PDH_HQUERY,
    windows::Win32::System::Performance::PDH_HCOUNTER,
)> {
    use windows::core::w;
    use windows::Win32::System::Performance::{PdhAddEnglishCounterW, PdhOpenQueryW};

    let mut query = windows::Win32::System::Performance::PDH_HQUERY::default();
    let status = unsafe { PdhOpenQueryW(None, 0, &mut query) };
    if status != 0 {
        return None;
    }
    let mut counter = windows::Win32::System::Performance::PDH_HCOUNTER::default();
    let status = unsafe {
        PdhAddEnglishCounterW(
            query,
            w!("\\GPU Engine(*)\\Utilization Percentage"),
            0,
            &mut counter,
        )
    };
    if status != 0 {
        unsafe {
            let _ = windows::Win32::System::Performance::PdhCloseQuery(query);
        }
        return None;
    }
    Some((query, counter))
}

#[cfg(windows)]
fn read_gpu_percent(
    query: windows::Win32::System::Performance::PDH_HQUERY,
    counter: windows::Win32::System::Performance::PDH_HCOUNTER,
) -> Option<f64> {
    use windows::Win32::System::Performance::{
        PdhCollectQueryData, PdhGetFormattedCounterArrayW, PDH_FMT_COUNTERVALUE_ITEM_W,
        PDH_FMT_DOUBLE,
    };

    const PDH_MORE_DATA: u32 = 0x8000_07D2;
    const PDH_CSTATUS_VALID_DATA: u32 = 0;
    const PDH_CSTATUS_NEW_DATA: u32 = 1;

    let status = unsafe { PdhCollectQueryData(query) };
    if status != 0 {
        return None;
    }

    let mut buffer_size = 0u32;
    let mut item_count = 0u32;
    let status = unsafe {
        PdhGetFormattedCounterArrayW(
            counter,
            PDH_FMT_DOUBLE,
            &mut buffer_size,
            &mut item_count,
            None,
        )
    };
    if status != PDH_MORE_DATA || buffer_size == 0 {
        // No instances means the counter exists but nothing is readable.
        if item_count == 0 && status == 0 {
            return Some(0.0);
        }
        return None;
    }

    let mut buffer = vec![0u8; buffer_size as usize];
    let status = unsafe {
        PdhGetFormattedCounterArrayW(
            counter,
            PDH_FMT_DOUBLE,
            &mut buffer_size,
            &mut item_count,
            Some(buffer.as_mut_ptr() as *mut PDH_FMT_COUNTERVALUE_ITEM_W),
        )
    };
    if status != 0 || item_count == 0 {
        return None;
    }

    let items = unsafe {
        std::slice::from_raw_parts(
            buffer.as_ptr() as *const PDH_FMT_COUNTERVALUE_ITEM_W,
            item_count as usize,
        )
    };

    let mut engines: HashMap<String, f64> = HashMap::new();
    let mut saw_valid = false;
    for item in items {
        let cstatus = item.FmtValue.CStatus;
        if cstatus != PDH_CSTATUS_VALID_DATA && cstatus != PDH_CSTATUS_NEW_DATA {
            continue;
        }
        let name = unsafe { item.szName.to_string() }.unwrap_or_default();
        if name.is_empty() {
            continue;
        }
        saw_valid = true;
        let value = unsafe { item.FmtValue.Anonymous.doubleValue };
        if !value.is_finite() {
            continue;
        }
        let key = engine_key(&name);
        *engines.entry(key).or_insert(0.0) += value.max(0.0);
    }

    if !saw_valid {
        return None;
    }

    let peak = engines
        .values()
        .copied()
        .fold(0.0_f64, f64::max)
        .clamp(0.0, 100.0);
    Some(peak)
}

fn engine_key(instance: &str) -> String {
    // pid_123_luid_0x00000000_0x000049f5_phys_0_eng_0_engtype_3D
    if let Some(idx) = instance.find("_luid_") {
        instance[idx + 1..].to_string()
    } else {
        instance.to_string()
    }
}
