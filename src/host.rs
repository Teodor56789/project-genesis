use std::io;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

static STOP: AtomicBool = AtomicBool::new(false);

pub struct Background {
    pub policy: &'static str,
    pub logical_cpus: usize,
    baseline: Sample,
    started: Instant,
    window: (Instant, Duration),
    max_cpu: f64,
    job: Option<platform::Job>,
}

#[derive(Clone, Copy)]
pub struct Sample {
    pub cpu: Duration,
    pub working_set: u64,
    pub working_set_peak: u64,
    pub private_commit: u64,
}

impl Background {
    pub fn start(percent: u8) -> io::Result<Self> {
        let logical_cpus = std::thread::available_parallelism()?.get();
        let (job, policy) = platform::configure(percent)?;
        let baseline = platform::sample()?;
        let started = Instant::now();
        Ok(Self {
            policy,
            logical_cpus,
            baseline,
            started,
            window: (started, baseline.cpu),
            max_cpu: f64::from(percent) / 100.0,
            job,
        })
    }

    pub fn sample(&self) -> io::Result<Sample> {
        platform::sample()
    }

    pub fn set_cpu_limit(&mut self, percent: u8, sample: Sample) {
        if let Some(job) = &self.job
            && let Err(err) = job.set_cpu_limit(percent)
        {
            eprintln!(
                "Could not change the Windows Job Object rate ({err}). Applying measured pacing."
            );
        }
        self.max_cpu = f64::from(percent) / 100.0;
        self.window = (Instant::now(), sample.cpu);
    }

    pub fn pace(&mut self, sample: Sample) {
        let elapsed = self.window.0.elapsed();
        let cpu = sample.cpu.saturating_sub(self.window.1);
        let required = cpu.div_f64(self.max_cpu * self.logical_cpus as f64);
        if required > elapsed {
            std::thread::sleep((required - elapsed).min(Duration::from_millis(250)));
        }
        // Keep a short history to accommodate the host CPU timer's quantization.
        if self.window.0.elapsed() >= required.max(Duration::from_millis(250)) {
            self.window = (Instant::now(), sample.cpu);
        }
    }

    pub fn elapsed(&self) -> Duration {
        self.started.elapsed()
    }

    pub fn average_cpu(&self, sample: Sample) -> f64 {
        100.0 * sample.cpu.saturating_sub(self.baseline.cpu).as_secs_f64()
            / (self.elapsed().as_secs_f64().max(f64::EPSILON) * self.logical_cpus as f64)
    }
}

pub fn time_since_input() -> io::Result<Duration> {
    platform::time_since_input()
}

#[derive(Clone, Copy)]
pub struct SystemCpu {
    pub total_100ns: u64,
    pub idle_100ns: u64,
}

pub fn system_cpu() -> io::Result<SystemCpu> {
    platform::system_cpu()
}

pub fn stop_requested() -> bool {
    STOP.load(Ordering::Relaxed)
}

#[cfg(windows)]
mod platform {
    use super::*;
    use std::ffi::c_void;
    use std::mem::size_of;
    use std::ptr::null;

    type Handle = *mut c_void;
    type Bool = i32;

    #[repr(C)]
    #[derive(Default)]
    struct FileTime {
        low: u32,
        high: u32,
    }

    impl FileTime {
        fn ticks(self) -> u64 {
            (u64::from(self.high) << 32) | u64::from(self.low)
        }
    }

    #[repr(C)]
    #[derive(Default)]
    struct MemoryCounters {
        cb: u32,
        page_fault_count: u32,
        peak_working_set: usize,
        working_set: usize,
        quota_peak_paged_pool_usage: usize,
        quota_paged_pool_usage: usize,
        quota_peak_non_paged_pool_usage: usize,
        quota_non_paged_pool_usage: usize,
        pagefile_usage: usize,
        peak_pagefile_usage: usize,
        private_usage: usize,
    }

    #[repr(C)]
    struct CpuRate {
        control_flags: u32,
        cpu_rate: u32,
    }

    #[repr(C)]
    struct LastInput {
        cb_size: u32,
        tick: u32,
    }

    #[link(name = "user32")]
    unsafe extern "system" {
        fn GetLastInputInfo(info: *mut LastInput) -> Bool;
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetCurrentProcess() -> Handle;
        fn GetTickCount() -> u32;
        fn GetSystemTimes(idle: *mut FileTime, kernel: *mut FileTime, user: *mut FileTime) -> Bool;
        fn SetPriorityClass(process: Handle, priority: u32) -> Bool;
        fn CreateJobObjectW(attributes: *const c_void, name: *const u16) -> Handle;
        fn SetInformationJobObject(
            job: Handle,
            class: i32,
            data: *const CpuRate,
            bytes: u32,
        ) -> Bool;
        fn AssignProcessToJobObject(job: Handle, process: Handle) -> Bool;
        fn CloseHandle(handle: Handle) -> Bool;
        fn GetProcessTimes(
            process: Handle,
            created: *mut FileTime,
            exited: *mut FileTime,
            kernel: *mut FileTime,
            user: *mut FileTime,
        ) -> Bool;
        fn K32GetProcessMemoryInfo(
            process: Handle,
            counters: *mut MemoryCounters,
            bytes: u32,
        ) -> Bool;
        fn SetConsoleCtrlHandler(
            handler: unsafe extern "system" fn(u32) -> Bool,
            add: Bool,
        ) -> Bool;
    }

