//! Platform-specific sampling fallback for non-Linux hosts (e.g. macOS).
//!
//! CONVERSIONS AT THE libc BOUNDARY. The syscall signatures fix these widths;
//! every return is range-checked first (`num_pids <= 0`, `bytes_got <= 0`
//! both bail) and every narrowing is a `try_from` with its fallback stated.

use crate::proc::{CpuStat, NetTotals, RawProcStat, Usage};
// Only the macOS sampler builds `CpuTimes` values; on Linux the import is dead,
// and the cfg says so.
#[cfg(target_os = "macos")]
use crate::proc::CpuTimes;
#[cfg(target_os = "macos")]
use crate::proc_name::ProcName;

// libc deprecated its Mach bindings in favour of `mach2` (house rule: migrate
// on sight). The three port calls come from mach2; mach2 0.7 has no
// host_processor_info / host_statistics64 / vm_deallocate, and those stay on
// libc, where they are not deprecated.
#[cfg(target_os = "macos")]
use mach2::{mach_init::mach_host_self, mach_port::mach_port_deallocate, traps::mach_task_self};

#[cfg(target_os = "macos")]
struct MachCpuInfoGuard {
    host_port: libc::mach_port_t,
    cpu_info: libc::processor_info_array_t,
    msg_type: libc::mach_msg_type_number_t,
}

#[cfg(target_os = "macos")]
impl Drop for MachCpuInfoGuard {
    fn drop(&mut self) {
        unsafe {
            if !self.cpu_info.is_null() {
                let vm_map = mach_task_self();
                let size = self.msg_type as usize * std::mem::size_of::<libc::integer_t>();
                libc::vm_deallocate(
                    vm_map,
                    self.cpu_info as libc::vm_address_t,
                    size as libc::vm_size_t,
                );
            }
            if self.host_port != 0 {
                mach_port_deallocate(mach_task_self(), self.host_port);
            }
        }
    }
}

#[cfg(target_os = "macos")]
#[must_use]
pub fn get_cpu_stat_macos() -> CpuStat {
    let mut stat = CpuStat::default();
    cpu_stat_macos_into(&mut stat);
    stat
}

/// This Mac's CPU times into `stat`, whose core list is a buffer kept between
/// ticks: no heap work once it has grown to the core count.
#[cfg(target_os = "macos")]
pub fn cpu_stat_macos_into(stat: &mut CpuStat) {
    stat.aggregate = CpuTimes::default();
    stat.cores.clear();
    let mut num_cpus: libc::natural_t = 0;
    let mut cpu_info: libc::processor_info_array_t = std::ptr::null_mut();
    let mut msg_type: libc::mach_msg_type_number_t = 0;

    let host_port = unsafe { mach_host_self() };
    let ret = unsafe {
        libc::host_processor_info(
            host_port,
            libc::PROCESSOR_CPU_LOAD_INFO,
            &raw mut num_cpus,
            &raw mut cpu_info,
            &raw mut msg_type,
        )
    };

    let _guard = MachCpuInfoGuard {
        host_port,
        cpu_info,
        msg_type,
    };

    if ret == libc::KERN_SUCCESS && !cpu_info.is_null() {
        let cpu_load = cpu_info as *const libc::processor_cpu_load_info_data_t;
        let mut agg_total: u64 = 0;
        let mut agg_idle: u64 = 0;

        for i in 0..(num_cpus as usize) {
            let info = unsafe { *cpu_load.add(i) };
            let user = u64::from(info.cpu_ticks[libc::CPU_STATE_USER as usize]);
            let system = u64::from(info.cpu_ticks[libc::CPU_STATE_SYSTEM as usize]);
            let idle = u64::from(info.cpu_ticks[libc::CPU_STATE_IDLE as usize]);
            let nice = u64::from(info.cpu_ticks[libc::CPU_STATE_NICE as usize]);

            let total = user + system + idle + nice;
            agg_total += total;
            agg_idle += idle;

            stat.cores.push((i, CpuTimes { total, idle }));
        }

        stat.aggregate = CpuTimes {
            total: agg_total,
            idle: agg_idle,
        };
        stat.cores.sort_unstable_by_key(|(i, _)| *i);
    }
}

