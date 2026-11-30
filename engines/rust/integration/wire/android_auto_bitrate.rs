//! Android initial video budget and VPN-invite handshake cap.

pub const ROUTE_LOCAL: i32 = 0;
pub const ROUTE_METERED: i32 = 1;
pub const TUNING_BALANCED: i32 = 0;
pub const TUNING_QUALITY: i32 = 1;
pub const TUNING_STABLE: i32 = 2;
pub const MIN_BITRATE_KBPS: i32 = 3_000;
const MAX_BITRATE_KBPS: i32 = 150_000;

/// Return the ceiling budget in the high 32 bits and handshake selection in the low 32 bits.
#[no_mangle]
pub extern "C" fn pl_android_auto_bitrate_startup(
    route: i32,
    width: i32,
    height: i32,
    fps: i32,
    downstream_estimate_kbps: i32,
    save_data_on_metered: bool,
    tuning: i32,
    vpn_invite: bool,
) -> u64 {
    let pixels_per_second = i64::from(width.max(1))
        .wrapping_mul(i64::from(height.max(1)))
        .wrapping_mul(i64::from(fps.max(1)));
    let base = if pixels_per_second >= 3840_i64 * 2160 * 60 {
        60_000
    } else if pixels_per_second >= 2560_i64 * 1440 * 60 {
        45_000
    } else if pixels_per_second >= 1920_i64 * 1080 * 60 {
        30_000
    } else {
        20_000
    };

    let local = route == ROUTE_LOCAL;
    let metered = route == ROUTE_METERED;
    let mut target = if local { base } else { 8_000 };
    match tuning {
        TUNING_QUALITY => target = if local { target * 125 / 100 } else { 14_000 },
        TUNING_STABLE => target = target * 75 / 100,
        _ => {}
    }
    if local && downstream_estimate_kbps > 0 {
        target = target.min(downstream_estimate_kbps.wrapping_mul(70) / 100);
    }
    if metered && save_data_on_metered {
        target = target.min(10_000);
    }
    let ceiling =
        (target.clamp(MIN_BITRATE_KBPS, MAX_BITRATE_KBPS) / 500 * 500).max(MIN_BITRATE_KBPS);
    let selected = if vpn_invite {
        ceiling.min(4_000_i32.min(ceiling / 2).max(MIN_BITRATE_KBPS))
    } else {
        ceiling
    };
    ((ceiling as u64) << 32) | selected as u32 as u64
}

#[cfg(test)]
mod tests {
    use super::*;

    fn budgets(
        route: i32,
        width: i32,
        height: i32,
        fps: i32,
        downstream: i32,
        saving: bool,
        tuning: i32,
        vpn: bool,
    ) -> (i32, i32) {
        let result = pl_android_auto_bitrate_startup(
            route, width, height, fps, downstream, saving, tuning, vpn,
        );
        ((result >> 32) as i32, result as u32 as i32)
    }

    #[test]
    fn preserves_existing_route_resolution_tuning_and_handshake_cases() {
        assert_eq!(
            budgets(
                ROUTE_LOCAL,
                1920,
                1080,
                60,
                100_000,
                false,
                TUNING_BALANCED,
                false
            ),
            (30_000, 30_000)
        );
        assert_eq!(
            budgets(
                ROUTE_LOCAL,
                3840,
                2160,
                60,
                20_000,
                false,
                TUNING_BALANCED,
                false
            ),
            (14_000, 14_000)
        );
        assert_eq!(
            budgets(
                ROUTE_LOCAL,
                3840,
                2160,
                60,
                0,
                false,
                TUNING_BALANCED,
                false
            ),
            (60_000, 60_000)
        );
        assert_eq!(
            budgets(2, 3840, 2160, 60, 1_000_000, false, TUNING_BALANCED, false),
            (8_000, 8_000)
        );
        assert_eq!(
            budgets(2, 3840, 2160, 60, 0, false, TUNING_QUALITY, false),
            (14_000, 14_000)
        );
        assert_eq!(
            budgets(
                ROUTE_METERED,
                1920,
                1080,
                60,
                100_000,
                true,
                TUNING_QUALITY,
                false
            ),
            (10_000, 10_000)
        );
        assert_eq!(
            budgets(
                ROUTE_METERED,
                1920,
                1080,
                60,
                100_000,
                false,
                TUNING_STABLE,
                false
            ),
            (6_000, 6_000)
        );
        assert_eq!(
            budgets(2, 1920, 1080, 60, 0, false, TUNING_QUALITY, true),
            (14_000, 4_000)
        );
        assert_eq!(
            budgets(
                ROUTE_METERED,
                1920,
                1080,
                60,
                100_000,
                false,
                TUNING_STABLE,
                true
            ),
            (6_000, 3_000)
        );
        assert_eq!(
            budgets(2, 1280, 720, 30, 0, false, TUNING_STABLE, true),
            (6_000, 3_000)
        );
        assert_eq!(
            budgets(ROUTE_LOCAL, 1, 1, 1, 1, false, TUNING_BALANCED, true),
            (3_000, 3_000)
        );
    }

    #[test]
    fn keeps_java_integer_wrap_and_dimension_clamping_edges() {
        assert_eq!(
            budgets(
                ROUTE_LOCAL,
                1920,
                1080,
                60,
                i32::MAX,
                false,
                TUNING_BALANCED,
                false
            ),
            (3_000, 3_000)
        );
        assert_eq!(
            budgets(ROUTE_LOCAL, 0, -1, 0, 0, false, TUNING_BALANCED, false),
            (20_000, 20_000)
        );
        assert_eq!(
            budgets(
                2,
                i32::MAX,
                i32::MAX,
                i32::MAX,
                0,
                false,
                TUNING_BALANCED,
                false
            ),
            (8_000, 8_000)
        );
        assert_eq!(
            budgets(2, 3840, 2160, 60, 0, false, 99, false),
            (8_000, 8_000)
        );
    }
}
