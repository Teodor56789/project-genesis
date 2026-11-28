//! Bounded CO₂ longwave perturbation calibrated to an Earth-like reference atmosphere.

use crate::atmosphere::{FoundingAir, Gases};

const MIN_CALIBRATED_PPM: f64 = 100.0;
const MAX_CALIBRATED_PPM: f64 = 3_000.0;
const CO2_FORCING_W_M2: f64 = 5.35;

pub fn longwave_adjustment_w_m2(dry: Gases) -> f64 {
    let total: f64 = dry.iter().sum();
    if total <= 0.0 {
        return 0.0;
    }
    let fraction_ppm = 1_000_000.0 * (dry[2] / total);
    let ppm = fraction_ppm.clamp(MIN_CALIBRATED_PPM, MAX_CALIBRATED_PPM);
    CO2_FORCING_W_M2 * (ppm / f64::from(FoundingAir::REFERENCE_CO2_PPM)).ln()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn doubling_co2_increases_retained_longwave_energy_by_the_calibrated_amount() {
        assert_eq!(longwave_adjustment_w_m2([799.5, 200.0, 0.5]), 0.0);
        let doubled = longwave_adjustment_w_m2([799.0, 200.0, 1.0]);
        assert!((doubled - 3.708_337_415_995_707).abs() < 1e-12);
        let less = longwave_adjustment_w_m2([799.75, 200.0, 0.25]);
        assert_eq!(less, -doubled);
        assert!(longwave_adjustment_w_m2([800.0, 200.0, 0.0]).is_finite());
    }
}
