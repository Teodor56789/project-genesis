//! A quasi-static frictional fault experiment on a plane discretized into patches.

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Patch {
    pub normal_pa: f64,
    pub pore_pressure_pa: f64,
    pub load_pa_per_day: f64,
    pub relaxation_per_day: f64,
    pub static_friction: f64,
    pub sliding_friction: f64,
    pub shear_pa: f64,
    pub total_slip_m: f64,
}

impl Patch {
    fn valid(self) -> bool {
        [
            self.normal_pa,
            self.pore_pressure_pa,
            self.load_pa_per_day,
            self.relaxation_per_day,
            self.static_friction,
            self.sliding_friction,
            self.shear_pa,
            self.total_slip_m,
        ]
        .into_iter()
        .all(|value| value.is_finite() && value >= 0.0)
            && self.normal_pa > self.pore_pressure_pa
            && self.static_friction > self.sliding_friction
    }

    fn normal_effective(self) -> f64 {
        self.normal_pa - self.pore_pressure_pa
    }

    fn fails(self) -> bool {
        self.shear_pa >= self.static_friction * self.normal_effective()
    }

    fn loaded_shear(self, days: f64) -> f64 {
        if self.relaxation_per_day == 0.0 {
            return self.shear_pa + days * self.load_pa_per_day;
        }
        let decay = -days * self.relaxation_per_day;
        self.shear_pa * decay.exp()
            + self.load_pa_per_day * (-decay.exp_m1() / self.relaxation_per_day)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Geometry {
    pub along_strike: usize,
    pub along_dip: usize,
    pub patch_area_m2: f64,
    pub stiffness_pa_per_m: f64,
    pub shear_modulus_pa: f64,
    pub redistributed_fraction: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Fault {
    plane: Geometry,
    patches: Vec<Patch>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Slip {
    pub patch: usize,
    pub displacement_m: f64,
    pub stress_drop_pa: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Rupture {
    pub nucleation: usize,
    pub patches: Vec<Slip>,
    pub scalar_moment_nm: f64,
}

impl Fault {
    pub fn new(plane: Geometry, patches: Vec<Patch>) -> Option<Self> {
        let count = plane.along_strike.checked_mul(plane.along_dip)?;
        let valid = count > 0
            && count == patches.len()
            && [
                plane.patch_area_m2,
                plane.stiffness_pa_per_m,
                plane.shear_modulus_pa,
            ]
            .into_iter()
            .all(|value| value.is_finite() && value > 0.0)
            && (0.0..1.0).contains(&plane.redistributed_fraction)
            && patches.iter().copied().all(Patch::valid);
        valid.then_some(Self { plane, patches })
    }

    pub fn patches(&self) -> &[Patch] {
        &self.patches
    }

    pub fn set_pore_pressure(&mut self, patch: usize, pressure_pa: f64) -> bool {
        let Some(cell) = self.patches.get_mut(patch) else {
            return false;
        };
        if !pressure_pa.is_finite() || !(0.0..cell.normal_pa).contains(&pressure_pa) {
            return false;
        }
        cell.pore_pressure_pa = pressure_pa;
        true
    }

    /// Apply slow loading for an elapsed period and resolve any immediate rupture cascades.
    pub fn advance(&mut self, days: f64) -> Option<Vec<Rupture>> {
        if !days.is_finite()
            || days < 0.0
            || self
                .patches
                .iter()
                .any(|patch| !patch.loaded_shear(days).is_finite())
        {
            return None;
        }
        for patch in &mut self.patches {
            patch.shear_pa = patch.loaded_shear(days);
        }
        if !self.patches.iter().copied().any(Patch::fails) {
            return Some(Vec::new());
        }

        let mut slipped = vec![false; self.patches.len()];
        let mut ruptures = Vec::new();
        for start in 0..self.patches.len() {
            if !slipped[start] && self.patches[start].fails() {
                ruptures.push(self.rupture(start, &mut slipped));
            }
        }
        Some(ruptures)
    }

    fn rupture(&mut self, start: usize, slipped: &mut [bool]) -> Rupture {
        let mut pending = vec![start];
        let mut rupture = Rupture {
            nucleation: start,
            patches: Vec::new(),
            scalar_moment_nm: 0.0,
        };
        let mut next = 0;
        while let Some(&index) = pending.get(next) {
            next += 1;
            if slipped[index] || !self.patches[index].fails() {
                continue;
            }
            slipped[index] = true;
            let adjacent = self.neighbors(index);
            let patch = &mut self.patches[index];
            let residual = patch.sliding_friction * patch.normal_effective();
            let drop_pa = patch.shear_pa - residual;
            let displacement_m = drop_pa / self.plane.stiffness_pa_per_m;
            patch.shear_pa = residual;
            patch.total_slip_m += displacement_m;
            rupture.scalar_moment_nm +=
                displacement_m * self.plane.patch_area_m2 * self.plane.shear_modulus_pa;
            rupture.patches.push(Slip {
                patch: index,
                displacement_m,
                stress_drop_pa: drop_pa,
            });
            let neighbor_count = adjacent.iter().flatten().count().max(1);
            let redistributed = drop_pa * self.plane.redistributed_fraction / neighbor_count as f64;

            for neighbor in adjacent.into_iter().flatten() {
                self.patches[neighbor].shear_pa += redistributed;
                if !slipped[neighbor] && self.patches[neighbor].fails() {
                    pending.push(neighbor);
                }
            }
        }
        rupture
    }

    fn neighbors(&self, index: usize) -> [Option<usize>; 4] {
        let across = self.plane.along_strike;
        let x = index % across;
        let y = index / across;
        [
            (x > 0).then(|| index - 1),
            (x + 1 < across).then_some(index + 1),
            (y > 0).then(|| index - across),
            (y + 1 < self.plane.along_dip).then_some(index + across),
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn patches(shear: [f64; 3], load: f64) -> Fault {
        let shape = Geometry {
            along_strike: 3,
            along_dip: 1,
            patch_area_m2: 500_000.0,
            stiffness_pa_per_m: 15e6,
            shear_modulus_pa: 30e9,
            redistributed_fraction: 0.45,
        };
        let plane = shear.map(|shear_pa| Patch {
            normal_pa: 12e6,
            pore_pressure_pa: 2e6,
            load_pa_per_day: load,
            relaxation_per_day: 0.0,
            static_friction: 0.60,
            sliding_friction: 0.40,
            shear_pa,
            total_slip_m: 0.0,
        });
        Fault::new(shape, plane.to_vec()).unwrap()
    }

    #[test]
    fn quiet_fault_can_stay_locked_without_scheduled_ruptures() {
        let mut quiet = patches([500_000.0; 3], 0.0);
        for _ in 0..10_000 {
            assert!(quiet.advance(1.0).unwrap().is_empty());
        }
        assert!(
            quiet
                .patches()
                .iter()
                .all(|patch| patch.total_slip_m == 0.0)
        );
    }

    #[test]
    fn loading_can_nucleate_and_transfer_stress_to_neighbors() {
        let mut loaded = patches([5.9e6, 5.3e6, 1.0e6], 100_000.0);
        assert!(loaded.advance(0.5).unwrap().is_empty());
        let result = loaded.advance(0.5).unwrap();
        assert_eq!(result.len(), 1);
        assert_eq!(result[0].nucleation, 0);
        assert_eq!(result[0].patches.len(), 2);
        assert_eq!(loaded.patches()[2].total_slip_m, 0.0);
        assert!(result[0].scalar_moment_nm > 0.0);
    }

    #[test]
    fn higher_pore_pressure_can_trigger_an_already_loaded_fault() {
        let mut fault = patches([3.7e6, 1.0e6, 1.0e6], 0.0);
        assert!(fault.advance(0.0).unwrap().is_empty());
        assert!(fault.set_pore_pressure(0, 6e6));
        let result = fault.advance(0.0).unwrap();
        assert_eq!(result.len(), 1);
        assert_eq!(result[0].nucleation, 0);
        assert!(!fault.set_pore_pressure(0, 12e6));
    }

    #[test]
    fn creep_can_balance_ongoing_loading_without_a_rupture() {
        let mut creeping = patches([1.5e6; 3], 1000.0);
        for patch in &mut creeping.patches {
            patch.relaxation_per_day = 0.001;
        }
        assert!(creeping.advance(50_000.0).unwrap().is_empty());
        for patch in creeping.patches() {
            assert!((patch.shear_pa - 1.0e6).abs() < 1e-6);
        }
    }
}
