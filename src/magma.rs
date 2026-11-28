//! A thermal magma reservoir with pressure-driven opening and an explicit material ledger.

pub(crate) const SPECIFIC_HEAT: f64 = 1_100.0;
const LATENT_HEAT: f64 = 390_000.0;
const MAGMA_DENSITY: f64 = 2_650.0;
pub(crate) const SOLID_DENSITY: f64 = 2_850.0;
pub(crate) const SOLIDUS_K: f64 = 1_200.0;
pub(crate) const LIQUIDUS_K: f64 = 1_420.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Geometry {
    pub depth_m: f64,
    pub gravity: f64,
    pub melt_storage_m3: f64,
    pub effective_stiffness_pa: f64,
    pub fracture_strength_pa: f64,
    pub vent_conductance_kg_per_pa_s: f64,
    pub surrounding_temperature_k: f64,
    pub wall_conductance_w_per_k: f64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Eruption {
    pub rock_kg: f64,
    pub volatile_kg: f64,
    pub heat_j: f64,
}

#[derive(Clone, Copy, Debug)]
pub struct ThermalState {
    pub temperature_k: f64,
    pub melt_fraction: f64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct InvalidStep;

#[derive(Clone, Debug, PartialEq)]
pub struct Magma {
    pub(crate) geometry: Geometry,
    pub(crate) reserve_rock_kg: f64,
    pub(crate) reserve_volatile_kg: f64,
    pub(crate) chamber_heat_j: f64,
    pub(crate) vent_open: bool,
    pub(crate) extruded: Eruption,
    pub(crate) external_heat_j: f64,
}

impl Magma {
    pub fn new(
        geometry: Geometry,
        rock_kg: f64,
        volatile_kg: f64,
        temperature_k: f64,
    ) -> Option<Self> {
        let valid = [
            geometry.depth_m,
            geometry.gravity,
            geometry.melt_storage_m3,
            geometry.effective_stiffness_pa,
            geometry.fracture_strength_pa,
            geometry.vent_conductance_kg_per_pa_s,
            geometry.surrounding_temperature_k,
            geometry.wall_conductance_w_per_k,
            rock_kg,
            volatile_kg,
            temperature_k,
        ]
        .into_iter()
        .all(|value| value.is_finite() && value >= 0.0)
            && geometry.melt_storage_m3 > 0.0
            && geometry.effective_stiffness_pa > 0.0
            && rock_kg > 0.0
            && temperature_k > 0.0;
        let heat = rock_kg * enthalpy(temperature_k);
        (valid && heat.is_finite()).then_some(Self {
            geometry,
            reserve_rock_kg: rock_kg,
            reserve_volatile_kg: volatile_kg,
            chamber_heat_j: heat,
            vent_open: false,
            extruded: Eruption {
                rock_kg: 0.0,
                volatile_kg: 0.0,
                heat_j: 0.0,
            },
            external_heat_j: 0.0,
        })
    }

    pub fn thermal_state(&self) -> ThermalState {
        phase_for_heat(self.chamber_heat_j / self.reserve_rock_kg)
    }

    pub fn total_rock_kg(&self) -> f64 {
        self.reserve_rock_kg + self.extruded.rock_kg
    }
    pub fn total_volatiles_kg(&self) -> f64 {
        self.reserve_volatile_kg + self.extruded.volatile_kg
    }
    pub fn tracked_heat_j(&self) -> f64 {
        self.chamber_heat_j + self.extruded.heat_j
    }
    pub fn external_heat_j(&self) -> f64 {
        self.external_heat_j
    }
    pub fn deposit_volume_m3(&self) -> f64 {
        self.extruded.rock_kg / SOLID_DENSITY
    }

    /// Apply net heating and, where a connected vent can open, export melt and volatiles.
    pub fn step(
        &mut self,
        seconds: f64,
        heat_input_w: f64,
    ) -> Result<Option<Eruption>, InvalidStep> {
        let geometry = self.geometry;
        if !seconds.is_finite()
            || seconds < 0.0
            || !heat_input_w.is_finite()
            || heat_input_w < 0.0
            || geometry.wall_conductance_w_per_k * seconds
                > 0.25 * self.reserve_rock_kg * SPECIFIC_HEAT
        {
            return Err(InvalidStep);
        }
        let thermal = self.thermal_state();
        let wall_power = geometry.wall_conductance_w_per_k
            * (thermal.temperature_k - geometry.surrounding_temperature_k);
        let heat = ((heat_input_w - wall_power) * seconds).max(-self.chamber_heat_j);
        if !heat.is_finite() || !(self.chamber_heat_j + heat).is_finite() {
            return Err(InvalidStep);
        }
        self.chamber_heat_j += heat;
        self.external_heat_j += heat;

        let thermal = self.thermal_state();
        let melt = self.reserve_rock_kg * thermal.melt_fraction;
        let volume = melt / MAGMA_DENSITY;
        let overpressure = ((volume - geometry.melt_storage_m3) / geometry.melt_storage_m3)
            .max(0.0)
            * geometry.effective_stiffness_pa;
        let column_pressure = geometry.gravity * geometry.depth_m * MAGMA_DENSITY;
        if overpressure >= column_pressure + geometry.fracture_strength_pa {
            self.vent_open = true;
        }
        if !self.vent_open || overpressure <= column_pressure {
            self.vent_open = false;
            return Ok(None);
        }

        let remaining_melt_at_equilibrium = MAGMA_DENSITY
            * geometry.melt_storage_m3
            * (1.0 + column_pressure / geometry.effective_stiffness_pa);
        let rock =
            ((overpressure - column_pressure) * geometry.vent_conductance_kg_per_pa_s * seconds)
                .min((melt - remaining_melt_at_equilibrium).max(0.0))
                .min(0.10 * self.reserve_rock_kg);
        if rock <= 0.0 {
            return Ok(None);
        }

        let volatile = self.reserve_volatile_kg * (rock / self.reserve_rock_kg);
        // The exported rock is melt, so its specific energy includes its full latent heat.
        let exported_heat = rock * (SPECIFIC_HEAT * thermal.temperature_k + LATENT_HEAT);
        self.reserve_rock_kg -= rock;
        self.reserve_volatile_kg -= volatile;
        self.chamber_heat_j -= exported_heat;
        self.extruded.rock_kg += rock;
        self.extruded.volatile_kg += volatile;
        self.extruded.heat_j += exported_heat;
        Ok(Some(Eruption {
            rock_kg: rock,
            volatile_kg: volatile,
            heat_j: exported_heat,
        }))
    }
}

pub(crate) fn phase_for_heat(specific: f64) -> ThermalState {
    let temperature_k = if specific <= enthalpy(SOLIDUS_K) {
        specific / SPECIFIC_HEAT
    } else if specific >= enthalpy(LIQUIDUS_K) {
        (specific - LATENT_HEAT) / SPECIFIC_HEAT
    } else {
        let latent_slope = LATENT_HEAT / (LIQUIDUS_K - SOLIDUS_K);
        (specific + latent_slope * SOLIDUS_K) / (SPECIFIC_HEAT + latent_slope)
    };
    ThermalState {
        temperature_k,
        melt_fraction: melt_fraction(temperature_k),
    }
}

fn melt_fraction(temperature_k: f64) -> f64 {
    ((temperature_k - SOLIDUS_K) / (LIQUIDUS_K - SOLIDUS_K)).clamp(0.0, 1.0)
}

fn enthalpy(temperature_k: f64) -> f64 {
    SPECIFIC_HEAT * temperature_k + LATENT_HEAT * melt_fraction(temperature_k)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chamber(temperature_k: f64, storage: f64) -> Magma {
        let geometry = Geometry {
            depth_m: 1_500.0,
            gravity: 8.563,
            melt_storage_m3: storage,
            effective_stiffness_pa: 20.0e9,
            fracture_strength_pa: 10.0e6,
            vent_conductance_kg_per_pa_s: 0.00001,
            surrounding_temperature_k: 1_030.0,
            wall_conductance_w_per_k: 500_000.0,
        };
        Magma::new(geometry, 1.0e9, 8.0e5, temperature_k).unwrap()
    }

    #[test]
    fn a_cool_chamber_can_stay_quiet_indefinitely_under_constant_inputs() {
        let mut cold = chamber(1120.0, 110_000.0);
        for _ in 0..1000 {
            assert!(cold.step(3_600.0, 20.0e6).unwrap().is_none());
        }
        assert_eq!(cold.thermal_state().melt_fraction, 0.0);
        assert_eq!(cold.deposit_volume_m3(), 0.0);
    }

    #[test]
    fn molten_rock_needs_sufficient_pressure_and_an_open_path() {
        let mut unpressurized = chamber(1360.0, 390_000.0);
        assert!(unpressurized.thermal_state().melt_fraction > 0.5);
        assert!(unpressurized.step(3_600.0, 0.0).unwrap().is_none());
    }

    #[test]
    fn pressure_driven_extrusion_conserves_rock_volatiles_and_enthalpy() {
        let mut active = chamber(1_180.0, 110_000.0);
        let initial_heat = active.tracked_heat_j();
        let initial_rock = active.total_rock_kg();
        let initial_volatile = active.total_volatiles_kg();
        let mut events = 0;
        for _ in 0..220 {
            if let Some(eruption) = active.step(3_600.0, 600.0e6).unwrap() {
                assert!(eruption.rock_kg > 0.0 && eruption.volatile_kg > 0.0);
                events += 1;
            }
        }
        assert!(events > 0);
        assert!(active.deposit_volume_m3() > 0.0);
        assert!((active.total_rock_kg() / initial_rock - 1.0).abs() < 1e-12);
        assert!((active.total_volatiles_kg() / initial_volatile - 1.0).abs() < 1e-12);
        assert!(
            (active.tracked_heat_j() - initial_heat - active.external_heat_j()).abs()
                / initial_heat
                < 1e-12
        );
    }
}
