use std::fs::File;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use genesis_engine::checkpoint::{atomic_write, control_path, sidecar};

use crate::host;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Mode {
    Busy,
    Idle,
    Auto,
}

impl Mode {
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "busy" => Some(Self::Busy),
            "idle" => Some(Self::Idle),
            "auto" => Some(Self::Auto),
            _ => None,
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::Busy => "busy",
            Self::Idle => "idle",
            Self::Auto => "auto",
        }
    }

    pub fn save(self, checkpoint: &Path) -> io::Result<()> {
        let path = control_path(checkpoint, ".cpu")?;
        atomic_write(&path, self.name().as_bytes())
    }

    fn read(path: &Path) -> io::Result<Option<Self>> {
        let file = match File::open(path) {
            Ok(file) => file,
            Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(err) => return Err(err),
        };
        let mut text = String::new();
        file.take(17).read_to_string(&mut text)?;
        if text.len() > 16 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "CPU mode file is too long",
            ));
        }
        Self::parse(text.trim()).map(Some).ok_or_else(|| {
            io::Error::new(io::ErrorKind::InvalidData, "expected busy, idle, or auto")
        })
    }
}

#[derive(Clone, Copy)]
pub struct Policy {
    pub busy: u8,
    pub idle: u8,
    pub threshold: Duration,
    pub startup: Mode,
}

impl Policy {
    fn profile(
        self,
        mode: Mode,
        time_since_input: Option<Duration>,
        other_cpu_busy: bool,
    ) -> Profile {
        let idle = match mode {
            Mode::Idle => true,
            Mode::Busy => false,
            Mode::Auto => {
                !other_cpu_busy && time_since_input.is_some_and(|time| time >= self.threshold)
            }
        };
        Profile {
            mode,
            idle,
            percent: if idle { self.idle } else { self.busy },
        }
    }
}

#[derive(Clone, Copy, Eq, PartialEq)]
pub struct Profile {
    mode: Mode,
    idle: bool,
    pub percent: u8,
}

impl Profile {
    pub fn report(self) {
        let state = if self.idle { "idle" } else { "busy" };
        println!(
            "CPU profile {state} ({} mode), target {}%.",
            self.mode.name(),
            self.percent
        );
    }
}

pub struct Control {
    path: Option<PathBuf>,
    policy: Policy,
    warned: bool,
    load: LoadMonitor,
}

impl Control {
    pub fn new(checkpoint: Option<&Path>, policy: Policy) -> Self {
        Self {
            path: checkpoint.map(|path| sidecar(path, ".cpu")),
            policy,
            warned: false,
            load: LoadMonitor::new(),
        }
    }

    pub fn refresh(&mut self, own_cpu: Duration) -> Profile {
        let resolved = self
            .path
            .as_deref()
            .map_or(Ok(None), Mode::read)
            .map(|mode| mode.unwrap_or(self.policy.startup));
        let observed = resolved.and_then(|mode| {
            if mode == Mode::Auto {
                let idle_time = host::time_since_input()?;
                let other_busy = self.load.is_busy(own_cpu)?;
                Ok(self.policy.profile(mode, Some(idle_time), other_busy))
            } else {
                self.load = LoadMonitor::new();
                Ok(self.policy.profile(mode, None, false))
            }
        });
        match observed {
            Ok(profile) => {
                self.warned = false;
                profile
            }
            Err(err) => {
                if !self.warned {
                    eprintln!("CPU profile control unavailable ({err}). Using Busy mode.");
                }
                self.warned = true;
                self.load = LoadMonitor::new();
                self.policy.profile(Mode::Busy, None, true)
            }
        }
    }
}

struct LoadMonitor {
    previous: Option<(Instant, host::SystemCpu, Duration)>,
    busy: bool,
}

impl LoadMonitor {
    fn new() -> Self {
        Self {
            previous: None,
            busy: true,
        }
    }

    fn is_busy(&mut self, own_cpu: Duration) -> io::Result<bool> {
        if self
            .previous
            .is_some_and(|(time, _, _)| time.elapsed() < Duration::from_secs(2))
        {
            return Ok(self.busy);
        }
        let current = host::system_cpu()?;
        if let Some((_, previous, previous_own)) = self.previous {
            self.observe(previous, current, own_cpu.saturating_sub(previous_own));
        }
        self.previous = Some((Instant::now(), current, own_cpu));
        Ok(self.busy)
    }

    fn observe(
        &mut self,
        previous: host::SystemCpu,
        current: host::SystemCpu,
        own_delta: Duration,
    ) {
        let total = current.total_100ns.saturating_sub(previous.total_100ns);
        if total == 0 {
            self.busy = true;
            return;
        }
        let idle = current.idle_100ns.saturating_sub(previous.idle_100ns);
        let own = (own_delta.as_nanos() / 100).min(u128::from(total)) as u64;
        let outside_busy = total.saturating_sub(idle).saturating_sub(own);
        let share = outside_busy as f64 / total as f64;
        // Keep separate enter and exit thresholds so brief fluctuations do not switch caps.
        self.busy = if self.busy {
            share >= 0.15
        } else {
            share >= 0.25
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn auto_switches_at_threshold_and_manual_modes_override_input() {
        let policy = Policy {
            busy: 10,
            idle: 60,
            threshold: Duration::from_secs(300),
            startup: Mode::Auto,
        };
        let just_before = Some(Duration::from_secs(299));
        let threshold = Some(Duration::from_secs(300));
        assert_eq!(policy.profile(Mode::Auto, just_before, false).percent, 10);
        assert_eq!(policy.profile(Mode::Auto, threshold, false).percent, 60);
        assert_eq!(policy.profile(Mode::Auto, None, false).percent, 10);
        assert_eq!(policy.profile(Mode::Busy, threshold, false).percent, 10);
        assert_eq!(policy.profile(Mode::Idle, just_before, true).percent, 60);
    }

    #[test]
    fn auto_load_guard_ignores_genesis_and_has_hysteresis() {
        let mut load = LoadMonitor::new();
        let ticks = |total, idle| host::SystemCpu {
            total_100ns: total,
            idle_100ns: idle,
        };
        let start = ticks(10_000, 5_000);
        let with_idle = |idle: u64| ticks(20_000, 5_000 + idle);

        // 40% total busy, 30% Genesis, leaving 10% attributable to other processes.
        load.observe(start, with_idle(6_000), Duration::from_micros(300));
        assert!(!load.busy);
        load.observe(start, with_idle(5_000), Duration::from_micros(200));
        assert!(load.busy);
        load.observe(start, with_idle(5_000), Duration::from_micros(300));
        assert!(load.busy);
        load.observe(start, with_idle(6_000), Duration::from_micros(300));
        assert!(!load.busy);
    }
}
