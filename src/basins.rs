//! Read-only drainage inspection using priority flood on the current terrain.

use std::cmp::Ordering;
use std::collections::{BTreeMap, BinaryHeap};

use crate::world::{CELL_METRES, HEIGHT, SURFACE, WET, WIDTH, Water, World, index};

const DEPTH_TOLERANCE_M: f64 = 1e-6;

#[derive(Clone, Copy, Debug)]
pub struct Basin {
    pub bottom_cell: usize,
    pub spill_cell: usize,
    pub coast_cell: usize,
    pub floor_m: f64,
    pub spill_m: f64,
    pub area_m2: f64,
    pub wet_area_m2: f64,
    pub capacity_m3: f64,
    pub water_m3: f64,
    pub water_below_spill_m3: f64,
    pub peak_water_level_m: Option<f64>,
    pub salt_kg: f64,
}

pub fn analyze(world: &World) -> Vec<Basin> {
    let mut basins = survey(world).basins;
    basins.sort_by_key(|basin| basin.bottom_cell);
    basins
}

struct Survey {
    basins: Vec<Basin>,
    membership: Vec<Option<usize>>,
}

#[derive(Debug)]
pub struct BasinChange {
    pub before: Option<Basin>,
    pub after: Option<Basin>,
    pub overlap_m2: f64,
    pub successors: usize,
    pub predecessors: usize,
}

pub fn compare(before: &World, after: &World) -> Vec<BasinChange> {
    compare_surveys(&survey(before), &survey(after))
}

fn compare_surveys(before: &Survey, after: &Survey) -> Vec<BasinChange> {
    let mut overlaps = BTreeMap::new();
    for (&a, &b) in before.membership.iter().zip(&after.membership) {
        if let Some(pair) = a.zip(b) {
            *overlaps.entry(pair).or_insert(0) += 1;
        }
    }
    let mut successors = vec![0; before.basins.len()];
    let mut predecessors = vec![0; after.basins.len()];
    for &(a, b) in overlaps.keys() {
        successors[a] += 1;
        predecessors[b] += 1;
    }
    let mut changes = Vec::new();
    for ((a, b), area) in overlaps {
        changes.push(BasinChange {
            before: Some(before.basins[a]),
            after: Some(after.basins[b]),
            overlap_m2: area as f64 * CELL_METRES.powi(2),
            successors: successors[a],
            predecessors: predecessors[b],
        });
    }
    for (i, &basin) in before.basins.iter().enumerate() {
        if successors[i] == 0 {
            changes.push(BasinChange {
                before: Some(basin),
                after: None,
                overlap_m2: 0.0,
                successors: 0,
                predecessors: 0,
            });
        }
    }
    for (i, &basin) in after.basins.iter().enumerate() {
        if predecessors[i] == 0 {
            changes.push(BasinChange {
                before: None,
                after: Some(basin),
                overlap_m2: 0.0,
                successors: 0,
                predecessors: 0,
            });
        }
    }
    changes
}

fn survey(world: &World) -> Survey {
    let elevation: Vec<_> = world.terrain().iter().map(|tile| tile.bed).collect();
    let surface: Vec<_> = world.water().iter().map(|layers| layers[SURFACE]).collect();

    // The seaward edge is the reference for drainage geometry, independent of the water boundary.
    let outlets = (0..HEIGHT).map(|y| index(WIDTH - 1, y));
    detect(&elevation, &surface, world.neighbor_cells(), outlets)
}

fn detect(
    elevation: &[f64],
    surface: &[Water],
    neighbors: &[[Option<usize>; 4]],
    outlets: impl Iterator<Item = usize>,
) -> Survey {
    let mut spills = vec![f64::INFINITY; elevation.len()];
    let mut downstream = vec![None; elevation.len()];
    let mut coast = vec![0; elevation.len()];
    let mut frontier = BinaryHeap::new();
    for cell in outlets {
        spills[cell] = elevation[cell];
        coast[cell] = cell;
        frontier.push(QueueEntry {
            level: elevation[cell],
            cell,
        });
    }
    while let Some(QueueEntry { level, cell }) = frontier.pop() {
        for neighbor in neighbors[cell].into_iter().flatten() {
            if spills[neighbor].is_finite() {
                continue;
            }
            spills[neighbor] = level.max(elevation[neighbor]);
            downstream[neighbor] = Some(cell);
            coast[neighbor] = coast[cell];
            frontier.push(QueueEntry {
                level: spills[neighbor],
                cell: neighbor,
            });
        }
    }

    let depressed = |cell: usize| {
        spills[cell].is_finite() && spills[cell] - elevation[cell] > DEPTH_TOLERANCE_M
    };
    let mut membership = vec![None; elevation.len()];
    let mut basins = Vec::new();
    let mut pending = Vec::new();
    let area = CELL_METRES.powi(2);

    for cell in 0..elevation.len() {
        if membership[cell].is_some() || !depressed(cell) {
            continue;
        }
        let spill = spills[cell];
        let mut basin = Basin {
            bottom_cell: cell,
            spill_cell: cell,
            coast_cell: coast[cell],
            floor_m: elevation[cell],
            spill_m: spill,
            area_m2: 0.0,
            wet_area_m2: 0.0,
            capacity_m3: 0.0,
            water_m3: 0.0,
            water_below_spill_m3: 0.0,
            peak_water_level_m: None,
            salt_kg: 0.0,
        };
        pending.clear();
        pending.push(cell);
        membership[cell] = Some(basins.len());
        let mut next = 0;
        while let Some(&member) = pending.get(next) {
            next += 1;
            let bed = elevation[member];
            let water = surface[member];
            let capacity = spill - bed;
            if bed < basin.floor_m || (bed == basin.floor_m && member < basin.bottom_cell) {
                basin.bottom_cell = member;
                basin.floor_m = bed;
            }
            basin.area_m2 += area;
            basin.capacity_m3 += capacity * area;
            basin.water_m3 += water.depth * area;
            basin.water_below_spill_m3 += water.depth.min(capacity) * area;
            basin.salt_kg += water.salt * area;
            if water.depth >= WET {
                basin.wet_area_m2 += area;
                let level = bed + water.depth;
                let peak = basin.peak_water_level_m.map_or(level, |old| old.max(level));
                basin.peak_water_level_m = Some(peak);
            }

            for neighbor in neighbors[member].into_iter().flatten() {
                if membership[neighbor].is_none()
                    && spills[neighbor] == spill
                    && depressed(neighbor)
                {
                    membership[neighbor] = Some(basins.len());
                    pending.push(neighbor);
                }
            }
        }
        // Follow the selected minimax path from the basin floor to its first
        // exit. Parents are assigned once from the queue, so flats cannot cycle.
        let mut exit = basin.bottom_cell;
        while depressed(exit) && spills[exit] == spill {
            exit = downstream[exit].expect("a depression cannot be a coastal seed");
        }
        basin.spill_cell = exit;
        basin.coast_cell = coast[basin.bottom_cell];
        basins.push(basin);
    }
    Survey { basins, membership }
}

