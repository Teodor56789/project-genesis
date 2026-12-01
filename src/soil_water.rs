//! A shallow unsaturated store with finite drainage into the aquifer.
use crate::atmosphere::Gases;
use crate::karst::Solutes;
use crate::world::{CELLS, GROUND, SURFACE, Tile, Water};

const SOIL_THICKNESS_M: f64 = 0.6;
const DRAINABLE_POROSITY: f64 = 0.12;
const SATURATED_DRAINAGE_M_PER_TICK: f64 = 0.0015;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct SoilCell {
    pub(crate) water: Water,
    pub(crate) gases: Gases,
    pub(crate) minerals: Solutes,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SoilWater {
    pub(crate) cells: Vec<SoilCell>,
}

impl SoilWater {
    pub(crate) fn found() -> Self {
        Self {
            cells: vec![SoilCell::default(); CELLS],
        }
    }

    pub fn water(&self, cell: usize) -> Water {
        self.cells[cell].water
    }

    pub fn inventory(&self) -> Water {
        let mut total = Water::default();
        for cell in &self.cells {
            total.add(cell.water);
        }
        total
    }

    pub(crate) fn gas_inventory(&self) -> Gases {
        self.species_inventory(|cell| cell.gases)
    }

    pub(crate) fn mineral_inventory(&self) -> Solutes {
        self.species_inventory(|cell| cell.minerals)
    }

    fn species_inventory(&self, read: fn(&SoilCell) -> [f64; 3]) -> [f64; 3] {
        let mut total = [0.0; 3];
        for cell in &self.cells {
            for (sum, amount) in total.iter_mut().zip(read(cell)) {
                *sum += amount;
            }
        }
        total
    }
}

#[derive(Default)]
pub(crate) struct SoilExchange {
    pub(crate) recharge: Water,
    pub(crate) overflow: Water,
}

impl SoilCell {
    pub(crate) fn valid_water(water: Water) -> bool {
        water.depth <= SOIL_THICKNESS_M * DRAINABLE_POROSITY + 1e-12
            && (water.depth > 0.0 || water == Water::default())
    }

    pub(crate) fn capacity(tile: Tile, ground: Water) -> f64 {
        (tile.bed - tile.ground_head(ground.depth)).clamp(0.0, SOIL_THICKNESS_M)
            * DRAINABLE_POROSITY
    }

    /// Only soil water carried into this tick can reach the water table.
    pub(crate) fn drain(
        &mut self,
        tile: Tile,
        layers: &mut [Water; 4],
        mut gases: Option<&mut [Gases; 4]>,
        mut minerals: Option<&mut [Solutes; 4]>,
    ) -> SoilExchange {
        if self.water.depth <= 0.0 {
            return SoilExchange::default();
        }
        let capacity = Self::capacity(tile, layers[GROUND]);
        let saturation = if capacity > 0.0 {
            (self.water.depth / capacity).min(1.0)
        } else {
            1.0
        };
        let slow = SATURATED_DRAINAGE_M_PER_TICK
            * tile.horizontal_conductivity_ratio()
            * saturation.powi(3);
        let displaced = (self.water.depth - capacity).max(0.0);
        let headroom = (tile.storage_for_ground_head(tile.bed) - layers[GROUND].depth).max(0.0);
        let recharge = self.release(
            slow.max(displaced).min(headroom),
            &mut layers[GROUND],
            gases.as_mut().map(|layers| &mut layers[GROUND]),
            minerals.as_mut().map(|layers| &mut layers[GROUND]),
        );
        // A rising water table shrinks unsaturated storage. Excess water left
        // after recharge returns locally to the surface.
        let excess = (self.water.depth - Self::capacity(tile, layers[GROUND])).max(0.0);
        let overflow = self.release(
            excess,
            &mut layers[SURFACE],
            gases.as_mut().map(|layers| &mut layers[SURFACE]),
            minerals.as_mut().map(|layers| &mut layers[SURFACE]),
        );
        SoilExchange { recharge, overflow }
    }

    pub(crate) fn capture(
        &mut self,
        request: f64,
        available: f64,
        surface: &mut Water,
        gases: Option<&mut Gases>,
        minerals: Option<&mut Solutes>,
    ) -> Water {
        let depth = request.min((available - self.water.depth).max(0.0));
        if depth <= 0.0 {
            return Water::default();
        }
        let share = depth / surface.depth;
        let parcel = surface.parcel(depth);
        surface.remove(parcel);
        self.water.add(parcel);
        if let Some(gases) = gases {
            move_species(gases, &mut self.gases, share);
        }
        if let Some(minerals) = minerals {
            move_species(minerals, &mut self.minerals, share);
        }
        parcel
    }

    fn release(
        &mut self,
        request: f64,
        target: &mut Water,
        gases: Option<&mut Gases>,
        minerals: Option<&mut Solutes>,
    ) -> Water {
        let depth = request.min(self.water.depth);
        if depth <= 0.0 {
            return Water::default();
        }
        let share = depth / self.water.depth;
        let parcel = self.water.parcel(depth);
        self.water.remove(parcel);
        target.add(parcel);
        if let Some(gases) = gases {
            move_species(&mut self.gases, gases, share);
        }
        if let Some(minerals) = minerals {
            move_species(&mut self.minerals, minerals, share);
        }
        parcel
    }
}

fn move_species(source: &mut [f64; 3], target: &mut [f64; 3], share: f64) {
    for (stock, received) in source.iter_mut().zip(target) {
        let moved = *stock * share;
        *stock -= moved;
        *received += moved;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::world::World;

    #[test]
    fn a_saturated_aquifer_displaces_stored_water_and_its_solutes() {
        let world = World::new(0, false);
        let tile = world.terrain()[0];
        let mut layers = [Water::default(); 4];
        let mut gases = [[0.0; 3]; 4];
        let mut minerals = [[0.0; 3]; 4];
        let mut soil = SoilCell {
            water: Water {
                depth: 0.01,
                salt: 0.02,
                nutrient: 0.003,
            },
            gases: [0.2, 0.01, 0.04],
            minerals: [0.1, 0.04, -0.02],
        };
        let before = soil;
        layers[GROUND].depth = tile.storage_for_ground_head(tile.bed + 0.1);
        let change = soil.drain(tile, &mut layers, Some(&mut gases), Some(&mut minerals));
        assert_eq!(change.recharge, Water::default());
        assert_eq!(change.overflow, before.water);
        assert_eq!(soil, SoilCell::default());
        assert_eq!(layers[SURFACE], before.water);
        assert_eq!(gases[SURFACE], before.gases);
        assert_eq!(minerals[SURFACE], before.minerals);
    }
}
