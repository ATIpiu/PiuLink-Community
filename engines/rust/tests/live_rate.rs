use piulink_stream_rate::{Controller, RateChange::*};

#[test]
fn rejected_restore_keeps_adaptive_mode_and_previous_ceiling() {
    let mut rate = Controller::new(20_000, 60);
    rate.enable(true);
    rate.applied(12_000);
    assert!(
        !rate.change_rate(Disable, 12_000_000, 200_000, true, |bps, vbv| {
            assert_eq!((bps, vbv), (20_000_000, 333_333));
            false
        })
    );
    assert!(rate.enabled());
    assert_eq!(rate.ceiling_kbps(), 20_000);
    assert_eq!(
        (0..60).find_map(|_| rate.observe(50_000, 45, false)),
        Some(20_000)
    );
    assert!(rate.change_rate(Disable, 12_000_000, 200_000, true, |_, _| true));
    assert!(!rate.enabled());
}

#[test]
fn manual_ceiling_commits_only_after_driver_acknowledges() {
    let mut rate = Controller::new(20_000, 60);
    assert!(!rate.change_rate(Manual(3_000), 20_000_000, 500_000, true, |_, _| false));
    assert_eq!(rate.ceiling_kbps(), 20_000);
    assert!(
        rate.change_rate(Manual(3_000), 20_000_000, 500_000, true, |bps, vbv| {
            assert_eq!((bps, vbv), (3_000_000, 75_000));
            true
        })
    );
    assert_eq!(rate.ceiling_kbps(), 3_000);
    assert!(rate.change_rate(Adaptive(2_000), 3_000_000, 0, true, |_, vbv| vbv == 0));
    assert_eq!(rate.ceiling_kbps(), 3_000);
}

#[test]
fn invalid_rates_do_not_reach_driver_and_toggles_can_skip_submission() {
    let mut rate = Controller::new(20_000, 60);
    for (target, current, vbv, ready) in [
        (499, 1000, 1, true),
        (150_001, 1000, 1, true),
        (500, 1, u32::MAX, true),
        (500, 1000, 1, false),
    ] {
        assert!(
            !rate.change_rate(Manual(target), current, vbv, ready, |_, _| panic!(
                "unexpected submission"
            ))
        );
    }
    assert!(rate.change_rate(Enable, 20_000_000, 4000, false, |_, _| panic!()));
    assert!(rate.change_rate(Disable, 20_000_000, 4000, false, |_, _| panic!()));
    for target in [500, 150_000] {
        assert!(
            rate.change_rate(Manual(target), 0, 1234, true, |bps, vbv| (bps, vbv)
                == (target * 1000, 1234))
        );
    }
}
