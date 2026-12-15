use std::path::PathBuf;
use uuid::Uuid;

pub(crate) fn temp_root(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "piulink-linux-host-test-{tag}-{}",
        Uuid::new_v4().simple()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

pub(crate) const SAMPLE_XRANDR: &str = "\
Screen 0: minimum 320 x 200, current 4480 x 1440, maximum 16384 x 16384
HDMI-0 disconnected (normal left inverted right x axis y axis)
DP-0 connected primary 2560x1440+0+0 (normal left inverted right x axis y axis) 597mm x 336mm
   2560x1440    143.91*+ 120.00    59.95
   1920x1080    120.00    60.00
DP-2 connected 1920x1080+2560+180 (normal left inverted right x axis y axis) 527mm x 296mm
   1920x1080     60.00*+
DP-3 disconnected (normal left inverted right x axis y axis)
";

pub(crate) const SAMPLE_NIRI_OUTPUTS: &str = r#"{
  "DP-1": {
    "name": "DP-1",
    "modes": [
      { "width": 2560, "height": 1440, "refresh_rate": 144000 },
      { "width": 1920, "height": 1080, "refresh_rate": 60000 }
    ],
    "current_mode": 0,
    "logical": { "x": 0, "y": 0, "width": 2560, "height": 1440, "transform": "Normal" }
  },
  "HDMI-A-1": {
    "name": "HDMI-A-1",
    "modes": [
      { "width": 1920, "height": 1080, "refresh_rate": 60000 }
    ],
    "current_mode": 0,
    "logical": { "x": 2560, "y": 0, "width": 1080, "height": 1920, "transform": "90" }
  }
}"#;
