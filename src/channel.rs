//! Controlled surface hydraulics for reaches of equal-area cells.
//!
//! Storage uses the same water-equivalent metres as the world ledger. A
//! channel can occupy only part of a cell while retaining all its water.

use crate::world::{CELL_METRES, Water};

#[derive(Clone, Copy, Debug)]
pub struct Section {
    bed_m: f64,
    channel_fraction: f64,
    bankfull_depth_m: f64,
}

impl Section {
    /// Represents a flat channel bottom with a flat floodplain at bankfull stage.
    pub fn new(bed_m: f64, channel_width_m: f64, bankfull_depth_m: f64) -> Option<Self> {
        let channel_fraction = channel_width_m / CELL_METRES;
        if !bed_m.is_finite()
            || !(channel_fraction > 0.0 && channel_width_m <= CELL_METRES)
            || !bankfull_depth_m.is_finite()
            || bankfull_depth_m < 0.0
        {
            return None;
        }
        Some(Self {
            bed_m,
            channel_fraction,
            bankfull_depth_m,
        })
    }

    pub fn stage_m(self, storage_m: f64) -> f64 {
        self.bed_m + self.depth_m(storage_m)
    }

    pub fn depth_m(self, storage_m: f64) -> f64 {
        let below_bank = self.channel_fraction * self.bankfull_depth_m;
        storage_m.min(below_bank) / self.channel_fraction + (storage_m - below_bank).max(0.0)
    }

    pub fn footprint_fraction(self, storage_m: f64) -> f64 {
        if storage_m <= self.channel_fraction * self.bankfull_depth_m {
            self.channel_fraction
        } else {
            1.0
        }
    }

