mod bar;
mod display;
mod menu;
mod state;
#[cfg(test)]
mod tests;
#[cfg(target_os = "windows")]
mod win32;

const WIDTH: i32 = 316;
const HEIGHT: i32 = 42;
const BUTTONS: [(i32, i32, &str, &str); 2] = [
    (85, 206, "Stream controls", "串流控制"),
    (212, 308, "Disconnect", "断开串流"),
];
const SIZE_EDGES: [i32; 4] = [1280, 1920, 2560, 3840];
const FRAME_RATES: [i32; 8] = [24, 30, 45, 60, 90, 120, 144, 165];
const BITRATES: [i32; 10] = [
    2000, 5000, 8000, 10000, 15000, 20000, 35000, 50000, 80000, 100000,
];

#[allow(dead_code)]
const TOGGLE_FULLSCREEN: i32 = 1;
#[allow(dead_code)]
const TOGGLE_STATS: i32 = 2;
#[allow(dead_code)]
const TOGGLE_MUTE: i32 = 3;
#[allow(dead_code)]
const MINIMIZE: i32 = 4;
#[allow(dead_code)]
const TOGGLE_CURSOR: i32 = 5;
const DISPLAY_MODE: i32 = 6;
const BITRATE: i32 = 7;
const DISCONNECT: i32 = 8;
const TOGGLE_MICROPHONE: i32 = 9;
pub(crate) const TOGGLE_COMPACT: i32 = 10;
const COMPACT_MENU_ITEM: usize = 43;
pub(crate) const TOGGLE_VIEW_ONLY: i32 = 11;
const VIEW_ONLY_MENU_ITEM: usize = 44;

const DISPLAY_PENDING: i32 = 1;
const DISPLAY_APPLIED: i32 = 2;
const DISPLAY_FAILED: i32 = 3;
const REFRESH_DISPLAY_MENU: i32 = -1;
const FIRST_DISPLAY_TOKEN: i32 = 1000;

#[allow(unused_imports)]
pub use bar::{
    pl_client_stream_bar_draw, pl_client_stream_bar_height, pl_client_stream_bar_hit,
    pl_client_stream_bar_width,
};
#[allow(unused_imports)]
pub use display::{
    pl_client_stream_display_finish, pl_client_stream_display_item_count,
    pl_client_stream_display_item_get, pl_client_stream_display_menu_update,
    pl_client_stream_display_queue, pl_client_stream_display_reset,
    pl_client_stream_display_status, pl_client_stream_display_take,
};
#[cfg(target_os = "windows")]
#[allow(unused_imports)]
pub(crate) use menu::{native_menu, MicrophoneMenu};
#[allow(unused_imports)]
pub use menu::{
    pl_client_stream_menu_action_from_id, pl_client_stream_menu_show, MenuAction, MenuState,
};
#[allow(unused_imports)]
pub use state::{
    pl_client_stream_bitrate_confirm, pl_client_stream_bitrate_presets,
    pl_client_stream_bitrate_reset, pl_client_stream_bitrate_request,
    pl_client_stream_bitrate_set_ceiling, pl_client_stream_bitrate_state,
    pl_client_stream_controls_get, pl_client_stream_controls_get_mic_detail,
    pl_client_stream_controls_request_disconnect, pl_client_stream_controls_reset,
    pl_client_stream_controls_set, pl_client_stream_controls_set_mic, BitrateState, ControlState,
};
