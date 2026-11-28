//! Water–ice phase equilibrium with a sensible and latent heat ledger.

pub const FUSION_J_KG: f64 = 333_550.0;
const FRESH_FREEZING_K: f64 = 273.15;
const CRYOSCOPIC_K: f64 = 54.0;
const MAX_SALT_PER_LIQUID: f64 = 0.08;

#[derive(Clone, Copy, Debug)]
pub struct Layer {
    pub water_kg: f64,
    pub salt_kg: f64,
    /// Effective sensible heat capacity, including the substrate if present.
    pub sensible_j_k: f64,
    /// Relative to the frozen inventory at the fresh freezing point.
    pub heat_j: f64,
}

#[derive(Clone, Copy, Debug)]
pub struct Equilibrium {
    pub temperature_k: f64,
    pub liquid_kg: f64,
    pub ice_kg: f64,
    pub dissolved_salt_kg: f64,
}

impl Layer {
    pub fn equilibrium(self) -> Option<Equilibrium> {
        if !self.water_kg.is_finite()
            || self.water_kg < 0.0
            || !self.salt_kg.is_finite()
            || self.salt_kg < 0.0
            || self.salt_kg > self.water_kg * MAX_SALT_PER_LIQUID
            || !self.sensible_j_k.is_finite()
            || self.sensible_j_k <= 0.0
            || !self.heat_j.is_finite()
        {
            return None;
        }
        let sensible_only = |liquid: f64| {
            FRESH_FREEZING_K + (self.heat_j - liquid * FUSION_J_KG) / self.sensible_j_k
        };
        let freezing = |liquid: f64| FRESH_FREEZING_K - CRYOSCOPIC_K * self.salt_kg / liquid;
        let (liquid, temperature) = if self.salt_kg == 0.0 {
            let liquid = (self.heat_j / FUSION_J_KG).clamp(0.0, self.water_kg);
            (liquid, sensible_only(liquid))
        } else if sensible_only(self.water_kg) >= freezing(self.water_kg) {
            (self.water_kg, sensible_only(self.water_kg))
        } else {
            let mut low = self.salt_kg / MAX_SALT_PER_LIQUID;
            let mut high = self.water_kg;
            if sensible_only(low) < freezing(low) {
                return None;
            }
            for _ in 0..48 {
                let mid = (low + high) * 0.5;
                if sensible_only(mid) > freezing(mid) {
                    low = mid;
                } else {
                    high = mid;
                }
            }
            let liquid = (low + high) * 0.5;
            (liquid, sensible_only(liquid))
        };
        if !temperature.is_finite() || temperature <= 0.0 {
            return None;
        }
        Some(Equilibrium {
            temperature_k: temperature,
            liquid_kg: liquid,
            ice_kg: self.water_kg - liquid,
            dissolved_salt_kg: self.salt_kg,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn assert_budget(layer: Layer, outcome: Equilibrium) {
        assert!((outcome.liquid_kg + outcome.ice_kg - layer.water_kg).abs() < 1e-12);
        assert_eq!(outcome.dissolved_salt_kg, layer.salt_kg);
        let reconciled = (outcome.temperature_k - FRESH_FREEZING_K) * layer.sensible_j_k
            + outcome.liquid_kg * FUSION_J_KG;
        assert!((reconciled - layer.heat_j).abs() < 1e-7);
    }

    #[test]
    fn melting_fresh_ice_uses_energy_without_warming_the_coexisting_phases() {
        let base = Layer {
            water_kg: 10.0,
            salt_kg: 0.0,
            sensible_j_k: 42_000.0,
            heat_j: 0.0,
        };
        let half = Layer {
            heat_j: 5.0 * FUSION_J_KG,
            ..base
        };
        let state = half.equilibrium().unwrap();
        assert_eq!(state.temperature_k, FRESH_FREEZING_K);
        assert_eq!(state.ice_kg, 5.0);
        assert_budget(half, state);
    }

    #[test]
    fn salt_delays_freezing_and_concentrates_in_remaining_brine() {
        let brine = Layer {
            water_kg: 10.0,
            salt_kg: 0.35,
            sensible_j_k: 42_000.0,
            heat_j: 10.0 * FUSION_J_KG - 42_000.0,
        };
        let fresh = Layer {
            salt_kg: 0.0,
            ..brine
        };
        assert!(fresh.equilibrium().unwrap().ice_kg > 0.0);
        assert_eq!(brine.equilibrium().unwrap().ice_kg, 0.0);
        let colder = Layer {
            heat_j: brine.heat_j - 8.0e5,
            ..brine
        };
        let state = colder.equilibrium().unwrap();
        assert!(state.ice_kg > 0.0);
        assert!(state.temperature_k < FRESH_FREEZING_K - 1.9);
        assert!(state.dissolved_salt_kg / state.liquid_kg > 0.035);
        assert_budget(colder, state);
    }
}
