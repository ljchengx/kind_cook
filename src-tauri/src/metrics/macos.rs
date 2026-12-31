use super::{CpuTimes, Platform};
use std::ffi::CString;
use std::os::raw::{c_char, c_int, c_void};

pub struct MacPlatform {
    net_in: u64,
    net_out: u64,
    net_ready: bool,
    gpu: GpuSampler,
}

impl MacPlatform {
    pub fn new() -> Self {
        Self {
            net_in: 0,
            net_out: 0,
            net_ready: false,
            gpu: GpuSampler::new(),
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
        self.gpu.read()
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
const K_CF_NUMBER_SINT32: CFIndex = 3;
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
    fn CFDictionaryGetCount(dict: CFDictionaryRef) -> CFIndex;
    fn CFDictionaryCreateMutableCopy(
        alloc: CFAllocatorRef,
        capacity: CFIndex,
        dict: CFDictionaryRef,
    ) -> CFMutableDictionaryRef;
    fn CFArrayGetCount(array: CFTypeRef) -> CFIndex;
    fn CFArrayGetValueAtIndex(array: CFTypeRef, index: CFIndex) -> *const c_void;
    fn CFArrayGetTypeID() -> usize;
    fn CFStringGetCString(
        string: CFStringRef,
        buffer: *mut c_char,
        buffer_size: CFIndex,
        encoding: u32,
    ) -> u8;
    fn CFGetTypeID(cf: CFTypeRef) -> usize;
    fn CFDictionaryGetTypeID() -> usize;
    fn CFNumberGetTypeID() -> usize;
    fn CFNumberGetValue(number: *const c_void, the_type: CFIndex, value_ptr: *mut c_void) -> u8;
    fn CFRetain(cf: CFTypeRef) -> CFTypeRef;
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
    fn IORegistryEntryCreateCFProperties(
        entry: u32,
        properties: *mut CFMutableDictionaryRef,
        allocator: CFAllocatorRef,
        options: u32,
    ) -> c_int;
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
    for number_type in [K_CF_NUMBER_FLOAT64, K_CF_NUMBER_SINT64, K_CF_NUMBER_SINT32] {
        if number_type == K_CF_NUMBER_FLOAT64 {
            let mut number = 0f64;
            let ok = unsafe {
                CFNumberGetValue(
                    value,
                    number_type,
                    &mut number as *mut f64 as *mut c_void,
                )
            };
            if ok != 0 && number.is_finite() {
                return Some(number);
            }
        } else if number_type == K_CF_NUMBER_SINT32 {
            let mut whole = 0i32;
            let ok = unsafe {
                CFNumberGetValue(
                    value,
                    number_type,
                    &mut whole as *mut i32 as *mut c_void,
                )
            };
            if ok != 0 {
                return Some(f64::from(whole));
            }
        } else {
            let mut whole = 0i64;
            let ok = unsafe {
                CFNumberGetValue(
                    value,
                    number_type,
                    &mut whole as *mut i64 as *mut c_void,
                )
            };
            if ok != 0 {
                return Some(whole as f64);
            }
        }
    }
    None
}

fn dict_value(dict: CFDictionaryRef, key: &str) -> Option<CFTypeRef> {
    let key_ref = cf_string(key)?;
    let value = unsafe { CFDictionaryGetValue(dict, key_ref) };
    unsafe { CFRelease(key_ref) };
    if value.is_null() {
        None
    } else {
        Some(value)
    }
}

fn percent_key(dict: CFDictionaryRef, key: &str) -> Option<f64> {
    let value = dict_number(dict, key)?;
    if (0.0..=100.0).contains(&value) {
        Some(value)
    } else {
        None
    }
}

fn stats_overall_percent(stats: CFDictionaryRef) -> Option<f64> {
    for key in [
        "Device Utilization %",
        "Device Utilization",
        "GPU Activity(%)",
        "GPU Activity",
    ] {
        if let Some(value) = percent_key(stats, key) {
            return Some(value);
        }
    }

    // Intel publishes a raw 32-bit busy counter under this name.
    if let Some(raw) = dict_number(stats, "GPU Core Utilization") {
        if (0.0..=100.0).contains(&raw) {
            return Some(raw);
        }
        if raw > 100.0 && raw <= 4_294_967_295.0 {
            return Some((raw / 4_294_967_295.0) * 100.0);
        }
    }
    None
}

fn stats_stage_percent(stats: CFDictionaryRef) -> Option<f64> {
    let mut stage: Option<f64> = None;
    for key in [
        "Renderer Utilization %",
        "Renderer Utilization",
        "Tiler Utilization %",
        "Tiler Utilization",
    ] {
        if let Some(value) = percent_key(stats, key) {
            stage = Some(stage.unwrap_or(0.0).max(value));
        }
    }
    stage
}

fn accelerator_stats(service: u32) -> Option<CFDictionaryRef> {
    let key = cf_string("PerformanceStatistics")?;
    let stats = unsafe { IORegistryEntryCreateCFProperty(service, key, std::ptr::null(), 0) };
    unsafe { CFRelease(key) };
    if !stats.is_null() && unsafe { CFGetTypeID(stats) } == unsafe { CFDictionaryGetTypeID() } {
        return Some(stats);
    }
    if !stats.is_null() {
        unsafe { CFRelease(stats) };
    }

    let mut props: CFMutableDictionaryRef = std::ptr::null_mut();
    let kr = unsafe { IORegistryEntryCreateCFProperties(service, &mut props, std::ptr::null(), 0) };
    if kr != KERN_SUCCESS || props.is_null() {
        return None;
    }
    let nested = dict_value(props, "PerformanceStatistics");
    let found = nested.filter(|value| unsafe { CFGetTypeID(*value) } == unsafe { CFDictionaryGetTypeID() });
    if let Some(value) = found {
        // Keep the nested dictionary alive after the parent properties are released.
        unsafe { CFRetain(value) };
        unsafe { CFRelease(props) };
        Some(value)
    } else {
        unsafe { CFRelease(props) };
        None
    }
}

fn read_registry_gpu_percent(stage_only: bool) -> Option<f64> {
    let matching = unsafe { IOServiceMatching(c"IOAccelerator".as_ptr()) };
    if matching.is_null() {
        return None;
    }
    let mut iterator = 0u32;
    let kr = unsafe { IOServiceGetMatchingServices(0, matching, &mut iterator) };
    if kr != KERN_SUCCESS {
        return None;
    }

    let mut peak: Option<f64> = None;
    loop {
        let service = unsafe { IOIteratorNext(iterator) };
        if service == 0 {
            break;
        }
        if let Some(stats) = accelerator_stats(service) {
            let value = if stage_only {
                stats_stage_percent(stats)
            } else {
                stats_overall_percent(stats)
            };
            if let Some(value) = value {
                peak = Some(peak.unwrap_or(0.0).max(value));
            }
            unsafe { CFRelease(stats) };
        }
        unsafe { IOObjectRelease(service) };
    }
    unsafe { IOObjectRelease(iterator) };
    peak
}

struct GpuSampler {
    report: Option<IoReportGpu>,
    report_tried: bool,
}

impl GpuSampler {
    fn new() -> Self {
        Self {
            report: None,
            report_tried: false,
        }
    }

    fn read(&mut self) -> Option<f64> {
        if let Some(value) = read_registry_gpu_percent(false) {
            return Some(value.clamp(0.0, 100.0));
        }
        if !self.report_tried {
            self.report_tried = true;
            self.report = IoReportGpu::open();
        }
        if let Some(value) = self.report.as_mut().and_then(IoReportGpu::sample) {
            return Some(value);
        }
        read_registry_gpu_percent(true).map(|value| value.clamp(0.0, 100.0))
    }
}

struct IoReportApi {
    copy_channels: unsafe extern "C" fn(CFStringRef, CFStringRef, u64, u64, u64) -> CFDictionaryRef,
    create_subscription: unsafe extern "C" fn(
        *mut c_void,
        CFMutableDictionaryRef,
        *mut CFMutableDictionaryRef,
        u64,
        CFTypeRef,
    ) -> *mut c_void,
    create_samples:
        unsafe extern "C" fn(*mut c_void, CFMutableDictionaryRef, CFTypeRef) -> CFDictionaryRef,
    create_delta: unsafe extern "C" fn(CFDictionaryRef, CFDictionaryRef, CFTypeRef) -> CFDictionaryRef,
    channel_group: unsafe extern "C" fn(CFDictionaryRef) -> CFStringRef,
    channel_subgroup: unsafe extern "C" fn(CFDictionaryRef) -> CFStringRef,
    channel_name: unsafe extern "C" fn(CFDictionaryRef) -> CFStringRef,
    state_count: unsafe extern "C" fn(CFDictionaryRef) -> i32,
    state_name: unsafe extern "C" fn(CFDictionaryRef, i32) -> CFStringRef,
    state_residency: unsafe extern "C" fn(CFDictionaryRef, i32) -> i64,
}

struct IoReportGpu {
    api: IoReportApi,
    subscription: usize,
    channels: usize,
    previous: usize,
}

impl IoReportGpu {
    fn open() -> Option<Self> {
        let api = load_ioreport()?;
        let group = cf_string("GPU Stats")?;
        let subgroup = cf_string("GPU Performance States")?;
        let copied = unsafe { (api.copy_channels)(group, subgroup, 0, 0, 0) };
        unsafe {
            CFRelease(group);
            CFRelease(subgroup);
        }
        if copied.is_null() {
            return None;
        }
        let count = unsafe { CFDictionaryGetCount(copied) };
        let channels = unsafe { CFDictionaryCreateMutableCopy(std::ptr::null(), count, copied) };
        unsafe { CFRelease(copied) };
        if channels.is_null() {
            return None;
        }
        let mut subscribed: CFMutableDictionaryRef = std::ptr::null_mut();
        let subscription = unsafe {
            (api.create_subscription)(
                std::ptr::null_mut(),
                channels,
                &mut subscribed,
                0,
                std::ptr::null(),
            )
        };
        // CreateSamples must use the subscribed channel dictionary, not the copy passed in.
        if subscription.is_null() || subscribed.is_null() {
            unsafe {
                if !subscription.is_null() {
                    CFRelease(subscription);
                }
                if !subscribed.is_null() {
                    CFRelease(subscribed);
                }
                CFRelease(channels);
            }
            return None;
        }
        unsafe { CFRelease(channels) };
        let mut sampler = Self {
            api,
            subscription: subscription as usize,
            channels: subscribed as usize,
            previous: 0,
        };
        let _ = sampler.sample();
        Some(sampler)
    }

    fn sample(&mut self) -> Option<f64> {
        let current = unsafe {
            (self.api.create_samples)(
                self.subscription as *mut c_void,
                self.channels as CFMutableDictionaryRef,
                std::ptr::null(),
            )
        };
        if current.is_null() {
            return None;
        }
        if self.previous == 0 {
            self.previous = current as usize;
            return None;
        }
        let delta = unsafe {
            (self.api.create_delta)(
                self.previous as CFDictionaryRef,
                current,
                std::ptr::null(),
            )
        };
        unsafe { CFRelease(self.previous as CFTypeRef) };
        self.previous = current as usize;
        if delta.is_null() {
            return None;
        }
        let percent = gpu_percent_from_delta(&self.api, delta);
        unsafe { CFRelease(delta) };
        percent
    }
}

impl Drop for IoReportGpu {
    fn drop(&mut self) {
        unsafe {
            if self.previous != 0 {
                CFRelease(self.previous as CFTypeRef);
            }
            if self.channels != 0 {
                CFRelease(self.channels as CFTypeRef);
            }
            if self.subscription != 0 {
                CFRelease(self.subscription as CFTypeRef);
            }
        }
    }
}

fn gpu_percent_from_delta(api: &IoReportApi, delta: CFDictionaryRef) -> Option<f64> {
    let channels = dict_value(delta, "IOReportChannels")?;
    if unsafe { CFGetTypeID(channels) } != unsafe { CFArrayGetTypeID() } {
        return None;
    }
    let count = unsafe { CFArrayGetCount(channels) };
    for index in 0..count {
        let item = unsafe { CFArrayGetValueAtIndex(channels, index) };
        if item.is_null() {
            continue;
        }
        let group = cf_to_string(unsafe { (api.channel_group)(item) });
        let subgroup = cf_to_string(unsafe { (api.channel_subgroup)(item) });
        let name = cf_to_string(unsafe { (api.channel_name)(item) });
        if group.as_deref() != Some("GPU Stats")
            || subgroup.as_deref() != Some("GPU Performance States")
            || name.as_deref() != Some("GPUPH")
        {
            continue;
        }
        let states = unsafe { (api.state_count)(item) };
        if states <= 0 {
            continue;
        }
        let mut total = 0i64;
        let mut idle = 0i64;
        for state in 0..states {
            let residency = unsafe { (api.state_residency)(item, state) }.max(0);
            total += residency;
            let label = cf_to_string(unsafe { (api.state_name)(item, state) }).unwrap_or_default();
            if label == "IDLE" || label == "OFF" || label == "DOWN" {
                idle += residency;
            }
        }
        if total > 0 {
            let busy = (total - idle).max(0) as f64;
            return Some(((busy / total as f64) * 100.0).clamp(0.0, 100.0));
        }
    }
    None
}

fn cf_to_string(value: CFStringRef) -> Option<String> {
    if value.is_null() {
        return None;
    }
    let mut buffer = [0 as c_char; 128];
    let ok = unsafe {
        CFStringGetCString(
            value,
            buffer.as_mut_ptr(),
            buffer.len() as CFIndex,
            K_CF_STRING_ENCODING_UTF8,
        )
    };
    if ok == 0 {
        return None;
    }
    let text = unsafe { std::ffi::CStr::from_ptr(buffer.as_ptr()) };
    Some(text.to_string_lossy().into_owned())
}

fn load_ioreport() -> Option<IoReportApi> {
    let path = CString::new("/usr/lib/libIOReport.dylib").ok()?;
    let handle = unsafe { dlopen(path.as_ptr(), 1) };
    if handle.is_null() {
        return None;
    }
    unsafe {
        Some(IoReportApi {
            copy_channels: std::mem::transmute(dlsym_required(handle, "IOReportCopyChannelsInGroup")?),
            create_subscription: std::mem::transmute(dlsym_required(
                handle,
                "IOReportCreateSubscription",
            )?),
            create_samples: std::mem::transmute(dlsym_required(handle, "IOReportCreateSamples")?),
            create_delta: std::mem::transmute(dlsym_required(handle, "IOReportCreateSamplesDelta")?),
            channel_group: std::mem::transmute(dlsym_required(handle, "IOReportChannelGetGroup")?),
            channel_subgroup: std::mem::transmute(dlsym_required(
                handle,
                "IOReportChannelGetSubGroup",
            )?),
            channel_name: std::mem::transmute(dlsym_required(handle, "IOReportChannelGetChannelName")?),
            state_count: std::mem::transmute(dlsym_required(handle, "IOReportStateGetCount")?),
            state_name: std::mem::transmute(dlsym_required(handle, "IOReportStateGetNameForIndex")?),
            state_residency: std::mem::transmute(dlsym_required(handle, "IOReportStateGetResidency")?),
        })
    }
}

fn dlsym_required(handle: *mut c_void, name: &str) -> Option<*mut c_void> {
    let symbol = CString::new(name).ok()?;
    let pointer = unsafe { dlsym(handle, symbol.as_ptr()) };
    if pointer.is_null() {
        None
    } else {
        Some(pointer)
    }
}

#[link(name = "System", kind = "dylib")]
extern "C" {
    fn dlopen(path: *const c_char, mode: c_int) -> *mut c_void;
    fn dlsym(handle: *mut c_void, symbol: *const c_char) -> *mut c_void;
}