    pub fn storage_m(self, stage_m: f64) -> f64 {
        let depth = (stage_m - self.bed_m).max(0.0);
        self.channel_fraction * depth.min(self.bankfull_depth_m)
            + (depth - self.bankfull_depth_m).max(0.0)
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Face {
    sill_m: f64,
    width_m: f64,
    distance_m: f64,
    manning_n: f64,
}

impl Face {
    /// Defines a rectangular opening with its own sill and roughness.
    pub fn new(sill_m: f64, width_m: f64, distance_m: f64, manning_n: f64) -> Option<Self> {
        if !sill_m.is_finite()
            || !(width_m > 0.0 && width_m <= CELL_METRES)
            || !distance_m.is_finite()
            || distance_m <= 0.0
            || !manning_n.is_finite()
            || manning_n <= 0.0
        {
            return None;
        }
        Some(Self {
            sill_m,
            width_m,
            distance_m,
            manning_n,
        })
    }

    /// Advances a single face and returns signed transfer in water-equivalent
    /// metres. A positive transfer goes from cell 0 to cell 1.
    pub fn exchange(self, sections: [Section; 2], water: &mut [Water; 2], seconds: f64) -> f64 {
        let transfer = self.request(sections, water.map(|store| store.depth), seconds);
        if transfer != 0.0 {
            let from = usize::from(transfer < 0.0);
            let parcel = water[from].parcel(transfer.abs());
            water[from].remove(parcel);
            water[1 - from].add(parcel);
        }
        transfer
    }

    fn sill(self, sections: [Section; 2]) -> f64 {
        self.sill_m.max(sections[0].bed_m).max(sections[1].bed_m)
    }

    pub(crate) fn request(self, sections: [Section; 2], storage: [f64; 2], seconds: f64) -> f64 {
        let stages = [
            sections[0].stage_m(storage[0]),
            sections[1].stage_m(storage[1]),
        ];
        if stages[0] == stages[1] || !seconds.is_finite() || seconds <= 0.0 {
            return 0.0;
        }
        let from = usize::from(stages[1] > stages[0]);
        let to = 1 - from;
        let sill = self.sill(sections);
        let opening_depth = stages[from] - sill;
        // A rounding error at the crest must not keep a high outlet active.
        let head_precision = 4.0 * f64::EPSILON * stages[from].abs().max(sill.abs()).max(1.0);
        if opening_depth <= head_precision {
            return 0.0;
        }
        let area = self.width_m * opening_depth;
        let radius = area / (self.width_m + 2.0 * opening_depth);
        let gradient = (stages[from] - stages[to]) / self.distance_m;
        let discharge_m3_s = area * radius.powf(2.0 / 3.0) * gradient.sqrt() / self.manning_n;
        let available = storage[from] - sections[from].storage_m(sill);
        let transfer = drawdown_limit(
            sections[from],
            sections[to],
            [storage[from], storage[to]],
            (discharge_m3_s * seconds / CELL_METRES.powi(2))
                .min(available)
                .max(0.0),
            1.0,
        );
        if from == 0 { transfer } else { -transfer }
    }
}

fn drawdown_limit(
    donor: Section,
    receiver: Section,
    storage: [f64; 2],
    maximum: f64,
    fraction: f64,
) -> f64 {
    let head_difference = |withdrawal: f64| {
        donor.stage_m(storage[0] - withdrawal)
            - receiver.stage_m(storage[1] + fraction * withdrawal)
    };
    if head_difference(maximum) >= 0.0 {
        return maximum;
    }
    // The head difference decreases monotonically with the withdrawal.
    let mut low = 0.0;
    let mut high = maximum;
    for _ in 0..52 {
        let middle = low + (high - low) * 0.5;
        if head_difference(middle) < 0.0 {
            high = middle;
        } else {
            low = middle;
        }
    }
    low
}

/// A closed set of connected cells with reusable work buffers.
pub struct Reach {
    sections: Vec<Section>,
    faces: Vec<([usize; 2], Face)>,
    transfers: Vec<f64>,
    demand: Vec<f64>,
    supply: Vec<f64>,
    incoming: Vec<Water>,
    receiving_scale: Vec<f64>,
}

impl Reach {
    /// Face endpoints are cell indices. Each unordered pair may occur once.
    pub fn new(sections: Vec<Section>, mut faces: Vec<([usize; 2], Face)>) -> Option<Self> {
        let cells = sections.len();
        for (endpoints, _) in &mut faces {
            endpoints.sort_unstable();
            if endpoints[1] >= cells || endpoints[0] == endpoints[1] {
                return None;
            }
        }
        faces.sort_unstable_by_key(|&(endpoints, _)| endpoints);
        if faces.windows(2).any(|pair| pair[0].0 == pair[1].0) {
            return None;
        }
        Some(Self {
            transfers: vec![0.0; faces.len()],
            demand: vec![0.0; cells],
            supply: vec![0.0; cells],
            incoming: vec![Water::default(); cells],
            receiving_scale: vec![0.0; cells],
            sections,
            faces,
        })
    }

    /// Faces are ordered by their ascending pairs of cell indices.
    pub fn faces(&self) -> &[([usize; 2], Face)] {
        &self.faces
    }

    pub(crate) fn sections_mut(&mut self) -> &mut [Section] {
        &mut self.sections
    }

    /// Returns the signed water-equivalent metres moved at each face. Positive
    /// values flow from the lower cell index to the higher one. All requests
    /// use starting levels. Donors share available water and receivers share
    /// headroom. New water enters only after outgoing water has been removed.
    pub fn step(&mut self, water: &mut [Water], seconds: f64) -> Option<&[f64]> {
        self.plan(water, seconds, 1.0)?;
        self.incoming.fill(Water::default());
        for (&(cells, _), transfer) in self.faces.iter().zip(&mut self.transfers) {
            if *transfer != 0.0 {
                let reverse = *transfer < 0.0;
                let from = cells[usize::from(reverse)];
                let to = cells[usize::from(!reverse)];
                let depth = transfer.abs().min(water[from].depth);
                if depth > 0.0 {
                    let parcel = water[from].parcel(depth);
                    water[from].remove(parcel);
                    self.incoming[to].add(parcel);
                }
                *transfer = depth.copysign(*transfer);
            }
        }
        for (store, incoming) in water.iter_mut().zip(self.incoming.iter().copied()) {
            store.add(incoming);
        }
        Some(&self.transfers)
    }

    /// Plans transfers without moving material. A caller can apply these volumes
    /// alongside its own solute and sediment routing using the same starting state.
    pub(crate) fn plan(
        &mut self,
        water: &[Water],
        seconds: f64,
        donor_share: f64,
    ) -> Option<&[f64]> {
        if water.len() != self.sections.len() {
            return None;
        }
        self.demand.fill(0.0);
        for (limit, store) in self.supply.iter_mut().zip(water.iter()) {
            *limit = store.depth;
        }
        for (&(cells, face), transfer) in self.faces.iter().zip(&mut self.transfers) {
            let sections = cells.map(|i| self.sections[i]);
            let request = face.request(sections, cells.map(|i| water[i].depth), seconds);
            let donor = cells[usize::from(request < 0.0)];
            *transfer = request
                .abs()
                .min(water[donor].depth * donor_share)
                .copysign(request);
            if *transfer != 0.0 {
                let from = cells[usize::from(*transfer < 0.0)];
                self.demand[from] += transfer.abs();
                let retained = self.sections[from].storage_m(face.sill(sections));
                self.supply[from] = self.supply[from].min((water[from].depth - retained).max(0.0));
            }
        }
        for (available, &demand) in self.supply.iter_mut().zip(&self.demand) {
            *available = available.min(demand);
        }
        for (&(cells, _), &transfer) in self.faces.iter().zip(&self.transfers) {
            if transfer != 0.0 {
                let from = cells[usize::from(transfer < 0.0)];
                let to = cells[usize::from(transfer > 0.0)];
                self.supply[from] = drawdown_limit(
                    self.sections[from],
                    self.sections[to],
                    [water[from].depth, water[to].depth],
                    self.supply[from],
                    transfer.abs() / self.demand[from],
                );
            }
        }
        self.incoming.fill(Water::default());
        self.receiving_scale.fill(f64::INFINITY);
        for (&(cells, _), &transfer) in self.faces.iter().zip(&self.transfers) {
            if transfer == 0.0 {
                continue;
            }
            let from = cells[usize::from(transfer < 0.0)];
            let to = cells[usize::from(transfer > 0.0)];
            if self.supply[from] > 0.0 {
                let donor_stage =
                    self.sections[from].stage_m(water[from].depth - self.supply[from]);
                let headroom = self.sections[to].storage_m(donor_stage) - water[to].depth;
                self.receiving_scale[to] = self.receiving_scale[to].min(headroom.max(0.0));
                self.incoming[to].depth += transfer.abs() / self.demand[from] * self.supply[from];
            }
        }
        for (scale, incoming) in self.receiving_scale.iter_mut().zip(&self.incoming) {
            // Full proposed withdrawals give a conservative lower bound on
            // each donor's remaining stage, even at a confluence.
            *scale = if incoming.depth > *scale {
                *scale / incoming.depth
            } else {
                1.0
            };
        }
        for (&(cells, _), transfer) in self.faces.iter().zip(&mut self.transfers) {
            if *transfer != 0.0 {
                let reverse = *transfer < 0.0;
                let from = cells[usize::from(reverse)];
                let to = cells[usize::from(!reverse)];
                *transfer =
                    *transfer / self.demand[from] * self.supply[from] * self.receiving_scale[to];
            }
        }
        Some(&self.transfers)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn channel_and_floodplain_share_a_continuous_volume_curve() {
        let flat = Section::new(10.0, 100.0, 0.5).unwrap();
        let inset = Section::new(10.0, 10.0, 0.5).unwrap();
        assert!((flat.stage_m(0.005) - 10.005).abs() < 1e-12);
        assert!((inset.stage_m(0.005) - 10.05).abs() < 1e-12);
        for storage in [0.0, 0.025, 0.05, 0.075, 1.0] {
            assert!((inset.storage_m(inset.stage_m(storage)) - storage).abs() < 1e-12);
        }
        assert_eq!(inset.stage_m(0.05), 10.5);
        assert_eq!(inset.stage_m(0.30), 10.75);
    }

    #[test]
    fn face_respects_a_sill_and_releases_after_overtopping() {
        let section = Section::new(0.0, 10.0, 0.5).unwrap();
        let face = Face::new(0.25, 10.0, 100.0, 0.035).unwrap();
        let mut water = [
            Water {
                depth: 0.02,
                ..Water::default()
            },
            Water::default(),
        ];
        assert_eq!(face.exchange([section; 2], &mut water, 900.0), 0.0);
        water[0].depth = 0.03;
        assert!(face.exchange([section; 2], &mut water, 1e6) > 0.0);
        assert!((water[0].depth - 0.025).abs() < 1e-12);
        assert!((water[1].depth - 0.005).abs() < 1e-12);
    }

    #[test]
    fn face_conserves_solutes_and_a_long_step_keeps_the_head_order() {
        let sections = [
            Section::new(0.0, 10.0, 0.5).unwrap(),
            Section::new(0.0, 20.0, 0.5).unwrap(),
        ];
        let face = Face::new(0.0, 10.0, 100.0, 0.035).unwrap();
        let mut water = [
            Water::default(),
            Water {
                depth: 0.06,
                salt: 0.60,
                nutrient: 0.003,
            },
        ];
        assert!(face.exchange(sections, &mut water, 1e6) < 0.0);
        let stage0 = sections[0].stage_m(water[0].depth);
        let stage1 = sections[1].stage_m(water[1].depth);
        assert!((stage0 - 0.2).abs() < 1e-12);
        assert!(stage1 >= stage0 && stage1 - stage0 < 1e-12);
        assert!((water[0].depth + water[1].depth - 0.06).abs() < 1e-12);
        assert!((water[0].salt + water[1].salt - 0.60).abs() < 1e-12);
        assert!((water[0].nutrient + water[1].nutrient - 0.003).abs() < 1e-12);
        assert!((water[0].salinity() - 10.0).abs() < 1e-12);
    }

    #[test]
    fn shallower_flow_converges_when_the_step_is_halved() {
        let section = Section::new(0.0, 10.0, 0.5).unwrap();
        let face = Face::new(0.0, 10.0, 100.0, 0.035).unwrap();
        let received = |steps: u32| {
            let mut water = [
                Water {
                    depth: 0.001,
                    ..Water::default()
                },
                Water::default(),
            ];
            for _ in 0..steps {
                assert!(face.exchange([section; 2], &mut water, 3600.0 / f64::from(steps)) > 0.0);
            }
            assert!((water[0].depth + water[1].depth - 0.001).abs() < 1e-12);
            water[1].depth * CELL_METRES.powi(2)
        };
        let [coarse, fine, finer] = [4, 8, 16].map(received);
        assert!((coarse - 3.15).abs() < 0.01);
        assert!((finer - 2.96).abs() < 0.01);
        assert!((finer - fine).abs() < (fine - coarse).abs() * 0.5);
    }

    #[test]
    fn four_branches_share_one_inventory_in_either_face_order() {
        let section = Section::new(0.0, 10.0, 0.5).unwrap();
        let face = Face::new(0.0, 10.0, 100.0, 0.035).unwrap();
        let mut water = [Water::default(); 5];
        water[0] = Water {
            depth: 0.04,
            salt: 0.4,
            nutrient: 0.004,
        };
        let mut reversed = water;
        let faces: Vec<_> = (1..5).map(|i| ([0, i], face)).collect();
        let reversed_faces = (1..5).rev().map(|i| ([i, 0], face)).collect();
        let mut reach = Reach::new(vec![section; 5], faces).unwrap();
        let mut reversed_reach = Reach::new(vec![section; 5], reversed_faces).unwrap();
        let transfers = reach.step(&mut water, 1e6).unwrap();
        assert_eq!(transfers, reversed_reach.step(&mut reversed, 1e6).unwrap());
        assert_eq!(water, reversed);
        for &store in &water {
            assert!((store.depth - 0.008).abs() < 1e-12);
            assert!((store.salt - 0.08).abs() < 1e-12);
            assert!((store.nutrient - 0.0008).abs() < 1e-12);
        }
    }

    #[test]
    fn active_high_sill_limits_shared_drawdown_for_one_step() {
        let section = Section::new(0.0, 10.0, 0.5).unwrap();
        let low = Face::new(0.0, 10.0, 100.0, 0.035).unwrap();
        let high = Face::new(0.25, 10.0, 100.0, 0.035).unwrap();
        let mut reach = Reach::new(vec![section; 3], vec![([0, 1], low), ([0, 2], high)]).unwrap();
        let mut water = [Water::default(); 3];
        water[0].depth = 0.03;
        assert!(
            reach
                .step(&mut water, 1e6)
                .unwrap()
                .iter()
                .all(|&q| q > 0.0)
        );
        assert!((water[0].depth - 0.025).abs() < 1e-12);
        let transfers = reach.step(&mut water, 1e6).unwrap();
        assert!(transfers[0] > 0.005);
        assert!(transfers[1].abs() < 1e-12);
        assert!((water.iter().map(|store| store.depth).sum::<f64>() - 0.03).abs() < 1e-12);
    }

    #[test]
    fn conjoined_faces_use_the_starting_donor_concentration() {
        let sections = [1.0, 0.5, 0.0]
            .map(|bed| Section::new(bed, 10.0, 0.5).unwrap())
            .to_vec();
        let face = Face::new(0.0, 10.0, 100.0, 0.035).unwrap();
        let mut reach = Reach::new(sections, vec![([0, 1], face), ([1, 2], face)]).unwrap();
        let mut water = [Water::default(); 3];
        water[0].depth = 0.02;
        water[0].salt = 0.20;
        water[1].depth = 0.02;
        assert!(
            reach
                .step(&mut water, 60.0)
                .unwrap()
                .iter()
                .all(|&q| q > 0.0)
        );
        assert!(water[1].salt > 0.0 && water[2].salt == 0.0);
        reach.step(&mut water, 60.0).unwrap();
        assert!(water[2].salt > 0.0);
        assert!((water.iter().map(|store| store.salt).sum::<f64>() - 0.20).abs() < 1e-12);
    }

    #[test]
    fn converging_flows_share_the_receivers_headroom() {
        let section = Section::new(0.0, 10.0, 0.5).unwrap();
        let face = Face::new(0.0, 10.0, 100.0, 0.035).unwrap();
        let mut reach = Reach::new(vec![section; 3], vec![([0, 1], face), ([2, 1], face)]).unwrap();
        let mut water = [Water::default(); 3];
        water[0].depth = 0.04;
        water[0].salt = 0.4;
        water[2].depth = 0.04;
        let flow = reach.step(&mut water, 1e6).unwrap();
        assert!((flow[0] - 0.01).abs() < 1e-12);
        assert!((flow[1] + 0.01).abs() < 1e-12);
        assert!((water[1].depth - 0.02).abs() < 1e-12);
        assert!((water[1].salinity() - 5.0).abs() < 1e-12);
        for _ in 0..12 {
            reach.step(&mut water, 1e6).unwrap();
            assert!(water[0].depth >= water[1].depth - 1e-12);
            assert!(water[2].depth >= water[1].depth - 1e-12);
        }
        assert!((water[1].depth - 0.08 / 3.0).abs() < 1e-9);
        assert!((water.iter().map(|store| store.salt).sum::<f64>() - 0.4).abs() < 1e-12);
    }
}
