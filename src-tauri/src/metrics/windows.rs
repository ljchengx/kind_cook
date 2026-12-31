use super::{CpuTimes, Platform};
use std::collections::HashMap;

pub struct WindowsPlatform {
    gpu: GpuQuery,
}

impl WindowsPlatform {
    pub fn new() -> Self {
        Self {
            gpu: GpuQuery::open(),
        }
    }
}

impl Platform for WindowsPlatform {
    fn cpu_times(&mut self) -> Option<CpuTimes> {
        read_cpu_times()
    }

    fn memory_percent(&mut self) -> f64 {
        read_memory_percent()
    }

    fn net_octets(&mut self) -> Option<(u64, u64)> {
        read_net_octets()
    }

    fn gpu_percent(&mut self) -> Option<f64> {
        self.gpu.read()
    }
}

fn filetime_u64(ft: windows::Win32::Foundation::FILETIME) -> u64 {
    ((ft.dwHighDateTime as u64) << 32) | ft.dwLowDateTime as u64
}

fn read_cpu_times() -> Option<CpuTimes> {
    use windows::Win32::Foundation::FILETIME;
    use windows::Win32::System::Threading::GetSystemTimes;

    let mut idle = FILETIME::default();
    let mut kernel = FILETIME::default();
    let mut user = FILETIME::default();
    unsafe { GetSystemTimes(Some(&mut idle), Some(&mut kernel), Some(&mut user)) }.ok()?;

    let idle = filetime_u64(idle);
    let kernel = filetime_u64(kernel);
    let user = filetime_u64(user);
    // Kernel time includes idle time.
    Some(CpuTimes {
        idle,
        busy: kernel.saturating_add(user).saturating_sub(idle),
    })
}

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

struct GpuQuery {
    query: Option<isize>,
    counter: Option<isize>,
    available: bool,
}

impl GpuQuery {
    fn open() -> Self {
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

    fn read(&mut self) -> Option<f64> {
        if !self.available {
            return None;
        }
        let query = windows::Win32::System::Performance::PDH_HQUERY(self.query? as *mut _);
        let counter = windows::Win32::System::Performance::PDH_HCOUNTER(self.counter? as *mut _);
        read_gpu_percent(query, counter)
    }
}

fn open_gpu_query() -> Option<(
    windows::Win32::System::Performance::PDH_HQUERY,
    windows::Win32::System::Performance::PDH_HCOUNTER,
)> {
    use windows::core::w;
    use windows::Win32::System::Performance::{PdhAddEnglishCounterW, PdhOpenQueryW};

    let mut query = windows::Win32::System::Performance::PDH_HQUERY::default();
    if unsafe { PdhOpenQueryW(None, 0, &mut query) } != 0 {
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

    if unsafe { PdhCollectQueryData(query) } != 0 {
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

    Some(
        engines
            .values()
            .copied()
            .fold(0.0_f64, f64::max)
            .clamp(0.0, 100.0),
    )
}

fn engine_key(instance: &str) -> String {
    if let Some(idx) = instance.find("_luid_") {
        instance[idx + 1..].to_string()
    } else {
        instance.to_string()
    }
}
