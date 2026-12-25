//! Process memory (RSS / Working Set / Private Bytes) and idle CPU % measurement.

use std::time::Instant;

use serde::Serialize;

/// Memory footprint snapshot in megabytes (MiB).
#[derive(Clone, Copy, Debug, Default, Serialize)]
pub struct MemoryMetrics {
    /// Resident Working Set in MiB (Windows `WorkingSetSize` / Linux `VmRSS`).
    pub working_set_mb: f64,
    /// Private committed bytes in MiB (Windows `PrivateUsage` / Linux `VmData` fallback).
    pub private_bytes_mb: f64,
}

/// Samples current process memory usage.
pub fn sample_memory() -> MemoryMetrics {
    platform::sample_memory()
}

/// Measures single-core-equivalent process CPU % between [`CpuSampler::start`] and
/// [`CpuSampler::elapsed_cpu_percent`].
#[derive(Clone, Copy, Debug)]
pub struct CpuSampler {
    wall_start: Instant,
    proc_time_sec: f64,
}

impl CpuSampler {
    pub fn start() -> Self {
        Self {
            wall_start: Instant::now(),
            proc_time_sec: platform::process_cpu_seconds(),
        }
    }

    /// Returns `(cpu_percent_single_core, wall_elapsed_ms)`.
    pub fn sample_percent(&self) -> (f64, u64) {
        let wall_sec = self.wall_start.elapsed().as_secs_f64();
        let wall_ms = (wall_sec * 1000.0).round() as u64;
        if wall_sec <= 1e-6 {
            return (0.0, wall_ms);
        }
        let now_proc = platform::process_cpu_seconds();
        let delta_proc = (now_proc - self.proc_time_sec).max(0.0);
        let pct = (delta_proc / wall_sec) * 100.0;
        (pct, wall_ms)
    }
}

#[cfg(target_os = "windows")]
mod platform {
    use super::MemoryMetrics;
    use windows_sys::Win32::Foundation::FILETIME;
    use windows_sys::Win32::System::ProcessStatus::{
        GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS_EX,
    };
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, GetProcessTimes};

    fn filetime_to_seconds(ft: FILETIME) -> f64 {
        let ticks = (u64::from(ft.dwHighDateTime) << 32) | u64::from(ft.dwLowDateTime);
        // FILETIME is in 100-nanosecond intervals.
        (ticks as f64) * 1e-7
    }

    pub fn sample_memory() -> MemoryMetrics {
        let mut counters: PROCESS_MEMORY_COUNTERS_EX = unsafe { std::mem::zeroed() };
        counters.cb = std::mem::size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32;
        let ok = unsafe {
            GetProcessMemoryInfo(
                GetCurrentProcess(),
                (&mut counters as *mut PROCESS_MEMORY_COUNTERS_EX).cast(),
                counters.cb,
            )
        };
        if ok == 0 {
            return MemoryMetrics::default();
        }
        const MIB: f64 = 1024.0 * 1024.0;
        MemoryMetrics {
            working_set_mb: (counters.WorkingSetSize as f64) / MIB,
            private_bytes_mb: (counters.PrivateUsage as f64) / MIB,
        }
    }

    pub fn process_cpu_seconds() -> f64 {
        let mut creation = FILETIME {
            dwLowDateTime: 0,
            dwHighDateTime: 0,
        };
        let mut exit = creation;
        let mut kernel = creation;
        let mut user = creation;
        let ok = unsafe {
            GetProcessTimes(
                GetCurrentProcess(),
                &mut creation,
                &mut exit,
                &mut kernel,
                &mut user,
            )
        };
        if ok == 0 {
            return 0.0;
        }
        filetime_to_seconds(kernel) + filetime_to_seconds(user)
    }
}

#[cfg(target_os = "linux")]
mod platform {
    use super::MemoryMetrics;

    pub fn sample_memory() -> MemoryMetrics {
        let Ok(status) = std::fs::read_to_string("/proc/self/status") else {
            return MemoryMetrics::default();
        };
        let mut rss_kb = 0.0f64;
        let mut anon_kb = 0.0f64;
        for line in status.lines() {
            if let Some(rest) = line.strip_prefix("VmRSS:") {
                rss_kb = parse_kb(rest);
            } else if let Some(rest) = line.strip_prefix("RssAnon:") {
                anon_kb = parse_kb(rest);
            }
        }
        MemoryMetrics {
            working_set_mb: rss_kb / 1024.0,
            private_bytes_mb: if anon_kb > 0.0 {
                anon_kb / 1024.0
            } else {
                rss_kb / 1024.0
            },
        }
    }

    fn parse_kb(text: &str) -> f64 {
        text.split_whitespace()
            .next()
            .and_then(|tok| tok.parse::<f64>().ok())
            .unwrap_or(0.0)
    }

    pub fn process_cpu_seconds() -> f64 {
        let Ok(stat) = std::fs::read_to_string("/proc/self/stat") else {
            return 0.0;
        };
        // Field 2 is comm in parentheses; split after last ')'.
        let Some(after_comm) = stat.rsplit_once(')').map(|(_, r)| r) else {
            return 0.0;
        };
        let fields: Vec<&str> = after_comm.split_whitespace().collect();
        // After ')', utime is index 11 (field 14) and stime is index 12 (field 15).
        let utime: f64 = fields.get(11).and_then(|s| s.parse().ok()).unwrap_or(0.0);
        let stime: f64 = fields.get(12).and_then(|s| s.parse().ok()).unwrap_or(0.0);
        let ticks_per_sec = unsafe { libc::sysconf(libc::_SC_CLK_TCK) };
        let hz = if ticks_per_sec > 0 {
            ticks_per_sec as f64
        } else {
            100.0
        };
        (utime + stime) / hz
    }
}

#[cfg(not(any(target_os = "windows", target_os = "linux")))]
mod platform {
    use super::MemoryMetrics;

    pub fn sample_memory() -> MemoryMetrics {
        MemoryMetrics::default()
    }

    pub fn process_cpu_seconds() -> f64 {
        0.0
    }
}
