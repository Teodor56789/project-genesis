//! Reduced-gravity finite-volume flow on a closed, coarse watershed grid.

use crate::atmosphere::{Atmosphere, Gases};
use crate::heat::{AIR_CAPACITY, Heat, HeatColumn, UPPER_LAPSE_K, UpperCloud};
use crate::solar::LATITUDE_DEGREES;
use crate::world::{AIR, CELL_METRES, CellBudget, HEIGHT, MINUTES_PER_TICK, WIDTH, Water, gravity};

const STRIDE: usize = 8;
const COLS: usize = WIDTH / STRIDE;
const ROWS: usize = HEIGHT / STRIDE;
pub(crate) const COLUMNS: usize = COLS * ROWS;
const CELLS_PER_COLUMN: f64 = (STRIDE * STRIDE) as f64;
const SPACING: f64 = CELL_METRES * STRIDE as f64;
const LAYER_DEPTH: f64 = 400.0;
const REDUCED_GRAVITY: f64 = 0.1;
const THERMAL_HEAD_METRES: f64 = 50.0;
const REFERENCE_K: f64 = 290.0;
const DRAG_SECONDS: f64 = 7_200.0;
const ACCEPTED_STEP_LIMIT: usize = 256;
const MIN_DEPTH: f64 = 1.0;
// Four horizontal faces and the vertical face can all remove vapor in one tick.
const MAX_RETURN_FACE_FRACTION: f64 = 0.1;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AirCell {
    pub effective_depth_m: f64,
    pub east_momentum: f64,
    pub south_momentum: f64,
}

impl AirCell {
    pub fn velocity_m_s(self) -> [f64; 2] {
        [
            self.east_momentum / self.effective_depth_m,
            self.south_momentum / self.effective_depth_m,
        ]
    }

