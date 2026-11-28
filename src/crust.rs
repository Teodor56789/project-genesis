//! A seeded, coarse dipping fault under a watershed. Surface displacement is a local approximation.

use crate::fault::{Fault, Geometry, Patch};
use crate::world::{CELL_METRES, HEIGHT, WIDTH, random};

const ROWS_PER_PATCH: usize = 4;
const STRIKE_PATCHES: usize = HEIGHT / ROWS_PER_PATCH;
const DIP_PATCHES: usize = 3;
pub(crate) const PATCH_COUNT: usize = STRIKE_PATCHES * DIP_PATCHES;

#[derive(Clone, Debug, PartialEq)]
pub struct Crust {
    pub trace_x: usize,
    pub rupture_count: u64,
    pub last_rupture_tick: u64,
    pub scalar_moment_nm: f64,
    pub(crate) fault: Fault,
}

impl Crust {
    pub(crate) fn founded(seed: u64, gravity: f64) -> Self {
        let mut geology = seed ^ 0x44e77bc8c1c5320d;
        let trace_x = WIDTH / 4 + (random(&mut geology) * (WIDTH / 2) as f64) as usize;
        let mut patches = Vec::with_capacity(PATCH_COUNT);
        for i in 0..PATCH_COUNT {
            let depth = 750.0 + (i / STRIKE_PATCHES) as f64 * 650.0;
            let normal_pa = 2_700.0 * gravity * depth;
            let pore_pressure_pa = 1_000.0 * gravity * depth;
            let static_friction = 0.55 + 0.15 * random(&mut geology);
            let shear_strength = static_friction * (normal_pa - pore_pressure_pa);
            let loading = 45.0 + 65.0 * random(&mut geology);
            let relaxation = match random(&mut geology) {
                selector if selector < 0.45 => 0.000004 + random(&mut geology) * 0.000003,
                _ => 0.000016 + random(&mut geology) * 0.000014,
            };
            patches.push(Patch {
                normal_pa,
                pore_pressure_pa,
                load_pa_per_day: loading,
                relaxation_per_day: relaxation,
                static_friction,
                sliding_friction: static_friction * 0.72,
                shear_pa: shear_strength * (0.30 + 0.69 * random(&mut geology)),
                total_slip_m: 0.0,
            });
        }
        Self {
            trace_x,
            rupture_count: 0,
            last_rupture_tick: 0,
            scalar_moment_nm: 0.0,
            fault: Self::restore_fault(patches).expect("founding fault parameters are valid"),
        }
    }

    pub(crate) fn restore_fault(patches: Vec<Patch>) -> Option<Fault> {
        Fault::new(
            Geometry {
                along_strike: STRIKE_PATCHES,
                along_dip: DIP_PATCHES,
                patch_area_m2: ROWS_PER_PATCH as f64 * CELL_METRES * 650.0,
                stiffness_pa_per_m: 18.0e6,
                shear_modulus_pa: 30.0e9,
                redistributed_fraction: 0.35,
            },
            patches,
        )
    }

    pub(crate) fn advance_day(&mut self, tick: u64) -> bool {
        let ruptures = self
            .fault
            .advance(1.0)
            .expect("one day of fault loading is bounded");
        if ruptures.is_empty() {
            return false;
        }
        self.rupture_count += ruptures.len() as u64;
        self.last_rupture_tick = tick;
        self.scalar_moment_nm += ruptures
            .iter()
            .map(|rupture| rupture.scalar_moment_nm)
            .sum::<f64>();
        true
    }

    pub fn vertical_offset(&self, x: usize, y: usize) -> f64 {
        let (distance, side) = if x < self.trace_x {
            (self.trace_x - x - 1, -1.0)
        } else {
            (x - self.trace_x, 1.0)
        };
        if distance >= self.trace_x.min(WIDTH - self.trace_x) {
            return 0.0;
        }

        let along = ((y as f64 + 0.5) / ROWS_PER_PATCH as f64 - 0.5)
            .clamp(0.0, (STRIKE_PATCHES - 1) as f64);
        let lower = along.floor() as usize;
        let upper = (lower + 1).min(STRIKE_PATCHES - 1);
        let blend = along.fract();
        let patches = self.fault.patches();
        let displacement = (0..DIP_PATCHES)
            .map(|depth| {
                let start = depth * STRIKE_PATCHES;
                let slip = patches[start + lower].total_slip_m * (1.0 - blend)
                    + patches[start + upper].total_slip_m * blend;
                slip * 0.5_f64.powi((depth + 1) as i32)
            })
            .sum::<f64>();

        // Equal opposite volumes across the trace. This is a footprint approximation, not a wave solver.
        side * 35_f64.to_radians().sin() * displacement * (-(distance as f64 + 0.5) / 12.0).exp()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::world::{TICKS_PER_DAY, gravity};

    #[test]
    fn founding_geology_changes_when_the_first_threshold_is_crossed() {
        let mut first_days = Vec::new();
        for seed in [0, 42, 99] {
            let mut crust = Crust::founded(seed, gravity());
            let first_day = (1..=80_000).find(|day| crust.advance_day(day * TICKS_PER_DAY));
            println!("seed {seed}: first rupture after {first_day:?} simulated days");
            first_days.push(first_day);
        }
        assert!(first_days.iter().any(Option::is_some));
        assert!(first_days.windows(2).any(|pair| pair[0] != pair[1]));
    }
}
