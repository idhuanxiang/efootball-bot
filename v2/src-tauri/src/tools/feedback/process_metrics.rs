#[cfg(windows)]
pub(crate) fn process_counts() -> Option<(u32, u32)> {
    use windows::Win32::System::{
        Diagnostics::ToolHelp::{CreateToolhelp32Snapshot, Process32First, Process32Next, PROCESSENTRY32, TH32CS_SNAPPROCESS},
        Threading::{GetCurrentProcess, GetProcessHandleCount},
    };
    let mut handles = 0;
    // The process pseudo-handle is borrowed. Only the snapshot needs closing.
    unsafe {
        GetProcessHandleCount(GetCurrentProcess(), &mut handles).ok()?;
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0).ok()?;
        let mut entry = PROCESSENTRY32 { dwSize: std::mem::size_of::<PROCESSENTRY32>() as u32, ..Default::default() };
        let mut ok = Process32First(snap, &mut entry).is_ok();
        while ok && entry.th32ProcessID != std::process::id() {
            ok = Process32Next(snap, &mut entry).is_ok();
        }
        let _ = windows::Win32::Foundation::CloseHandle(snap);
        ok.then_some((entry.cntThreads, handles))
    }
}

#[cfg(not(windows))]
pub(crate) fn process_counts() -> Option<(u32, u32)> { None }

#[cfg(windows)]
// Smooth short-lived allocations with disjoint three-sample windows.
// Working set is not a leak diagnosis. Do not extrapolate across a restart.
pub(super) fn working_set_delta(samples: &[(u64, u64)]) -> Option<i128> {
    if samples.len() < 6 || samples.windows(2).any(|w| w[1].0 <= w[0].0) { return None; }
    let median = |s: &[(u64,u64)]| {
        let mut v = [s[0].1, s[1].1, s[2].1];
        v.sort_unstable();
        i128::from(v[1])
    };
    Some(median(&samples[samples.len()-3..]) - median(samples))
}


/// Return `(working_set_mb, peak_working_set_mb)` for the current process on Windows.
#[cfg(target_os = "windows")]
pub(crate) fn process_memory_mb() -> Option<(f64, f64)> {
    #[repr(C)]
    #[allow(non_snake_case)]
    struct ProcessMemoryCounters {
        cb: u32,
        PageFaultCount: u32,
        PeakWorkingSetSize: usize,
        WorkingSetSize: usize,
        QuotaPeakPagedPoolUsage: usize,
        QuotaPagedPoolUsage: usize,
        QuotaPeakNonPagedPoolUsage: usize,
        QuotaNonPagedPoolUsage: usize,
        PagefileUsage: usize,
        PeakPagefileUsage: usize,
    }
    unsafe extern "system" {
        fn K32GetProcessMemoryInfo(
            process: *mut core::ffi::c_void,
            ppsmem_counters: *mut ProcessMemoryCounters,
            cb: u32,
        ) -> i32;
    }
    let handle = unsafe { windows::Win32::System::Threading::GetCurrentProcess() };
    let mut counters = ProcessMemoryCounters {
        cb: std::mem::size_of::<ProcessMemoryCounters>() as u32,
        PageFaultCount: 0,
        PeakWorkingSetSize: 0,
        WorkingSetSize: 0,
        QuotaPeakPagedPoolUsage: 0,
        QuotaPagedPoolUsage: 0,
        QuotaPeakNonPagedPoolUsage: 0,
        QuotaNonPagedPoolUsage: 0,
        PagefileUsage: 0,
        PeakPagefileUsage: 0,
    };
    let ok = unsafe {
        K32GetProcessMemoryInfo(handle.0, &mut counters, counters.cb)
    };
    if ok == 0 {
        return None;
    }
    const MB: f64 = 1024.0 * 1024.0;
    Some((
        counters.WorkingSetSize as f64 / MB,
        counters.PeakWorkingSetSize as f64 / MB,
    ))
}

#[cfg(not(target_os = "windows"))]
pub(crate) fn process_memory_mb() -> Option<(f64, f64)> {
    None
}

// Reserve half of the raw archive budget for text, navigation, and metadata.
// Decide what to include before writing evidence.json so every advertised
// screenshot actually belongs to the ZIP. This does not acquire new pixels.
pub(super) const MAX_FEEDBACK_IMAGE_BYTES: u64 = super::super::logs_and_reports::MAX_FEEDBACK_ZIP_BYTES / 2;

