mod controls;
mod display;
mod menu;
mod render;
mod theme;
#[cfg(target_os = "windows")]
mod win32;

#[cfg(test)]
mod tests;

#[allow(unused_imports)]
pub use controls::{
    pl_client_stream_bitrate_confirm, pl_client_stream_bitrate_presets,
    pl_client_stream_bitrate_request, pl_client_stream_bitrate_reset,
    pl_client_stream_bitrate_set_ceiling, pl_client_stream_bitrate_state,
    pl_client_stream_controls_get, pl_client_stream_controls_get_mic_detail,
    pl_client_stream_controls_request_disconnect, pl_client_stream_controls_reset,
    pl_client_stream_controls_set, pl_client_stream_controls_set_mic, BitrateState, ControlState,
};
pub(crate) use display::{
    capture_display_items, display_items_snapshot, display_state_revision, pending_capture_target,
    DisplayItem,
};
#[cfg(test)]
pub(crate) use display::{set_display_items_for_test, DISPLAY_TEST_LOCK};
#[allow(unused_imports)]
pub use display::{
    pl_client_stream_display_finish, pl_client_stream_display_item_count,
    pl_client_stream_display_item_get, pl_client_stream_display_menu_update,
    pl_client_stream_display_queue, pl_client_stream_display_reset,
    pl_client_stream_display_status, pl_client_stream_display_take,
};
#[cfg(target_os = "windows")]
pub(crate) use menu::MicrophoneMenu;
#[allow(unused_imports)]
pub use menu::{
    pl_client_stream_menu_action_from_id, pl_client_stream_menu_show, MenuAction, MenuState,
};
#[allow(unused_imports)]
pub use render::{
    pl_client_stream_bar_draw, pl_client_stream_bar_height, pl_client_stream_bar_hit,
    pl_client_stream_bar_width, pl_client_stream_drawer_draw,
};
pub(crate) use theme::{
    load_custom_shortcuts, CustomShortcut, BITRATE, BITRATES, BUILTIN_SHORTCUTS, DISPLAY_APPLIED,
    DISPLAY_FAILED, DISPLAY_MODE, DISPLAY_PENDING, FRAME_RATES, MACOS_BUILTIN_SHORTCUTS, MOD_ALT,
    MOD_CTRL, MOD_META, MOD_SHIFT, OPEN_FILE_TRANSFER, OPEN_UNLOCK_SCREEN, REFRESH_DISPLAY_MENU,
    REMOTE_SCALE_LEVELS,
    SEND_CTRL_ALT_DEL, SEND_CUSTOM_SHORTCUT, SEND_SHORTCUT_PRESET, SET_REMOTE_SCALE,
    SET_VIEWPORT_ZOOM, SIZE_EDGES, TOGGLE_AUTO_FIT_DISPLAY, TOGGLE_BORDERLESS_WINDOW,
    TOGGLE_COMPACT,
    TOGGLE_HOST_SCREEN_OFF, TOGGLE_LOCK_ON_DISCONNECT, TOGGLE_SYSTEM_KEYS, TOGGLE_VIEW_ONLY,
    VIEWPORT_ZOOM_LEVELS,
};
#[allow(unused_imports)]
pub use theme::{
    compute_drawer_layout, compute_shortcut_rail_layout, current_hot_apply_toast,
    mark_hot_apply_toast_displayed, peek_hot_apply_toast, pl_client_stream_drawer_layout,
    pl_client_stream_toast_active, pl_client_stream_toast_push, push_hot_apply_toast,
    ActiveToastSnapshot, DrawerLayout, ToastDisplayMark, PLAN_B_ACCENT_GLACIER, PLAN_B_BAR_BG,
    PLAN_B_BAR_EDGE, PLAN_B_CARD_BG, PLAN_B_COCKPIT_TABS, PLAN_B_DANGER_BG, PLAN_B_DANGER_RIM,
    PLAN_B_DANGER_TEXT, PLAN_B_DRAWER_MAX_WIDTH_PX, PLAN_B_DRAWER_MIN_WIDTH_PX,
    PLAN_B_DRAWER_RADIUS_PX, PLAN_B_DRAWER_WIDTH_PERCENT, PLAN_B_GLASS_RIM_ARGB, PLAN_B_HAIRLINE,
    PLAN_B_HAIRLINE_ARGB, PLAN_B_ON_GLACIER, PLAN_B_QUICK_ACTIONS, PLAN_B_SHORTCUT_RAIL_WIDTH_PX,
    PLAN_B_SURFACE_DEEP, PLAN_B_TEXT_PRIMARY, PLAN_B_TEXT_SECONDARY, PLAN_B_TOAST_BG,
    PLAN_B_TOAST_DURATION_MS, PLAN_B_TOAST_EDGE,
};
