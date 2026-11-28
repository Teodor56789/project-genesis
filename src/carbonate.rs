//! Ideal dilute-water carbonate speciation and a reversible calcite material budget.

const K1: f64 = 4.45e-7;
const K2: f64 = 4.69e-11;
const KW: f64 = 1.0e-14;
const CALCITE_KSP: f64 = 3.31e-9;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Batch {
    pub water_l: f64,
    pub inorganic_carbon_mol: f64,
    pub calcium_mol: f64,
    pub alkalinity_mol_equiv: f64,
    pub calcite_mol: f64,
}

#[derive(Clone, Copy, Debug)]
pub struct Reading {
    pub ph: f64,
    pub co2_mol_l: f64,
    pub bicarbonate_mol_l: f64,
    pub carbonate_mol_l: f64,
    pub saturation_ratio: f64,
}

impl Batch {
    pub fn reading(self) -> Option<Reading> {
        if !self.water_l.is_finite()
            || self.water_l <= 0.0
            || [
                self.inorganic_carbon_mol,
                self.calcium_mol,
                self.calcite_mol,
            ]
            .into_iter()
            .any(|amount| !amount.is_finite() || amount < 0.0)
        {
            return None;
        }
        let concentration = self.inorganic_carbon_mol / self.water_l;
        let calcium = self.calcium_mol / self.water_l;
        let alkalinity = self.alkalinity_mol_equiv / self.water_l;
        if concentration > 0.1 || calcium > 0.1 || !(-0.1..=0.2).contains(&alkalinity) {
            return None;
        }
        let mut low = 0.0;
        let mut high = 14.0;
        for _ in 0..48 {
            let ph = (low + high) * 0.5;
            let (co2, bicarbonate, carbonate, hydrogen) = partition(concentration, ph);
            let estimated = bicarbonate + 2.0 * carbonate + KW / hydrogen - hydrogen;
            if estimated < alkalinity {
                low = ph;
            } else {
                high = ph;
            }
            debug_assert!((co2 + bicarbonate + carbonate - concentration).abs() < 1e-12);
        }
        let ph = (low + high) * 0.5;
        let (co2, bicarbonate, carbonate, _) = partition(concentration, ph);
        Some(Reading {
            ph,
            co2_mol_l: co2,
            bicarbonate_mol_l: bicarbonate,
            carbonate_mol_l: carbonate,
            saturation_ratio: calcium * carbonate / CALCITE_KSP,
        })
    }

    /// Move at most the supplied amount of calcite toward saturation.
    /// Positive return means dissolution. Negative return means precipitation.
    pub fn react(&mut self, maximum_mol: f64) -> Option<f64> {
        if !maximum_mol.is_finite() || maximum_mol < 0.0 {
            return None;
        }
        let omega = self.reading()?.saturation_ratio;
        if maximum_mol == 0.0 || (omega - 1.0).abs() < 1e-10 {
            return Some(0.0);
        }
        let (mut low, mut high) = if omega < 1.0 {
            let capacity = (0.1 * self.water_l - self.inorganic_carbon_mol)
                .min(0.1 * self.water_l - self.calcium_mol)
                .min((0.2 * self.water_l - self.alkalinity_mol_equiv) / 2.0)
                .max(0.0);
            (0.0, maximum_mol.min(self.calcite_mol).min(capacity))
        } else {
            let capacity = (self.alkalinity_mol_equiv + 0.1 * self.water_l) / 2.0;
            (
                -maximum_mol
                    .min(self.calcium_mol)
                    .min(self.inorganic_carbon_mol)
                    .min(capacity.max(0.0)),
                0.0,
            )
        };
        if low == high {
            return Some(0.0);
        }
        for _ in 0..44 {
            let transferred = (low + high) * 0.5;
            if self.with_transfer(transferred).reading()?.saturation_ratio < 1.0 {
                low = transferred;
            } else {
                high = transferred;
            }
        }
        let transferred = (low + high) * 0.5;
        *self = self.with_transfer(transferred);
        Some(transferred)
    }

    fn with_transfer(self, transferred: f64) -> Self {
        Self {
            inorganic_carbon_mol: self.inorganic_carbon_mol + transferred,
            calcium_mol: self.calcium_mol + transferred,
            alkalinity_mol_equiv: self.alkalinity_mol_equiv + 2.0 * transferred,
            calcite_mol: self.calcite_mol - transferred,
            ..self
        }
    }
}

fn partition(total: f64, ph: f64) -> (f64, f64, f64, f64) {
    let hydrogen = 10.0_f64.powf(-ph);
    let denominator = hydrogen * hydrogen + K1 * hydrogen + K1 * K2;
    let scaled = total / denominator;
    (
        scaled * hydrogen * hydrogen,
        scaled * K1 * hydrogen,
        scaled * K1 * K2,
        hydrogen,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn check_material(a: Batch, b: Batch) {
        for (before, after) in [
            (a.calcium_mol + a.calcite_mol, b.calcium_mol + b.calcite_mol),
            (
                a.inorganic_carbon_mol + a.calcite_mol,
                b.inorganic_carbon_mol + b.calcite_mol,
            ),
            (
                a.alkalinity_mol_equiv + 2.0 * a.calcite_mol,
                b.alkalinity_mol_equiv + 2.0 * b.calcite_mol,
            ),
        ] {
            assert!((before - after).abs() < 1e-12);
        }
    }

    #[test]
    fn co2_rich_water_dissolves_calcite_and_degassing_allows_precipitation() {
        let mut mix = Batch {
            water_l: 1.0,
            inorganic_carbon_mol: 0.003,
            calcium_mol: 0.0,
            alkalinity_mol_equiv: 0.0,
            calcite_mol: 1.0,
        };
        let initial = mix;
        let acid = mix.reading().unwrap();
        assert!(acid.ph < 5.0);
        assert_eq!(acid.saturation_ratio, 0.0);
        assert!(mix.react(0.01).unwrap() > 0.001);
        assert!((mix.reading().unwrap().saturation_ratio - 1.0).abs() < 1e-8);
        check_material(initial, mix);

        let outgassed = mix.reading().unwrap().co2_mol_l * mix.water_l * 0.75;
        mix.inorganic_carbon_mol -= outgassed;
        let stripped = mix;
        assert!(mix.reading().unwrap().saturation_ratio > 1.0);
        assert!(mix.react(0.01).unwrap() < 0.0);
        assert!((mix.reading().unwrap().saturation_ratio - 1.0).abs() < 1e-8);
        check_material(stripped, mix);
        assert!(
            (mix.inorganic_carbon_mol + mix.calcite_mol + outgassed
                - (initial.inorganic_carbon_mol + initial.calcite_mol))
                .abs()
                < 1e-12
        );
    }
}
