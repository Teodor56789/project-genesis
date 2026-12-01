//! A four-layer soil column with explicit surface radiation and a conductive heat ledger.

const THICKNESS_M: [f64; 4] = [0.03, 0.12, 0.4, 1.5];
pub(crate) const LONGWAVE_EMISSIVITY: f64 = 0.96;
pub(crate) const STEFAN_BOLTZMANN: f64 = 5.670_374_419e-8;
const LATENT_J_PER_KG: f64 = 2.45e6;
const SENSIBLE_CONDUCTANCE: f64 = 12.0;

#[derive(Clone, Copy, Debug)]
pub struct Boundary {
    pub air_k: f64,
    pub deep_ground_k: f64,
    pub incoming_shortwave_w_m2: f64,
    pub incoming_longwave_w_m2: f64,
    pub albedo: f64,
    pub evaporated_kg_m2: f64,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct SnowInsulation {
    pub(crate) cover: f64,
    pub(crate) resistance_m2_k_w: f64,
}

#[derive(Clone, Copy, Debug)]
pub struct Transfers {
    pub net_radiation_j_m2: f64,
    pub sensible_j_m2: f64,
    pub deep_ground_j_m2: f64,
    pub evaporation_j_m2: f64,
}

impl Transfers {
    pub fn net_j_m2(self) -> f64 {
        self.net_radiation_j_m2 + self.sensible_j_m2 + self.deep_ground_j_m2 - self.evaporation_j_m2
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Soil {
    pub(crate) temperatures_k: [f64; 4],
    capacities_j_m2_k: [f64; 4],
    conductivity_w_m_k: f64,
}

impl Soil {
    pub fn new(initial_k: f64, saturation: f64) -> Option<Self> {
        if !(200.0..=350.0).contains(&initial_k) || !(0.0..=1.0).contains(&saturation) {
            return None;
        }
        let volumetric = 1.18e6 + 1.12e6 * saturation;
        Some(Self {
            temperatures_k: [initial_k; 4],
            capacities_j_m2_k: THICKNESS_M.map(|height| volumetric * height),
            conductivity_w_m_k: 0.26 + 1.36 * saturation,
        })
    }

    pub fn temperatures_k(self) -> [f64; 4] {
        self.temperatures_k
    }

    pub fn energy_j_m2(self) -> f64 {
        self.temperatures_k
            .into_iter()
            .zip(self.capacities_j_m2_k)
            .map(|(temperature, capacity)| temperature * capacity)
            .sum()
    }

    pub(crate) fn surface_heat_above(self, temperature_k: f64) -> f64 {
        self.capacities_j_m2_k[0] * (self.temperatures_k[0] - temperature_k).max(0.0)
    }

    pub(crate) fn add_surface_heat_capacity(&mut self, capacity_j_m2_k: f64) {
        self.capacities_j_m2_k[0] += capacity_j_m2_k;
    }

    pub(crate) fn surface_heat_capacity(&self) -> f64 {
        self.capacities_j_m2_k[0]
    }

    /// Couple pore water to the first node below the radiating surface.
    pub(crate) fn pore_heat_node(&mut self) -> (&mut f64, f64) {
        (&mut self.temperatures_k[1], self.capacities_j_m2_k[1])
    }

    pub fn step(&mut self, boundary: Boundary, seconds: f64) -> Option<Transfers> {
        self.step_with_snow(boundary, seconds, None)
    }

    pub(crate) fn step_with_snow(
        &mut self,
        boundary: Boundary,
        seconds: f64,
        snow: Option<SnowInsulation>,
    ) -> Option<Transfers> {
        if !(0.0..=900.0).contains(&seconds)
            || !(200.0..=350.0).contains(&boundary.air_k)
            || !(200.0..=350.0).contains(&boundary.deep_ground_k)
            || !(0.0..=1.0).contains(&boundary.albedo)
            || [
                boundary.incoming_shortwave_w_m2,
                boundary.incoming_longwave_w_m2,
                boundary.evaporated_kg_m2,
            ]
            .into_iter()
            .any(|value| !value.is_finite() || value < 0.0)
        {
            return None;
        }
        if seconds == 0.0 && boundary.evaporated_kg_m2 != 0.0 {
            return None;
        }
        let radiated = LONGWAVE_EMISSIVITY * STEFAN_BOLTZMANN * self.temperatures_k[0].powi(4);
        let radiation = seconds
            * (boundary.incoming_shortwave_w_m2 * (1.0 - boundary.albedo)
                + LONGWAVE_EMISSIVITY * boundary.incoming_longwave_w_m2
                - radiated);
        let latent = boundary.evaporated_kg_m2 * LATENT_J_PER_KG;
        let deep_link = seconds * self.conductivity_w_m_k / THICKNESS_M[3];
        let air_link = seconds * SENSIBLE_CONDUCTANCE;
        let mut diagonal = self.capacities_j_m2_k;
        let mut right: [f64; 4] = std::array::from_fn(|i| diagonal[i] * self.temperatures_k[i]);
        let mut links: [f64; 3] = std::array::from_fn(|i| {
            seconds * self.conductivity_w_m_k / (0.5 * (THICKNESS_M[i] + THICKNESS_M[i + 1]))
        });
        if let Some(snow) = snow {
            // The top node represents the radiating surface. The next node
            // exchanges heat through bare and snow-covered areas in parallel.
            let bare_resistance = 0.5 * (THICKNESS_M[0] + THICKNESS_M[1]) / self.conductivity_w_m_k;
            let covered_link = seconds / (bare_resistance + snow.resistance_m2_k_w);
            links[0] = (1.0 - snow.cover) * links[0] + snow.cover * covered_link;
        }
        for (i, &link) in links.iter().enumerate() {
            diagonal[i] += link;
            diagonal[i + 1] += link;
        }
        diagonal[0] += air_link;
        right[0] += radiation - latent + air_link * boundary.air_k;
        diagonal[3] += deep_link;
        right[3] += deep_link * boundary.deep_ground_k;

        for (i, &link) in links.iter().enumerate() {
            let ratio = link / diagonal[i];
            diagonal[i + 1] -= ratio * link;
            right[i + 1] += ratio * right[i];
        }
        let mut result = [0.0; 4];
        result[3] = right[3] / diagonal[3];
        for (i, &link) in links.iter().enumerate().rev() {
            result[i] = (right[i] + link * result[i + 1]) / diagonal[i];
        }
        if !result
            .iter()
            .all(|temperature| (160.0..=380.0).contains(temperature))
        {
            return None;
        }
        self.temperatures_k = result;
        Some(Transfers {
            net_radiation_j_m2: radiation,
            sensible_j_m2: air_link * (boundary.air_k - result[0]),
            deep_ground_j_m2: deep_link * (boundary.deep_ground_k - result[3]),
            evaporation_j_m2: latent,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn snow_resistance_reduces_subsoil_cooling_without_losing_energy() {
        let boundary = Boundary {
            air_k: 263.0,
            deep_ground_k: 281.0,
            incoming_shortwave_w_m2: 0.0,
            incoming_longwave_w_m2: 245.0,
            albedo: 0.78,
            evaporated_kg_m2: 0.0,
        };
        let run = |cover| {
            let mut soil = Soil::new(281.0, 0.4).unwrap();
            let initial = soil.energy_j_m2();
            let mut boundary_energy = 0.0;
            for _ in 0..96 {
                boundary_energy += soil
                    .step_with_snow(
                        boundary,
                        900.0,
                        (cover > 0.0).then_some(SnowInsulation {
                            cover,
                            resistance_m2_k_w: 1.0,
                        }),
                    )
                    .unwrap()
                    .net_j_m2();
            }
            assert!((soil.energy_j_m2() - initial - boundary_energy).abs() < 1e-4);
            soil.temperatures_k()
        };
        let bare = run(0.0);
        let patchy = run(0.5);
        let covered = run(1.0);
        assert!(bare[1] < patchy[1] && patchy[1] < covered[1]);
        assert!(covered[0] < bare[0]);
    }

    fn trial(saturation: f64, dt: f64) -> (f64, f64) {
        let mut soil = Soil::new(291.0, saturation).unwrap();
        let initial = soil.energy_j_m2();
        let mut input = 0.0;
        let mut lo: f64 = f64::INFINITY;
        let mut hi: f64 = 0.0;
        let days = 10;
        let steps = (86_400.0 / dt) as usize;
        for t in 0..days * steps {
            let solar = (-(std::f64::consts::TAU * ((t % steps) as f64 + 0.5) / steps as f64)
                .cos())
            .max(0.0);
            input += soil
                .step(
                    Boundary {
                        air_k: 293.0,
                        deep_ground_k: 291.0,
                        incoming_shortwave_w_m2: 620.0 * solar,
                        incoming_longwave_w_m2: 320.0,
                        albedo: 0.30,
                        evaporated_kg_m2: 0.2 * saturation * solar * dt / 3600.0,
                    },
                    dt,
                )
                .unwrap()
                .net_j_m2();
            if t >= (days - 1) * steps {
                lo = lo.min(soil.temperatures_k()[0]);
                hi = hi.max(soil.temperatures_k()[0]);
            }
        }
        let residual = soil.energy_j_m2() - initial - input;
        assert!(
            residual.abs() / initial < 1e-12,
            "saturation {saturation}, dt {dt}, residual {residual} J/m², inventory {initial} J/m²"
        );
        (lo, hi)
    }

    #[test]
    fn wet_ground_buffers_diurnal_temperature_and_balances_energy() {
        let dry = trial(0.0, 900.0);
        let wet = trial(0.8, 900.0);
        let refined = trial(0.8, 450.0);
        assert!(dry.1 - dry.0 > wet.1 - wet.0 + 5.0);
        assert!((wet.0 - refined.0).abs() < 1.0);
        assert!((wet.1 - refined.1).abs() < 1.0);
    }
}