#[cfg(not(target_os = "macos"))]
#[must_use]
pub fn get_cpu_stat_macos() -> CpuStat {
    CpuStat::default()
}

#[cfg(not(target_os = "macos"))]
pub fn cpu_stat_macos_into(stat: &mut CpuStat) {
    *stat = CpuStat::default();
}

#[cfg(target_os = "macos")]
#[must_use]
pub fn get_memory_macos() -> Usage {
    let mut total: u64 = 0;
    let mut size = std::mem::size_of::<u64>();
    unsafe {
        libc::sysctlbyname(
            c"hw.memsize".as_ptr(),
            (&raw mut total).cast(),
            &raw mut size,
            std::ptr::null_mut(),
            0,
        );
    }
    if total == 0 {
        return Usage::default();
    }

    let mut vm_info: libc::vm_statistics64 = unsafe { std::mem::zeroed() };
    // The struct is a handful of integers; the element count fits the
    // message-type width by a wide margin.
    let mut count: libc::mach_msg_type_number_t = libc::mach_msg_type_number_t::try_from(
        std::mem::size_of::<libc::vm_statistics64>() / std::mem::size_of::<libc::integer_t>(),
    )
    .unwrap_or(libc::mach_msg_type_number_t::MAX);
    let host_port = unsafe { mach_host_self() };
    let ret = unsafe {
        libc::host_statistics64(
            host_port,
            libc::HOST_VM_INFO64,
            (&raw mut vm_info).cast(),
            &raw mut count,
        )
    };
    unsafe {
        mach_port_deallocate(mach_task_self(), host_port);
    }

    if ret == libc::KERN_SUCCESS {
        let ps = unsafe { libc::sysconf(libc::_SC_PAGESIZE) };
        let page_size = u64::try_from(ps).ok().filter(|&p| p > 0).unwrap_or(4096);
        let active = u64::from(vm_info.active_count) * page_size;
        let wire = u64::from(vm_info.wire_count) * page_size;
        let compressed = u64::from(vm_info.compressor_page_count) * page_size;
        let used = active + wire + compressed;
        Usage::new(total, used.min(total))
    } else {
        Usage::new(total, 0)
    }
}

#[cfg(not(target_os = "macos"))]
#[must_use]
pub fn get_memory_macos() -> Usage {
    Usage::default()
}

/// macOS allocates swap dynamically; `xsu_total` is its current allocation,
/// not a promised upper bound on future growth.
#[cfg(target_os = "macos")]
#[must_use]
pub fn get_swap_macos() -> Option<Usage> {
    let mut swap: libc::xsw_usage = unsafe { std::mem::zeroed() };
    let mut size = std::mem::size_of::<libc::xsw_usage>();
    let result = unsafe {
        libc::sysctlbyname(
            c"vm.swapusage".as_ptr(),
            (&raw mut swap).cast(),
            &raw mut size,
            std::ptr::null_mut(),
            0,
        )
    };
    (result == 0 && size == std::mem::size_of::<libc::xsw_usage>())
        .then(|| Usage::new(swap.xsu_total, swap.xsu_used))
}

#[cfg(not(target_os = "macos"))]
#[must_use]
pub fn get_swap_macos() -> Option<Usage> {
    None
}

