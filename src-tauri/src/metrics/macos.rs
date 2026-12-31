use super::{CpuTimes, Platform};
use std::ffi::CString;
use std::os::raw::{c_char, c_int, c_void};

pub struct MacPlatform {
    net_in: u64,
    net_out: u64,
    net_ready: bool,
}

impl MacPlatform {
    pub fn new() -> Self {
        Self {
            net_in: 0,
            net_out: 0,
            net_ready: false,
        }
    }
}

impl Platform for MacPlatform {
    fn cpu_times(&mut self) -> Option<CpuTimes> {
        read_cpu_times()
    }

    fn memory_percent(&mut self) -> f64 {
        read_memory_percent().unwrap_or(0.0)
    }

    fn net_octets(&mut self) -> Option<(u64, u64)> {
        let (raw_in, raw_out) = read_net_octets()?;
        if self.net_ready {
            self.net_in = self.net_in.saturating_add(raw_in.wrapping_sub(self.net_in as u32) as u64);
            self.net_out = self
                .net_out
                .saturating_add(raw_out.wrapping_sub(self.net_out as u32) as u64);
        } else {
            self.net_in = u64::from(raw_in);
            self.net_out = u64::from(raw_out);
            self.net_ready = true;
        }
        Some((self.net_in, self.net_out))
    }

    fn gpu_percent(&mut self) -> Option<f64> {
        read_gpu_percent()
    }
}

const PROCESSOR_CPU_LOAD_INFO: c_int = 2;
const CPU_STATE_USER: usize = 0;
const CPU_STATE_SYSTEM: usize = 1;
const CPU_STATE_IDLE: usize = 2;
const CPU_STATE_NICE: usize = 3;
const HOST_VM_INFO64: c_int = 4;
const KERN_SUCCESS: c_int = 0;

#[repr(C)]
struct ProcessorCpuLoadInfo {
    cpu_ticks: [u32; 4],
}

#[repr(C)]
#[derive(Default)]
struct VmStatistics64 {
    free_count: u32,
    active_count: u32,
    inactive_count: u32,
    wire_count: u32,
    zero_fill_count: u64,
    reactivations: u64,
    pageins: u64,
    pageouts: u64,
    faults: u64,
    cow_faults: u64,
    lookups: u64,
    hits: u64,
    purges: u64,
    purgeable_count: u32,
    speculative_count: u32,
    decompressions: u64,
    compressions: u64,
    swapins: u64,
    swapouts: u64,
    compressor_page_count: u32,
    throttled_count: u32,
    external_page_count: u32,
    internal_page_count: u32,
    total_uncompressed_pages_in_compressor: u64,
}

#[link(name = "System", kind = "dylib")]
extern "C" {
    fn mach_host_self() -> u32;
    fn host_processor_info(
        host: u32,
        flavor: c_int,
        out_processor_count: *mut u32,
        out_processor_info: *mut *mut i32,
        out_processor_info_count: *mut u32,
    ) -> c_int;
    fn host_statistics64(
        host: u32,
        flavor: c_int,
        host_info: *mut i32,
        host_info_count: *mut u32,
    ) -> c_int;
    fn vm_deallocate(target_task: u32, address: usize, size: usize) -> c_int;
    fn mach_task_self() -> u32;
}

fn read_cpu_times() -> Option<CpuTimes> {
    let mut cpu_count = 0u32;
    let mut info: *mut i32 = std::ptr::null_mut();
    let mut info_count = 0u32;
    let kr = unsafe {
        host_processor_info(
            mach_host_self(),
            PROCESSOR_CPU_LOAD_INFO,
            &mut cpu_count,
            &mut info,
            &mut info_count,
        )
    };
    if kr != KERN_SUCCESS || info.is_null() || cpu_count == 0 {
        return None;
    }

    let loads = unsafe {
        std::slice::from_raw_parts(info as *const ProcessorCpuLoadInfo, cpu_count as usize)
    };
    let mut idle = 0u64;
    let mut busy = 0u64;
    for load in loads {
        idle += load.cpu_ticks[CPU_STATE_IDLE] as u64;
        busy += load.cpu_ticks[CPU_STATE_USER] as u64
            + load.cpu_ticks[CPU_STATE_SYSTEM] as u64
            + load.cpu_ticks[CPU_STATE_NICE] as u64;
    }

    let bytes = (info_count as usize) * std::mem::size_of::<i32>();
    unsafe {
        vm_deallocate(mach_task_self(), info as usize, bytes);
    }
    Some(CpuTimes { idle, busy })
}

fn sysctl_u64(name: &str) -> Option<u64> {
    let cname = CString::new(name).ok()?;
    let mut value = 0u64;
    let mut size = std::mem::size_of::<u64>();
    let rc = unsafe {
        libc::sysctlbyname(
            cname.as_ptr(),
            &mut value as *mut u64 as *mut c_void,
            &mut size,
            std::ptr::null_mut(),
            0,
        )
    };
    if rc == 0 {
        Some(value)
    } else {
        None
    }
}

fn read_memory_percent() -> Option<f64> {
    let total = sysctl_u64("hw.memsize")?;
    let page_size = sysctl_u64("hw.pagesize").unwrap_or(4096);
    if total == 0 || page_size == 0 {
        return None;
    }

    let mut stats = VmStatistics64::default();
    let mut count = (std::mem::size_of::<VmStatistics64>() / std::mem::size_of::<i32>()) as u32;
    let kr = unsafe {
        host_statistics64(
            mach_host_self(),
            HOST_VM_INFO64,
            &mut stats as *mut VmStatistics64 as *mut i32,
            &mut count,
        )
    };
    if kr != KERN_SUCCESS {
        return None;
    }

    let used_pages = stats.active_count as u64
        + stats.wire_count as u64
        + stats.compressor_page_count as u64;
    let used = used_pages.saturating_mul(page_size);
    Some(((used as f64 / total as f64) * 100.0).clamp(0.0, 100.0))
}

