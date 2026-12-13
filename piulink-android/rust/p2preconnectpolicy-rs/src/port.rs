//! The Rust port of `com.limelight.piulink.P2pReconnectPolicy`.

#![forbid(unsafe_code)]

const GRACEFUL_TERMINATION: i32 = 0;
const PROTECTED_CONTENT: i32 = -103;
const FRAME_CONVERSION: i32 = -104;

/// Port of `offerManualTvRetry`.
pub fn offer_manual_tv_retry(
    error_code: i64,
    private_peer_path: bool,
    prior_attempts: i64,
    activity_finishing: bool,
) -> Result<bool, String> {
    let code = error_code as i32;
    let attempts = prior_attempts as i32;
    Ok(code == -1 && private_peer_path && attempts >= 1 && !activity_finishing)
}

/// Port of `shouldRetry`.
pub fn should_retry(
    error_code: i64,
    private_peer_path: bool,
    prior_attempts: i64,
    activity_finishing: bool,
) -> Result<bool, String> {
    let code = error_code as i32;
    let attempts = prior_attempts as i32;
    Ok(private_peer_path
        && !activity_finishing
        && attempts < 1
        && code != GRACEFUL_TERMINATION
        && code != PROTECTED_CONTENT
        && code != FRAME_CONVERSION)
}