#[cfg(target_os = "macos")]
#[must_use]
pub fn get_net_macos() -> NetTotals {
    let mut totals = NetTotals::default();
    unsafe {
        let mut ifap: *mut libc::ifaddrs = std::ptr::null_mut();
        if libc::getifaddrs(&raw mut ifap) == 0 && !ifap.is_null() {
            let mut curr = ifap;
            while !curr.is_null() {
                let ifa = *curr;
                // `ifa_addr` is checked here too. getifaddrs(3) says the field
                // "may reference a NULL pointer" -- an interface with no address
                // assigned still appears in the list, with a name and with
                // ifa_data. The guard covered the other two pointers and then
                // dereferenced this one unconditionally, so such an interface
                // was a null dereference. It is a child process, so it would
                // take out local monitoring and reconnect rather than the TUI.
                if !ifa.ifa_name.is_null() && !ifa.ifa_data.is_null() && !ifa.ifa_addr.is_null() {
                    let name = std::ffi::CStr::from_ptr(ifa.ifa_name).to_string_lossy();
                    if name != "lo0" && !name.starts_with("lo") {
                        let sa_family = (*ifa.ifa_addr).sa_family;
                        // `AF_LINK` is a small positive constant; `sa_family` is a u8.
                        if u32::from(sa_family) == u32::try_from(libc::AF_LINK).unwrap_or(u32::MAX)
                        {
                            let data = ifa.ifa_data as *const libc::if_data;
                            totals.rx = totals.rx.saturating_add(u64::from((*data).ifi_ibytes));
                            totals.tx = totals.tx.saturating_add(u64::from((*data).ifi_obytes));
                        }
                    }
                }
                curr = ifa.ifa_next;
            }
            libc::freeifaddrs(ifap);
        }
    }
    totals
}

#[cfg(not(target_os = "macos"))]
#[must_use]
pub fn get_net_macos() -> NetTotals {
    NetTotals::default()
}

/// What one Mach absolute-time unit is in nanoseconds, as `(numer, denom)`.
/// `(1, 1)` when the kernel will not say, which is also what an Intel Mac says.
#[cfg(target_os = "macos")]
fn mach_timebase() -> (u32, u32) {
    let mut info = mach2::mach_time::mach_timebase_info_data_t { numer: 0, denom: 0 };
    let rc = unsafe { mach2::mach_time::mach_timebase_info(&raw mut info) };
    if rc == libc::KERN_SUCCESS && info.numer > 0 && info.denom > 0 {
        (info.numer, info.denom)
    } else {
        (1, 1)
    }
}

/// CPU time the kernel counted in Mach absolute-time units, as scheduler
/// ticks of `hz` a second.
///
/// `proc_taskinfo.pti_total_user` and `pti_total_system` are NOT nanoseconds.
/// On Apple silicon one unit is 125/3 ns, so reading them as nanoseconds made
/// every process's CPU about 42 times too small: a `tsc` using a whole core
/// showed 2.8% while the host's own counters, which never went through this,
/// said the machine was full (2026-12-02).
#[must_use]
pub fn mach_time_to_ticks(units: u64, (numer, denom): (u32, u32), hz: u64) -> u64 {
    const NANOS_PER_SEC: u128 = 1_000_000_000;
    let nanos = u128::from(units) * u128::from(numer) / u128::from(denom.max(1));
    u64::try_from(nanos.saturating_mul(u128::from(hz)) / NANOS_PER_SEC).unwrap_or(u64::MAX)
}

/// The largest argument-and-environment block `exec` accepts, which is the
/// most `KERN_PROCARGS2` can hand back.
#[cfg(target_os = "macos")]
fn arg_max() -> usize {
    let mut max: libc::c_int = 0;
    let mut size = std::mem::size_of::<libc::c_int>();
    let rc = unsafe {
        libc::sysctlbyname(
            c"kern.argmax".as_ptr(),
            (&raw mut max).cast(),
            &raw mut size,
            std::ptr::null_mut(),
            0,
        )
    };
    usize::try_from(max)
        .ok()
        .filter(|&n| rc == 0 && n > 0)
        .unwrap_or(crate::consts::ARG_MAX_FALLBACK)
}