    pub(crate) fn valid(self) -> bool {
        let [east, south] = self.velocity_m_s();
        self.effective_depth_m.is_finite()
            && self.effective_depth_m >= MIN_DEPTH
            && self.effective_depth_m <= LAYER_DEPTH * COLUMNS as f64
            && east.is_finite()
            && south.is_finite()
            && east.abs() + south.abs() <= 100.0
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct AirMotion {
    pub(crate) columns: [AirCell; COLUMNS],
    pub(crate) transports_heat: bool,
    pub(crate) transports_dry_gases: bool,
    pub(crate) circulates_vapor: bool,
}

struct Transport {
    vapor: f64,
    heat_change: [f64; COLUMNS],
    gas_before: [Gases; COLUMNS],
    gas_after: [Gases; COLUMNS],
}

pub(crate) struct UpperFlow {
    fractions: [[f64; 2]; COLUMNS],
    upward: [f64; COLUMNS],
}

impl AirMotion {
    pub(crate) fn resting() -> Self {
        Self {
            columns: [AirCell {
                effective_depth_m: LAYER_DEPTH,
                east_momentum: 0.0,
                south_momentum: 0.0,
            }; COLUMNS],
            transports_heat: false,
            transports_dry_gases: false,
            circulates_vapor: false,
        }
    }

    pub fn at(&self, cell: usize) -> AirCell {
        self.columns[coarse(cell)]
    }

    pub fn transports_heat(&self) -> bool {
        self.transports_heat
    }

    pub fn transports_dry_gases(&self) -> bool {
        self.transports_dry_gases
    }

    pub fn circulates_vapor(&self) -> bool {
        self.circulates_vapor
    }

    pub(crate) fn upper_flow(&self) -> UpperFlow {
        let mut result = UpperFlow {
            fractions: [[0.0; 2]; COLUMNS],
            upward: [0.0; COLUMNS],
        };
        let displacement = MINUTES_PER_TICK as f64 * 60.0 / SPACING;
        for (i, column) in self.columns.iter().enumerate() {
            let velocity = column.velocity_m_s();
            for (axis, j) in upper_neighbors(i) {
                let wind = 0.5 * (velocity[axis] + self.columns[j].velocity_m_s()[axis]);
                let flow = (-wind * displacement)
                    .clamp(-MAX_RETURN_FACE_FRACTION, MAX_RETURN_FACE_FRACTION);
                // With no change in the prescribed upper volume, horizontal
                // outflow is balanced by upward flow through the bottom face.
                result.fractions[i][axis] = flow;
                result.upward[i] += flow;
                result.upward[j] -= flow;
            }
        }
        result
    }

    pub(crate) fn advance_with_heat<const RECORD: bool>(
        &mut self,
        heat: &mut Heat,
        water: &mut [[Water; 4]],
        atmosphere: Option<&mut Atmosphere>,
        budget: &mut [CellBudget],
    ) -> f64 {
        let temperatures = heat.columns.iter().map(|column| column.air_k);
        if !self.transports_heat {
            return self.advance::<RECORD>(temperatures, water, budget);
        }
        let transport = if self.transports_dry_gases {
            let atmosphere = atmosphere.expect("dry gas transport requires an atmosphere");
            let transport =
                self.advance_fields::<RECORD, 8>(temperatures, water, Some(atmosphere), budget);
            for (i, cell) in atmosphere.cells.iter_mut().enumerate() {
                let coarse = coarse(i);
                for (gas, stock) in cell.air.iter_mut().enumerate() {
                    let old = *stock;
                    *stock = remap_stock(
                        old,
                        transport.gas_before[coarse][gas],
                        transport.gas_after[coarse][gas],
                    );
                    if RECORD {
                        budget[i].routed_dry_gas_mol_m2[gas] += *stock - old;
                    }
                }
            }
            transport
        } else {
            self.advance_fields::<RECORD, 5>(temperatures, water, None, budget)
        };
        for (i, column) in heat.columns.iter_mut().enumerate() {
            let before = column.air_k;
            column.air_k += transport.heat_change[coarse(i)];
            if RECORD {
                budget[i].routed_sensible_heat_j_m2 += (column.air_k - before) * AIR_CAPACITY;
            }
        }
        transport.vapor
    }

    pub(crate) fn advance<const RECORD: bool>(
        &mut self,
        temperatures: impl Iterator<Item = f64>,
        water: &mut [[Water; 4]],
        budget: &mut [CellBudget],
    ) -> f64 {
        self.advance_fields::<RECORD, 4>(temperatures, water, None, budget)
            .vapor
    }

    fn advance_fields<const RECORD: bool, const N: usize>(
        &mut self,
        temperatures: impl Iterator<Item = f64>,
        water: &mut [[Water; 4]],
        atmosphere: Option<&Atmosphere>,
        budget: &mut [CellBudget],
    ) -> Transport {
        let mut sums = [0.0; COLUMNS];
        let mut potential = [0.0; COLUMNS];
        let mut sensible = [0.0; COLUMNS];
        let mut gas_before = [[0.0; 3]; COLUMNS];
        let thermal_scale = -gravity() * THERMAL_HEAD_METRES / (REFERENCE_K * CELLS_PER_COLUMN);
        for (cell, (temperature, stores)) in temperatures.zip(water.iter()).enumerate() {
            let i = coarse(cell);
            sums[i] += stores[AIR].depth;
            potential[i] += (temperature - REFERENCE_K) * thermal_scale;
            if N > 4 {
                sensible[i] += (temperature - REFERENCE_K) / CELLS_PER_COLUMN;
            }
            if let Some(air) = atmosphere {
                for (sum, moles) in gas_before[i].iter_mut().zip(air.cells[cell].air) {
                    *sum += moles;
                }
            }
        }
        let mut layer: [[f64; N]; COLUMNS] = std::array::from_fn(|i| {
            let air = self.columns[i];
            let mut state = [0.0; N];
            state[..4].copy_from_slice(&[
                air.effective_depth_m,
                air.east_momentum,
                air.south_momentum,
                sums[i] / CELLS_PER_COLUMN,
            ]);
            if N > 4 {
                state[4] = sensible[i];
            }
            if N > 5 {
                for gas in 0..3 {
                    state[5 + gas] = gas_before[i][gas] / CELLS_PER_COLUMN;
                }
            }
            state
        });
        let mut remaining = MINUTES_PER_TICK as f64 * 60.0;
        let mut transported = 0.0;
        for _ in 0..ACCEPTED_STEP_LIMIT {
            let dt = remaining.min(step_limit(&layer));
            let (next, moved) = substep(&layer, &potential, dt);
            layer = next;
            transported += moved;
            remaining -= dt;
            if remaining <= 0.0 {
                break;
            }
        }
        assert!(
            remaining <= 0.0,
            "bounded atmospheric interval exceeded its substep limit"
        );
        for (column, state) in self.columns.iter_mut().zip(layer) {
            *column = AirCell {
                effective_depth_m: state[0],
                east_momentum: state[1],
                south_momentum: state[2],
            };
        }
        // Preserve a tile's internal moisture pattern on loss and spread incoming vapor over its area.
        for (cell, stores) in water.iter_mut().enumerate() {
            let i = coarse(cell);
            let old = sums[i];
            let new = layer[i][3] * CELLS_PER_COLUMN;
            let before = stores[AIR].depth;
            stores[AIR].depth = remap_stock(before, old, new);
            if RECORD {
                budget[cell].routed[AIR].depth += stores[AIR].depth - before;
            }
        }
        let heat_change = if N > 4 {
            std::array::from_fn(|i| layer[i][4] - sensible[i])
        } else {
            [0.0; COLUMNS]
        };
        let gas_after = if N > 5 {
            std::array::from_fn(|i| std::array::from_fn(|gas| layer[i][5 + gas] * CELLS_PER_COLUMN))
        } else {
            [[0.0; 3]; COLUMNS]
        };
        Transport {
            vapor: transported * CELLS_PER_COLUMN,
            heat_change,
            gas_before,
            gas_after,
        }
    }
}

fn upper_neighbors(i: usize) -> impl Iterator<Item = (usize, usize)> {
    [
        (i % COLS + 1 < COLS).then_some(i + 1),
        (i / COLS + 1 < ROWS).then_some(i + COLS),
    ]
    .into_iter()
    .enumerate()
    .filter_map(|(axis, neighbor)| neighbor.map(|j| (axis, j)))
}

impl UpperFlow {
    fn route(&self, stock: &[f64; COLUMNS]) -> [f64; COLUMNS] {
        let mut routed = [0.0; COLUMNS];
        for i in 0..COLUMNS {
            for (axis, j) in upper_neighbors(i) {
                let flow = self.fractions[i][axis];
                let amount = flow * stock[if flow >= 0.0 { i } else { j }];
                routed[i] -= amount;
                routed[j] += amount;
            }
        }
        routed
    }

    pub(crate) fn return_vapor<const RECORD: bool>(
        &self,
        upper: &mut [f64],
        water: &mut [[Water; 4]],
        before: &[f64],
        budget: &mut [CellBudget],
    ) {
        let mut stock = [0.0; COLUMNS];
        for (i, &vapor) in before.iter().enumerate() {
            stock[coarse(i)] += vapor;
        }
        let routed = self.route(&stock);
        for (i, (upper, stores)) in upper.iter_mut().zip(water).enumerate() {
            let column = coarse(i);
            let old = stock[column];
            let horizontal = remap_stock(before[i], old, old + routed[column]) - before[i];
            let fraction = self.upward[column];
            let donor = if fraction >= 0.0 {
                stores[AIR].depth
            } else {
                before[i]
            };
            let vertical = fraction * donor;
            *upper += horizontal + vertical;
            stores[AIR].depth -= vertical;
            if RECORD {
                budget[i].upper_routed_m += horizontal;
                budget[i].upper_exchange_m += vertical;
                budget[i].wind_vertical_vapor_m += vertical;
            }
        }
    }

    pub(crate) fn return_clouds<const RECORD: bool>(
        &self,
        clouds: &mut [UpperCloud],
        lower: &mut [HeatColumn],
        budget: &mut [CellBudget],
    ) {
        let upper_reference = REFERENCE_K - UPPER_LAPSE_K;
        let mut liquid = [0.0; COLUMNS];
        let mut temperature = [0.0; COLUMNS];
        for (i, cloud) in clouds.iter().enumerate() {
            let column = coarse(i);
            liquid[column] += cloud.liquid_m;
            temperature[column] += cloud.temperature_k - upper_reference;
        }
        let liquid_routed = self.route(&liquid);
        let temperature_routed = self.route(&temperature);
        for (i, (cloud, air)) in clouds.iter_mut().zip(lower).enumerate() {
            let column = coarse(i);
            let old = cloud.liquid_m;
            cloud.liquid_m =
                remap_stock(old, liquid[column], liquid[column] + liquid_routed[column]);
            let fraction = self.upward[column];
            let donor = if fraction >= 0.0 {
                air.air_k - REFERENCE_K
            } else {
                cloud.temperature_k - upper_reference
            };
            let vertical = fraction * donor;
            cloud.temperature_k += temperature_routed[column] / CELLS_PER_COLUMN + vertical;
            air.air_k -= vertical;
            if RECORD {
                budget[i].cloud_routed_m += cloud.liquid_m - old;
            }
        }
    }
}

fn remap_stock(cell: f64, old: f64, new: f64) -> f64 {
    if new < old {
        cell * (new / old)
    } else {
        cell + (new - old) / CELLS_PER_COLUMN
    }
}

fn coarse(cell: usize) -> usize {
    (cell / WIDTH / STRIDE) * COLS + cell % WIDTH / STRIDE
}

fn step_limit<const N: usize>(layer: &[[f64; N]; COLUMNS]) -> f64 {
    let max_speed = layer
        .iter()
        .map(|q| (q[1].abs() + q[2].abs()) / q[0] + 2.0 * (REDUCED_GRAVITY * q[0]).sqrt())
        .fold(0.0, f64::max);
    0.7 * SPACING / max_speed
}

fn substep<const N: usize>(
    layer: &[[f64; N]; COLUMNS],
    potential: &[f64; COLUMNS],
    dt: f64,
) -> ([[f64; N]; COLUMNS], f64) {
    let mut next = *layer;
    let scale = dt / SPACING;
    let mut transported = 0.0;
    for (i, &cell) in layer.iter().enumerate() {
        let x = i % COLS;
        let y = i / COLS;
        for (axis, behind, ahead) in [
            (1, (x > 0).then(|| i - 1), (x + 1 < COLS).then_some(i + 1)),
            (
                2,
                (y > 0).then(|| i - COLS),
                (y + 1 < ROWS).then_some(i + COLS),
            ),
        ] {
            if behind.is_none() {
                let mut wall = cell;
                wall[axis] = -wall[axis];
                let flux = face(wall, cell, axis);
                apply(&mut next[i], flux, scale);
            }
            let potential_behind = behind.map_or(potential[i], |j| potential[j]);
            let potential_ahead = ahead.map_or(potential[i], |j| potential[j]);
            next[i][axis] -= cell[0] * (potential_ahead - potential_behind) * 0.5 * scale;
            if let Some(j) = ahead {
                let flux = face(cell, layer[j], axis);
                apply(&mut next[i], flux, -scale);
                apply(&mut next[j], flux, scale);
                transported += (flux[3] * scale).abs();
            } else {
                let mut wall = cell;
                wall[axis] = -wall[axis];
                apply(&mut next[i], face(cell, wall, axis), -scale);
            }
        }
    }
    let rotation = 2.0 * (std::f64::consts::TAU / 86_400.0) * LATITUDE_DEGREES.to_radians().sin();
    let (sin, cos) = (rotation * dt).sin_cos();
    let drag = (-dt / DRAG_SECONDS).exp();
    for cell in &mut next {
        let (east, south) = (cell[1], cell[2]);
        cell[1] = (cos * east - sin * south) * drag;
        cell[2] = (cos * south + sin * east) * drag;
    }
    (next, transported)
}

fn apply<const N: usize>(cell: &mut [f64; N], flux: [f64; N], scale: f64) {
    for (value, flux) in cell.iter_mut().zip(flux) {
        *value += scale * flux;
    }
}

fn face<const N: usize>(left: [f64; N], right: [f64; N], axis: usize) -> [f64; N] {
    let flux = |q: [f64; N]| {
        let speed = q[axis] / q[0];
        let mut values = q.map(|v| v * speed);
        values[axis] += 0.5 * REDUCED_GRAVITY * q[0] * q[0];
        (values, speed.abs() + (REDUCED_GRAVITY * q[0]).sqrt())
    };
    let (a, speed_a) = flux(left);
    let (b, speed_b) = flux(right);
    std::array::from_fn(|i| 0.5 * (a[i] + b[i] - speed_a.max(speed_b) * (right[i] - left[i])))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::atmosphere::FoundingAir;
    use crate::world::CELLS;

    #[test]
    fn lower_convergence_lifts_and_returns_vapor_across_the_same_face() {
        let mut air = AirMotion::resting();
        air.columns[0].east_momentum = LAYER_DEPTH * 30.0;
        let mut water = vec![[Water::default(); 4]; CELLS];
        let mut upper = vec![0.0; CELLS];
        for (i, stores) in water.iter_mut().enumerate() {
            if coarse(i) == 1 {
                stores[AIR].depth = 0.03125;
                upper[i] = 0.015625;
            }
        }
        let before = upper.clone();
        let inventory_before = 3.0;
        let mut budget = vec![CellBudget::default(); CELLS];
        let flow = air.upper_flow();
        flow.return_vapor::<true>(&mut upper, &mut water, &before, &mut budget);
        assert!(budget[0].upper_routed_m > 0.0);
        assert!(budget[STRIDE].upper_routed_m < 0.0);
        assert!(budget[STRIDE].wind_vertical_vapor_m > 0.0);
        assert_eq!(upper[2 * STRIDE], 0.0);
        assert_eq!(upper[2 * STRIDE - 1 + (HEIGHT - 1) * WIDTH], 0.0);
        let inventory_after =
            upper.iter().sum::<f64>() + water.iter().map(|w| w[AIR].depth).sum::<f64>();
        assert!((inventory_after - inventory_before).abs() < 1e-12);

        // Equal moisture in the two layers balances the horizontal and vertical
        // fluxes aloft. This also checks the vapor sign on the sinking side.
        let uniform = 0.015625;
        upper.fill(uniform);
        for stores in &mut water {
            stores[AIR].depth = uniform;
        }
        let before = upper.clone();
        budget.fill(CellBudget::default());
        flow.return_vapor::<true>(&mut upper, &mut water, &before, &mut budget);
        assert!(budget[0].wind_vertical_vapor_m < 0.0);
        assert!(water[0][AIR].depth > uniform);
        assert!(water[STRIDE][AIR].depth < uniform);
        assert!(upper.iter().all(|vapor| (vapor - uniform).abs() < 1e-12));
    }

    #[test]
    fn a_warm_patch_shares_sensible_heat_without_creating_energy() {
        let world = crate::world::World::new(42, false);
        let mut water = world.water().to_vec();
        let mut heat = Heat::found(world.terrain(), &water, false, false, 0);
        for (cell, column) in heat.columns.iter_mut().enumerate() {
            column.air_k = if coarse(cell) == 0 {
                302.0
            } else {
                REFERENCE_K
            };
        }
        let original_energy = heat.inventory(&water);
        let mut air = AirMotion::resting();
        air.transports_heat = true;
        let mut budget = vec![CellBudget::default(); CELLS];
        air.advance_with_heat::<true>(&mut heat, &mut water, None, &mut budget);
        assert!(heat.columns[0].air_k < 302.0);
        assert!(heat.columns[STRIDE].air_k > REFERENCE_K);
        assert_eq!(heat.external_j_m2, 0.0);
        assert!((heat.inventory(&water) - original_energy).abs() < 0.01);
        assert!(
            budget
                .iter()
                .map(|cell| cell.routed_sensible_heat_j_m2)
                .sum::<f64>()
                .abs()
                < 0.01
        );
    }

    #[test]
    fn wind_transports_each_dry_gas_without_changing_its_inventory() {
        let world = crate::world::World::new(42, false);
        let mut water = world.water().to_vec();
        let mut heat = Heat::found(world.terrain(), &water, false, false, 0);
        let mut atmosphere = Atmosphere::found(&water, gravity(), FoundingAir::default());
        for cell in &mut atmosphere.cells {
            cell.air = [0.0; 3];
        }
        for (species, stock) in [100.0, 50.0, 20.0].into_iter().enumerate() {
            atmosphere.cells[species * STRIDE].air[species] = stock;
        }
        let inventory = atmosphere.air_inventory();
        let dissolved: Vec<_> = atmosphere.cells.iter().map(|cell| cell.dissolved).collect();
        let mut air = AirMotion::resting();
        air.transports_heat = true;
        air.transports_dry_gases = true;
        let mut budget = vec![CellBudget::default(); CELLS];
        air.advance_with_heat::<true>(&mut heat, &mut water, Some(&mut atmosphere), &mut budget);
        for (species, before) in inventory.into_iter().enumerate() {
            let after = atmosphere.air_inventory()[species];
            assert!((before - after).abs() < 1e-10);
            assert!(atmosphere.cells[species * STRIDE].air[species] < before);
            let net = budget
                .iter()
                .map(|cell| cell.routed_dry_gas_mol_m2[species])
                .sum::<f64>();
            assert!(net.abs() < 1e-10);
        }
        for (cell, original) in atmosphere.cells.iter().zip(dissolved) {
            assert_eq!(cell.dissolved, original);
            assert!(cell.air.iter().all(|stock| *stock >= 0.0));
        }
    }

    #[test]
    fn uniform_air_remains_at_rest_against_closed_walls() {
        let mut air = AirMotion::resting();
        let mut water = vec![[Water::default(); 4]; CELLS];
        for stores in &mut water {
            stores[AIR].depth = 0.015625;
        }
        for _ in 0..4 {
            assert_eq!(
                air.advance::<false>(std::iter::repeat_n(290.0, CELLS), &mut water, &mut []),
                0.0
            );
        }
        assert_eq!(air, AirMotion::resting());
        assert!(water.iter().all(|stores| stores[AIR].depth == 0.015625));
    }

    #[test]
    fn thermal_pressure_moves_moisture_and_balances_the_closed_grid() {
        let temperatures = (0..CELLS).map(|cell| if coarse(cell) == 1 { 295.0 } else { 290.0 });
        let mut water = vec![[Water::default(); 4]; CELLS];
        water[0][AIR].depth = 0.020;
        let mut budget = vec![CellBudget::default(); CELLS];
        let mut air = AirMotion::resting();
        let moved = air.advance::<true>(temperatures, &mut water, &mut budget);
        assert!(moved > 0.0 && water[STRIDE][AIR].depth > 0.0);
        assert!(air.columns.iter().any(|cell| cell.east_momentum != 0.0));
        assert!(air.columns.iter().all(|cell| cell.valid()));
        assert!(
            (air.columns
                .iter()
                .map(|cell| cell.effective_depth_m)
                .sum::<f64>()
                - LAYER_DEPTH * COLUMNS as f64)
                .abs()
                < 1e-9
        );
        assert!((water.iter().map(|stores| stores[AIR].depth).sum::<f64>() - 0.020).abs() < 1e-12);
        assert!(
            budget
                .iter()
                .map(|cell| cell.routed[AIR].depth)
                .sum::<f64>()
                .abs()
                < 1e-12
        );
    }
}