#[derive(Clone, Copy)]
struct QueueEntry {
    level: f64,
    cell: usize,
}

impl Ord for QueueEntry {
    fn cmp(&self, other: &Self) -> Ordering {
        other
            .level
            .total_cmp(&self.level)
            .then_with(|| other.cell.cmp(&self.cell))
    }
}

impl PartialOrd for QueueEntry {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl PartialEq for QueueEntry {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other) == Ordering::Equal
    }
}

impl Eq for QueueEntry {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn physical_outlet_elevation_changes_the_detected_basin() {
        let mut bed = [0.0, 2.0, 0.5, 0.2];
        let network = [
            [None, Some(1), None, None],
            [Some(0), Some(2), None, None],
            [Some(1), Some(3), None, None],
            [Some(2), None, None, None],
        ];
        let mut water = [Water::default(); 4];
        water[3].depth = 1.0;
        let map = detect(&bed, &water, &network, [0].into_iter()).basins;
        let basin = &map[0];
        assert_eq!(map.len(), 1);
        assert_eq!(basin.bottom_cell, 3);
        assert_eq!(basin.spill_cell, 1);
        assert_eq!(basin.coast_cell, 0);
        assert_eq!(basin.spill_m, 2.0);
        assert_eq!(basin.capacity_m3, 33_000.0);
        assert_eq!(basin.wet_area_m2, 10_000.0);
        assert_eq!(basin.water_below_spill_m3, 10_000.0);
        assert_eq!(basin.peak_water_level_m, Some(1.2));

        bed[1] = 0.1;
        bed[2] = 0.15;
        assert!(
            detect(&bed, &water, &network, [0].into_iter())
                .basins
                .is_empty()
        );
    }

    #[test]
    fn founding_lake_is_found_from_terrain_and_water() {
        let world = World::new(42, false);
        let found = analyze(&world);
        let lake = found
            .iter()
            .find(|candidate| candidate.bottom_cell == crate::world::index(24, 20))
            .unwrap();
        assert!(lake.wet_area_m2 > 0.0 && lake.capacity_m3 > 1_000_000.0);
        assert!(lake.peak_water_level_m.is_some());
    }

    #[test]
    fn shared_footprints_report_splits_merges_and_unmatched_depressions() {
        let neighbors: Vec<_> = (0_usize..9)
            .map(|i| [i.checked_sub(1), (i < 8).then_some(i + 1), None, None])
            .collect();
        let water = [Water::default(); 9];
        let before = detect(
            &[0.0, 3.0, 1.0, 1.0, 0.5, 1.0, 4.0, 5.0, 5.0],
            &water,
            &neighbors,
            [0].into_iter(),
        );
        let after = detect(
            &[0.0, 3.0, 1.0, 3.0, 0.5, 1.0, 4.0, 0.0, 5.0],
            &water,
            &neighbors,
            [0].into_iter(),
        );
        let forward = compare_surveys(&before, &after);
        assert_eq!(forward.len(), 3);
        for (change, (bottom, overlap)) in forward.iter().zip([(2, 10_000.0), (4, 20_000.0)]) {
            assert_eq!(change.before.unwrap().bottom_cell, 4);
            assert_eq!(change.after.unwrap().bottom_cell, bottom);
            assert_eq!(change.overlap_m2, overlap);
            assert_eq!((change.successors, change.predecessors), (2, 1));
        }
        assert!(forward[2].before.is_none());
        assert_eq!(forward[2].after.unwrap().bottom_cell, 7);

        let reverse = compare_surveys(&after, &before);
        assert_eq!(reverse.len(), 3);
        assert_eq!((reverse[0].successors, reverse[0].predecessors), (1, 2));
        assert_eq!(reverse[2].before.unwrap().bottom_cell, 7);
        assert!(reverse[2].after.is_none());
    }
}