/// The NUL-separated arguments and environment `pid` was started with, read
/// into `buf` (sized once, kept by the caller). Empty for a process this user
/// may not read, or one that has gone.
#[cfg(target_os = "macos")]
pub fn proc_args_macos(pid: u32, buf: &mut Vec<u8>) -> &[u8] {
    if buf.is_empty() {
        buf.resize(arg_max(), 0);
    }
    let Ok(pid) = libc::c_int::try_from(pid) else {
        return &[];
    };
    let mut mib = [libc::CTL_KERN, libc::KERN_PROCARGS2, pid];
    let mut size = buf.len();
    let rc = unsafe {
        libc::sysctl(
            mib.as_mut_ptr(),
            libc::c_uint::try_from(mib.len()).unwrap_or(0),
            buf.as_mut_ptr().cast(),
            &raw mut size,
            std::ptr::null_mut(),
            0,
        )
    };
    if rc != 0 {
        return &[];
    }
    // The block opens with `argc`, an int, which is not text.
    buf.get(std::mem::size_of::<libc::c_int>()..size.min(buf.len()))
        .unwrap_or(&[])
}

#[cfg(not(target_os = "macos"))]
pub const fn proc_args_macos(_pid: u32, _buf: &mut Vec<u8>) -> &[u8] {
    &[]
}

/// The process that started `pid`, or `None` when the kernel will not say.
#[cfg(target_os = "macos")]
#[must_use]
pub fn proc_ppid_macos(pid: u32) -> Option<u32> {
    let parent = proc_bsdinfo(pid)?.pbi_ppid;
    (parent > 0).then_some(parent)
}

#[cfg(target_os = "macos")]
fn proc_bsdinfo(pid: u32) -> Option<libc::proc_bsdinfo> {
    let mut info: libc::proc_bsdinfo = unsafe { std::mem::zeroed() };
    let size = i32::try_from(std::mem::size_of::<libc::proc_bsdinfo>()).ok()?;
    let got = unsafe {
        libc::proc_pidinfo(
            i32::try_from(pid).ok()?,
            libc::PROC_PIDTBSDINFO,
            0,
            (&raw mut info).cast(),
            size,
        )
    };
    (got >= size).then_some(info)
}

#[cfg(target_os = "macos")]
pub(crate) fn proc_start_time_macos(pid: u32) -> Option<u64> {
    let info = proc_bsdinfo(pid)?;
    Some(info.pbi_start_tvsec * 1_000_000 + info.pbi_start_tvusec)
}

#[cfg(not(target_os = "macos"))]
pub(crate) const fn proc_start_time_macos(_pid: u32) -> Option<u64> {
    None
}

#[cfg(not(target_os = "macos"))]
#[must_use]
pub const fn proc_ppid_macos(_pid: u32) -> Option<u32> {
    None
}

/// The directory `pid` is working in, or `None` for a process this user may
/// not read.
#[cfg(target_os = "macos")]
#[must_use]
pub fn proc_cwd_macos(pid: u32) -> Option<String> {
    let mut info: libc::proc_vnodepathinfo = unsafe { std::mem::zeroed() };
    let size = i32::try_from(std::mem::size_of::<libc::proc_vnodepathinfo>()).ok()?;
    let got = unsafe {
        libc::proc_pidinfo(
            i32::try_from(pid).ok()?,
            libc::PROC_PIDVNODEPATHINFO,
            0,
            (&raw mut info).cast(),
            size,
        )
    };
    if got < size {
        return None;
    }
    // libc spells the path as 32 rows of 32 `c_char`; it is one NUL-terminated
    // run of `MAXPATHLEN` bytes.
    let path = &info.pvi_cdir.vip_path;
    let bytes = unsafe {
        std::slice::from_raw_parts(path.as_ptr().cast::<u8>(), std::mem::size_of_val(path))
    };
    let end = bytes.iter().position(|&b| b == 0)?;
    let text = std::str::from_utf8(&bytes[..end]).ok()?;
    (!text.is_empty()).then(|| text.to_string())
}

#[cfg(not(target_os = "macos"))]
#[must_use]
pub const fn proc_cwd_macos(_pid: u32) -> Option<String> {
    None
}

