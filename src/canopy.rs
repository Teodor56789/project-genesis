//! Aggregate rooted producers. Organic carbon is stored as CH₂O equivalents.

pub(crate) const NUTRIENT_KG_PER_MOL: f64 = 0.0003;
pub(crate) const WATER_DEPTH_PER_MOL: f64 = 0.018_015_28 / 1_000.0;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Canopy {
    pub live_moles_m2: f64,
    pub litter_moles_m2: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct CanopyField {
    pub(crate) cells: Vec<Canopy>,
    pub(crate) initial_organic: f64,
    pub(crate) dispersal: bool,
    pub(crate) soil_root_uptake: bool,
}

impl CanopyField {
    pub(crate) fn found(cells: Vec<Canopy>) -> Self {
        let initial_organic = cells.iter().map(|cell| cell.organic_moles_m2()).sum();
        Self {
            cells,
            initial_organic,
            dispersal: false,
            soil_root_uptake: false,
        }
    }

    pub fn cells(&self) -> &[Canopy] {
        &self.cells
    }

    pub fn has_dispersal(&self) -> bool {
        self.dispersal
    }

    pub fn has_soil_root_uptake(&self) -> bool {
        self.soil_root_uptake
    }

    pub(crate) fn disperse(
        &mut self,
        neighbors: &[[Option<usize>; 4]],
        habitat: impl Iterator<Item = f64>,
    ) {
        let receptivity: Vec<_> = self
            .cells
            .iter()
            .zip(habitat)
            .map(|(cover, suitable)| (suitable - 0.25).max(0.0) / 0.75 * (1.0 - cover.cover()))
            .collect();
        let mut transfers = vec![0.0; self.cells.len()];
        for (from, cell) in self.cells.iter().enumerate() {
            if cell.live_moles_m2 < 0.15 {
                continue;
            }
            for to in neighbors[from].into_iter().flatten() {
                let parcel = cell.live_moles_m2 * 0.001 * receptivity[to];
                transfers[from] -= parcel;
                transfers[to] += parcel;
            }
        }
        for (cell, net) in self.cells.iter_mut().zip(transfers) {
            cell.live_moles_m2 += net;
        }
    }

    pub fn organic_inventory(&self) -> f64 {
        self.cells.iter().map(|cell| cell.organic_moles_m2()).sum()
    }

    pub fn net_organic(&self) -> f64 {
        self.organic_inventory() - self.initial_organic
    }
}

#[derive(Clone, Copy)]
pub(crate) struct Conditions {
    pub daylight: f64,
    pub water_moles_m2: f64,
    pub humidity_deficit_moles_m2: f64,
    pub oxygen_moles_m2: f64,
    pub co2_moles_m2: f64,
    pub mineral_kg_m2: f64,
    pub salinity_kg_m3: f64,
    pub flooded_fraction: f64,
}

#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Transfers {
    pub fixed_moles_m2: f64,
    pub oxidized_moles_m2: f64,
    pub transpired_moles_m2: f64,
}

impl Canopy {
    pub fn cover(self) -> f64 {
        -(-self.live_moles_m2 / 12.0).exp_m1()
    }

    pub fn organic_moles_m2(self) -> f64 {
        self.live_moles_m2 + self.litter_moles_m2
    }

    pub(crate) fn advance_day(&mut self, local: Conditions) -> Transfers {
        let cover = self.cover();
        let moisture = (local.water_moles_m2 / 250.0).min(1.0);
        let habitat = rooted_habitat(
            local.water_moles_m2,
            local.salinity_kg_m3,
            local.flooded_fraction,
        );
        let fixed = (self.live_moles_m2 * 0.23 * local.daylight * habitat * (1.0 - cover))
            .min(local.co2_moles_m2)
            .min(local.water_moles_m2)
            .min(local.mineral_kg_m2 / NUTRIENT_KG_PER_MOL);
        let transpired = (60.0 * cover * local.daylight * habitat)
            .min(local.humidity_deficit_moles_m2)
            .min((local.water_moles_m2 - fixed).max(0.0));
        let died = self.live_moles_m2 * (0.002 + 0.040 * (1.0 - habitat));
        let oxidized =
            (0.02 * moisture * (self.litter_moles_m2 + died)).min(local.oxygen_moles_m2 + fixed);
        self.live_moles_m2 += fixed - died;
        self.litter_moles_m2 += died - oxidized;
        Transfers {
            fixed_moles_m2: fixed,
            oxidized_moles_m2: oxidized,
            transpired_moles_m2: transpired,
        }
    }
}

pub(crate) fn rooted_habitat(
    water_moles_m2: f64,
    salinity_kg_m3: f64,
    flooded_fraction: f64,
) -> f64 {
    let moisture = (water_moles_m2 / 250.0).min(1.0);
    let salt_tolerance = 1.0 / (1.0 + (salinity_kg_m3 / 3.0).powi(2));
    moisture * salt_tolerance * (1.0 - flooded_fraction)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_dispersal_conserves_biomass_and_skips_unsuitable_ground() {
        let mut cells = vec![Canopy::default(); 4];
        cells[0].live_moles_m2 = 10.0;
        let mut field = CanopyField::found(cells);
        let neighbors = [
            [Some(1), Some(2), None, None],
            [Some(0), Some(3), None, None],
            [Some(0), None, None, None],
            [Some(1), None, None, None],
        ];
        field.disperse(&neighbors, [1.0, 1.0, 0.0, 1.0].into_iter());
        assert_eq!(field.cells[1].live_moles_m2, 0.01);
        assert_eq!(field.cells[2].live_moles_m2, 0.0);
        assert_eq!(field.cells[3].live_moles_m2, 0.0);
        assert!((field.organic_inventory() - 10.0).abs() < 1e-12);
    }

    #[test]
    fn wet_and_dry_cells_diverge_with_equal_initial_biomass() {
        let mut wet = Canopy {
            live_moles_m2: 0.25,
            litter_moles_m2: 0.1,
        };
        let mut dry = wet;
        let wet_day = Conditions {
            daylight: 0.32,
            water_moles_m2: 300.0,
            humidity_deficit_moles_m2: 40.0,
            oxygen_moles_m2: 90_000.0,
            co2_moles_m2: 200.0,
            mineral_kg_m2: 0.025,
            salinity_kg_m3: 0.05,
            flooded_fraction: 0.0,
        };
        for _ in 0..180 {
            let before = wet.organic_moles_m2();
            let flux = wet.advance_day(wet_day);
            let net = wet.organic_moles_m2() - before;
            assert!((net - (flux.fixed_moles_m2 - flux.oxidized_moles_m2)).abs() < 1e-12);
            assert!(flux.transpired_moles_m2 <= wet_day.humidity_deficit_moles_m2);
            dry.advance_day(Conditions {
                water_moles_m2: 0.0,
                ..wet_day
            });
        }
        assert!(wet.cover() > 0.6);
        assert!(dry.cover() < 0.001);
    }
}