fn read_net_octets() -> Option<(u32, u32)> {
    let mut head: *mut libc::ifaddrs = std::ptr::null_mut();
    if unsafe { libc::getifaddrs(&mut head) } != 0 || head.is_null() {
        return None;
    }

    let mut inbound = 0u32;
    let mut outbound = 0u32;
    let mut cursor = head;
    unsafe {
        while !cursor.is_null() {
            let item = &*cursor;
            if !item.ifa_addr.is_null()
                && (*item.ifa_addr).sa_family as i32 == libc::AF_LINK
                && !item.ifa_data.is_null()
                && !item.ifa_name.is_null()
            {
                let name = std::ffi::CStr::from_ptr(item.ifa_name).to_string_lossy();
                if name != "lo0" {
                    let data = &*(item.ifa_data as *const libc::if_data);
                    inbound = inbound.wrapping_add(data.ifi_ibytes);
                    outbound = outbound.wrapping_add(data.ifi_obytes);
                }
            }
            cursor = item.ifa_next;
        }
        libc::freeifaddrs(head);
    }
    Some((inbound, outbound))
}

type CFTypeRef = *const c_void;
type CFStringRef = *const c_void;
type CFAllocatorRef = *const c_void;
type CFDictionaryRef = *const c_void;
type CFMutableDictionaryRef = *mut c_void;
type CFIndex = isize;

const K_CF_STRING_ENCODING_UTF8: u32 = 0x0800_0100;
const K_CF_NUMBER_SINT64: CFIndex = 4;
const K_CF_NUMBER_FLOAT64: CFIndex = 6;

#[link(name = "CoreFoundation", kind = "framework")]
extern "C" {
    fn CFStringCreateWithCString(
        alloc: CFAllocatorRef,
        c_str: *const c_char,
        encoding: u32,
    ) -> CFStringRef;
    fn CFDictionaryGetValue(dict: CFDictionaryRef, key: *const c_void) -> *const c_void;
    fn CFGetTypeID(cf: CFTypeRef) -> usize;
    fn CFDictionaryGetTypeID() -> usize;
    fn CFNumberGetTypeID() -> usize;
    fn CFNumberGetValue(number: *const c_void, the_type: CFIndex, value_ptr: *mut c_void) -> u8;
    fn CFRelease(cf: CFTypeRef);
}

#[link(name = "IOKit", kind = "framework")]
extern "C" {
    fn IOServiceMatching(name: *const c_char) -> CFMutableDictionaryRef;
    fn IOServiceGetMatchingServices(
        master_port: u32,
        matching: CFDictionaryRef,
        existing: *mut u32,
    ) -> c_int;
    fn IOIteratorNext(iterator: u32) -> u32;
    fn IOObjectRelease(object: u32) -> c_int;
    fn IORegistryEntryCreateCFProperty(
        entry: u32,
        key: CFStringRef,
        allocator: CFAllocatorRef,
        options: u32,
    ) -> CFTypeRef;
}

fn cf_string(text: &str) -> Option<CFStringRef> {
    let c = CString::new(text).ok()?;
    let value = unsafe { CFStringCreateWithCString(std::ptr::null(), c.as_ptr(), K_CF_STRING_ENCODING_UTF8) };
    if value.is_null() {
        None
    } else {
        Some(value)
    }
}

fn dict_number(dict: CFDictionaryRef, key: &str) -> Option<f64> {
    let key_ref = cf_string(key)?;
    let value = unsafe { CFDictionaryGetValue(dict, key_ref) };
    unsafe { CFRelease(key_ref) };
    if value.is_null() || unsafe { CFGetTypeID(value) } != unsafe { CFNumberGetTypeID() } {
        return None;
    }
    let mut number = 0f64;
    let ok = unsafe {
        CFNumberGetValue(
            value,
            K_CF_NUMBER_FLOAT64,
            &mut number as *mut f64 as *mut c_void,
        )
    };
    if ok != 0 {
        return Some(number);
    }
    let mut whole = 0i64;
    let ok = unsafe {
        CFNumberGetValue(
            value,
            K_CF_NUMBER_SINT64,
            &mut whole as *mut i64 as *mut c_void,
        )
    };
    if ok != 0 {
        Some(whole as f64)
    } else {
        None
    }
}

fn read_gpu_percent() -> Option<f64> {
    let matching = unsafe { IOServiceMatching(c"IOAccelerator".as_ptr()) };
    if matching.is_null() {
        return None;
    }
    let mut iterator = 0u32;
    let kr = unsafe { IOServiceGetMatchingServices(0, matching, &mut iterator) };
    if kr != KERN_SUCCESS {
        return None;
    }

    let key = cf_string("PerformanceStatistics")?;
    let mut peak: Option<f64> = None;
    loop {
        let service = unsafe { IOIteratorNext(iterator) };
        if service == 0 {
            break;
        }
        let stats = unsafe { IORegistryEntryCreateCFProperty(service, key, std::ptr::null(), 0) };
        unsafe { IOObjectRelease(service) };
        if stats.is_null() {
            continue;
        }
        if unsafe { CFGetTypeID(stats) } == unsafe { CFDictionaryGetTypeID() } {
            let value = dict_number(stats, "Device Utilization %")
                .or_else(|| dict_number(stats, "GPU Activity(%)"));
            if let Some(value) = value {
                peak = Some(peak.unwrap_or(0.0).max(value.clamp(0.0, 100.0)));
            }
        }
        unsafe { CFRelease(stats) };
    }
    unsafe {
        CFRelease(key);
        IOObjectRelease(iterator);
    }
    peak
}