    pub struct Job(Handle);
    impl Job {
        pub fn set_cpu_limit(&self, percent: u8) -> io::Result<()> {
            const CPU_RATE_CONTROL_CLASS: i32 = 15;
            const ENABLE_HARD_CAP: u32 = 0x01 | 0x04;
            let rate = CpuRate {
                control_flags: ENABLE_HARD_CAP,
                cpu_rate: u32::from(percent) * 100,
            };
            // The owning job handle and the pair of DWORDs remain valid during the call.
            if unsafe {
                SetInformationJobObject(
                    self.0,
                    CPU_RATE_CONTROL_CLASS,
                    &rate,
                    size_of::<CpuRate>() as u32,
                )
            } == 0
            {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        }
    }

    impl Drop for Job {
        fn drop(&mut self) {
            // This owning handle was returned by CreateJobObjectW.
            unsafe {
                CloseHandle(self.0);
            }
        }
    }

    unsafe extern "system" fn interrupt(event: u32) -> Bool {
        const CTRL_C: u32 = 0;
        const CTRL_BREAK: u32 = 1;
        if event == CTRL_C || event == CTRL_BREAK {
            STOP.store(true, Ordering::Relaxed);
            return 1;
        }
        0
    }

    pub fn configure(percent: u8) -> io::Result<(Option<Job>, &'static str)> {
        const BELOW_NORMAL_PRIORITY_CLASS: u32 = 0x4000;
        let process = unsafe { GetCurrentProcess() };
        // The process pseudo-handle is valid for the calling process.
        if unsafe { SetPriorityClass(process, BELOW_NORMAL_PRIORITY_CLASS) } == 0 {
            return Err(io::Error::last_os_error());
        }
        if unsafe { SetConsoleCtrlHandler(interrupt, 1) } == 0 {
            return Err(io::Error::last_os_error());
        }

        match hard_cap(process, percent) {
            Ok(job) => Ok((
                Some(job),
                "Windows Job Object hard CPU cap + measured pacing",
            )),
            Err(err) => {
                eprintln!(
                    "Windows hard CPU cap unavailable ({err}). Using measured duty-cycle pacing."
                );
                Ok((None, "below-normal priority + measured duty-cycle pacing"))
            }
        }
    }

    fn hard_cap(process: Handle, percent: u8) -> io::Result<Job> {
        let handle = unsafe { CreateJobObjectW(null(), null()) };
        if handle.is_null() {
            return Err(io::Error::last_os_error());
        }
        let job = Job(handle);
        job.set_cpu_limit(percent)?;
        if unsafe { AssignProcessToJobObject(job.0, process) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(job)
    }

    pub fn time_since_input() -> io::Result<Duration> {
        let mut info = LastInput {
            cb_size: size_of::<LastInput>() as u32,
            tick: 0,
        };
        if unsafe { GetLastInputInfo(&mut info) } == 0 {
            return Err(io::Error::other("Windows last-input time is unavailable"));
        }
        let elapsed = unsafe { GetTickCount() }.wrapping_sub(info.tick);
        // A timestamp slightly ahead of the tick counter should count as recent input.
        let elapsed = if elapsed > i32::MAX as u32 {
            0
        } else {
            elapsed
        };
        Ok(Duration::from_millis(u64::from(elapsed)))
    }

    pub fn system_cpu() -> io::Result<SystemCpu> {
        let mut idle = FileTime::default();
        let mut kernel = FileTime::default();
        let mut user = FileTime::default();
        if unsafe { GetSystemTimes(&mut idle, &mut kernel, &mut user) } == 0 {
            return Err(io::Error::last_os_error());
        }
        // Windows includes idle time in the kernel total.
        Ok(SystemCpu {
            total_100ns: kernel.ticks() + user.ticks(),
            idle_100ns: idle.ticks(),
        })
    }

    pub fn sample() -> io::Result<Sample> {
        let process = unsafe { GetCurrentProcess() };
        let mut memory = MemoryCounters {
            cb: size_of::<MemoryCounters>() as u32,
            ..Default::default()
        };
        let (mut created, mut exited, mut kernel, mut user) = (
            FileTime::default(),
            FileTime::default(),
            FileTime::default(),
            FileTime::default(),
        );
        // Windows writes only to the provided counters and FILETIME structures.
        if unsafe { K32GetProcessMemoryInfo(process, &mut memory, memory.cb) } == 0
            || unsafe {
                GetProcessTimes(process, &mut created, &mut exited, &mut kernel, &mut user)
            } == 0
        {
            return Err(io::Error::last_os_error());
        }
        Ok(Sample {
            cpu: Duration::from_nanos((kernel.ticks() + user.ticks()) * 100),
            working_set: memory.working_set as u64,
            working_set_peak: memory.peak_working_set as u64,
            private_commit: memory.private_usage as u64,
        })
    }
}

#[cfg(not(windows))]
mod platform {
    use super::*;
    pub struct Job;
    impl Job {
        pub fn set_cpu_limit(&self, _: u8) -> io::Result<()> {
            Err(unsupported())
        }
    }
    pub fn time_since_input() -> io::Result<Duration> {
        Err(unsupported())
    }
    pub fn configure(_: u8) -> io::Result<(Option<Job>, &'static str)> {
        Err(unsupported())
    }
    pub fn system_cpu() -> io::Result<SystemCpu> {
        Err(unsupported())
    }

    pub fn sample() -> io::Result<Sample> {
        Err(unsupported())
    }
    fn unsupported() -> io::Error {
        io::Error::new(
            io::ErrorKind::Unsupported,
            "resource-limited runner currently requires Windows",
        )
    }
}
