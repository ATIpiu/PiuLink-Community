#[repr(i32)]
enum RouteAction {
    Unavailable = 0,
    CaptureLive = 1,
    PrepareTopology = 2,
    ToggleExclusive = 3,
}

#[no_mangle]
pub extern "C" fn pl_android_display_route_action(
    virtual_target: bool,
    captured: bool,
    exclusive: bool,
    super_screen_profile: bool,
    active: bool,
    live_supported: bool,
    protected_session: bool,
) -> i32 {
    let action = if virtual_target {
        if !captured && protected_session {
            RouteAction::PrepareTopology
        } else {
            RouteAction::Unavailable
        }
    } else if captured {
        if protected_session {
            RouteAction::ToggleExclusive
        } else {
            RouteAction::Unavailable
        }
    } else if exclusive || super_screen_profile {
        if protected_session {
            RouteAction::PrepareTopology
        } else {
            RouteAction::Unavailable
        }
    } else if active && live_supported {
        RouteAction::CaptureLive
    } else {
        RouteAction::Unavailable
    };
    action as i32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uses_live_capture_for_another_active_physical_display() {
        assert_eq!(
            pl_android_display_route_action(false, false, false, false, true, true, true),
            1
        );
        assert_eq!(
            pl_android_display_route_action(false, false, false, false, false, true, true),
            0
        );
        assert_eq!(
            pl_android_display_route_action(false, false, false, false, true, false, true),
            0
        );
    }

    #[test]
    fn super_screen_requires_a_protected_topology_transition() {
        assert_eq!(
            pl_android_display_route_action(true, false, false, false, false, true, true),
            2
        );
        assert_eq!(
            pl_android_display_route_action(true, false, false, false, true, true, false),
            0
        );
        assert_eq!(
            pl_android_display_route_action(true, true, true, true, true, true, true),
            0
        );
        assert_eq!(
            pl_android_display_route_action(false, false, true, true, false, true, true),
            2
        );
        assert_eq!(
            pl_android_display_route_action(false, false, false, true, true, true, true),
            2
        );
        assert_eq!(
            pl_android_display_route_action(false, false, true, true, true, true, false),
            0
        );
    }

    #[test]
    fn only_the_captured_physical_display_can_toggle_exclusivity() {
        assert_eq!(
            pl_android_display_route_action(false, true, false, false, true, true, true),
            3
        );
        assert_eq!(
            pl_android_display_route_action(false, true, true, false, true, true, true),
            3
        );
        assert_eq!(
            pl_android_display_route_action(false, true, false, false, true, true, false),
            0
        );
    }
}
