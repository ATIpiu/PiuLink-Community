#[allow(dead_code)]
#[path = "../../src/display_release.rs"]
mod display_release;
#[allow(dead_code)]
#[path = "../../src/engine_config.rs"]
mod engine_config;
#[allow(dead_code)]
#[path = "../../src/gamepad.rs"]
mod gamepad;
#[allow(dead_code)]
#[path = "../../src/gamepad_report.rs"]
mod gamepad_report;
use anyhow::{Context, Result};
use gamepad_report as report;

fn main() -> Result<()> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    if args.as_slice() == ["--ds4-device"] {
        return ds4_device();
    }
    let [packet, back, kind, x, y, z] = args.as_slice() else {
        anyhow::bail!("invalid case");
    };
    let (_, report::Event::State(state)) =
        report::Event::decode(12, &hex::decode(packet)?).context("invalid controller report")?
    else {
        anyhow::bail!("expected controller state");
    };
    let x360 = report::x360(state);
    let mut ds4 = report::Ds4Report::default();
    ds4.state(state, back == "1");
    let kind = kind.parse()?;
    ds4.motion(kind, [x.parse()?, y.parse()?, z.parse()?]);
    let ds4 = ds4.report;
    println!(
        "{} {} {} {} {} {} {}",
        x360.buttons.bits(),
        x360.left_trigger,
        x360.right_trigger,
        x360.thumb_lx,
        x360.thumb_ly,
        x360.thumb_rx,
        x360.thumb_ry
    );
    println!(
        "{} {} {} {} {} {} {} {}",
        ds4.buttons.bits(),
        ds4.special.bits(),
        ds4.trigger_left,
        ds4.trigger_right,
        ds4.thumb_lx,
        ds4.thumb_ly,
        ds4.thumb_rx,
        ds4.thumb_ry
    );
    let [x, y, z] = if kind == 1 {
        [ds4.accel_x, ds4.accel_y, ds4.accel_z]
    } else {
        [ds4.gyro_x, ds4.gyro_y, ds4.gyro_z]
    };
    println!("{x} {y} {z}");
    Ok(())
}

fn ds4_device() -> Result<()> {
    use report::{Event, State};
    use std::{
        thread::sleep,
        time::{Duration, Instant},
    };
    let mut pads = gamepad::Gamepads::new(gamepad::Settings::default());
    pads.dispatch(
        1,
        Event::Arrive {
            kind: 2,
            capabilities: 0x38,
        },
    );
    let until = Instant::now() + Duration::from_secs(3);
    let mut motion_requests = 0;
    while motion_requests != 2 {
        anyhow::ensure!(Instant::now() < until, "DualShock 4 failed to enumerate");
        if let Some(gamepad::Feedback::Motion { index: 1, .. }) = pads.feedback() {
            motion_requests += 1;
        }
        sleep(Duration::from_millis(10));
    }
    sleep(Duration::from_secs(1));
    pads.dispatch(
        1,
        Event::State(State {
            buttons: 0x1000,
            triggers: [93, 0],
            sticks: [20000, -7000, 0, 0],
        }),
    );
    pads.dispatch(
        1,
        Event::Touch {
            kind: 1,
            id: 17,
            xy: [0.25, 0.68],
        },
    );
    pads.dispatch(
        1,
        Event::Motion {
            kind: 2,
            axes: [70., -100., 90.],
        },
    );
    let until = Instant::now() + Duration::from_secs(2);
    let (mut motors, mut light) = (false, false);
    while Instant::now() < until {
        match pads.feedback() {
            Some(gamepad::Feedback::Rumble {
                index: 1,
                motors: [0x55, 0x19],
            }) => motors = true,
            Some(gamepad::Feedback::Light {
                index: 1,
                color: [0x22, 0x77, 0xa4],
            }) => light = true,
            _ => sleep(Duration::from_millis(10)),
        }
    }
    anyhow::ensure!(
        motors && light,
        "DS4 output not returned: rumble={motors}, rgb={light}"
    );
    pads.dispatch(1, Event::State(State::default()));
    pads.dispatch(
        1,
        Event::Touch {
            kind: 7,
            id: 0,
            xy: [0.; 2],
        },
    );
    sleep(Duration::from_secs(1));
    Ok(())
}
