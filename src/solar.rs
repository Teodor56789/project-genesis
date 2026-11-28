//! Direct illumination for a circular orbit, with northward equinox at tick zero.

use std::f64::consts::{PI, TAU};

use crate::world::TICKS_PER_DAY;

pub const LATITUDE_DEGREES: f64 = 38.0;
pub const OBLIQUITY_DEGREES: f64 = 22.0;
pub const YEAR_DAYS: u64 = 384;
pub const YEAR_TICKS: u64 = YEAR_DAYS * TICKS_PER_DAY;

pub fn declination(tick: u64) -> f64 {
    let longitude = TAU * (tick % YEAR_TICKS) as f64 / YEAR_TICKS as f64;
    (OBLIQUITY_DEGREES.to_radians().sin() * longitude.sin()).asin()
}

/// Fraction of normal-incidence irradiance at the top of the atmosphere.
pub fn light(tick: u64) -> f64 {
    let (latitude_sin, latitude_cos) = LATITUDE_DEGREES.to_radians().sin_cos();
    let (declination_sin, declination_cos) = declination(tick).sin_cos();
    let hour_angle = TAU * (tick % TICKS_PER_DAY) as f64 / TICKS_PER_DAY as f64 - PI;
    (latitude_sin * declination_sin + latitude_cos * declination_cos * hour_angle.cos())
        .clamp(0.0, 1.0)
}

pub fn daylight_hours(tick: u64) -> f64 {
    let sunset = (-LATITUDE_DEGREES.to_radians().tan() * declination(tick).tan())
        .clamp(-1.0, 1.0)
        .acos();
    24.0 * sunset / PI
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tilted_orbit_produces_longer_and_brighter_northern_summer_days() {
        let summer = YEAR_TICKS / 4;
        let winter = summer * 3;
        let noon = TICKS_PER_DAY / 2;
        assert_eq!(daylight_hours(0), 12.0);
        assert!(daylight_hours(summer) > 14.0);
        assert!(daylight_hours(winter) < 10.0);
        assert!(light(summer + noon) > light(noon));
        assert!(light(noon) > light(winter + noon));
        assert_eq!(light(summer), 0.0);
    }

    #[test]
    fn illumination_repeats_without_loss_of_phase_at_late_ticks() {
        let base = YEAR_TICKS * (u64::MAX / YEAR_TICKS - 1);
        for offset in [0, 1, 503, YEAR_TICKS - 1] {
            assert_eq!(light(base + offset), light(offset));
            assert_eq!(daylight_hours(base + offset), daylight_hours(offset));
        }
    }
}