/// Every process, into `out`, with `pids` as the kernel's scratch list. Both
/// are the caller's, kept between ticks, so a warm scan allocates nothing.
#[cfg(target_os = "macos")]
pub fn scan_macos(out: &mut Vec<RawProcStat>, pids: &mut Vec<i32>) {
    let num_pids = unsafe { libc::proc_listallpids(std::ptr::null_mut(), 0) };
    if num_pids <= 0 {
        return;
    }
    // `num_pids` is positive here (checked above); the buffer size in bytes is
    // what the kernel wants and fits `i32` for any real process count.
    pids.clear();
    pids.resize(usize::try_from(num_pids).unwrap_or(0) + 64, 0);
    let buf_bytes = i32::try_from(pids.len() * std::mem::size_of::<i32>()).unwrap_or(i32::MAX);
    // A COUNT of pids, not a byte length: dividing it by `size_of::<i32>()`
    // read a quarter of the table (tests/scan_macos_test.rs).
    let got = unsafe { libc::proc_listallpids(pids.as_mut_ptr().cast(), buf_bytes) };
    let Ok(got) = usize::try_from(got) else {
        return;
    };
    if got == 0 {
        return;
    }
    let actual_count = got.min(pids.len());
    let clk_tck = unsafe { libc::sysconf(libc::_SC_CLK_TCK) };
    let hz = u64::try_from(clk_tck)
        .ok()
        .filter(|&h| h > 0)
        .unwrap_or(100);
    let timebase = mach_timebase();
    // The same fallback as `ProcSampler::new`, so both sides of the product agree.
    let page_size = u64::try_from(unsafe { libc::sysconf(libc::_SC_PAGESIZE) })
        .ok()
        .filter(|&p| p > 0)
        .unwrap_or(4096);

    for &pid in &pids[..actual_count] {
        if pid <= 0 {
            continue;
        }
        let mut task_info: libc::proc_taskinfo = unsafe { std::mem::zeroed() };
        let res = unsafe {
            libc::proc_pidinfo(
                pid,
                libc::PROC_PIDTASKINFO,
                0,
                (&raw mut task_info).cast(),
                i32::try_from(std::mem::size_of::<libc::proc_taskinfo>()).unwrap_or(i32::MAX),
            )
        };
        if res <= 0 {
            continue;
        }

        let mut name_buf = [0u8; crate::consts::SYSCTL_BUF];
        let name_len = u32::try_from(name_buf.len()).unwrap_or(u32::MAX);
        let name_res = unsafe { libc::proc_name(pid, name_buf.as_mut_ptr().cast(), name_len) };
        let comm = match usize::try_from(name_res) {
            Ok(n) if n > 0 => {
                ProcName::new(&String::from_utf8_lossy(&name_buf[..n.min(name_buf.len())]))
            }
            // On the stack, like every other name the scan reads.
            _ => {
                use std::io::Write;
                let mut b = [0u8; crate::consts::PROC_NAME_CAP];
                let mut w = &mut b[..];
                let _ = write!(w, "pid_{pid}");
                let n = crate::consts::PROC_NAME_CAP - w.len();
                ProcName::new(std::str::from_utf8(&b[..n]).unwrap_or_default())
            }
        };

        let ticks = mach_time_to_ticks(
            task_info
                .pti_total_user
                .saturating_add(task_info.pti_total_system),
            timebase,
            hz,
        );
        // `pti_resident_size` is BYTES. The consumer (`proc.rs`) multiplies
        // `rss_pages` by this same `sysconf` page size, so divide by it here:
        // a 4096 constant made every RSS 4x too large on 16 KiB pages (M.PAGESIZE).
        let rss_pages = task_info.pti_resident_size / page_size;

        out.push(RawProcStat {
            // `pid > 0` was checked at the top of the loop.
            pid: u32::try_from(pid).unwrap_or(0),
            stat_comm: ProcName::default(),
            comm,
            ticks,
            starttime: 0,
            rss_pages,
        });
    }
}

#[cfg(not(target_os = "macos"))]
pub const fn scan_macos(_out: &mut Vec<RawProcStat>, _pids: &mut Vec<i32>) {}
