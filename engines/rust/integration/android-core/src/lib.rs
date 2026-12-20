#[cfg(target_os = "android")]
mod legacy_interfaces;

pub mod aaudio;
pub mod android_app;
pub mod app_jni;
pub mod bridge;
pub mod jni_exports;
pub mod mediacodec_ndk;

pub use bridge::{is_aaudio_active, is_aaudio_enabled, set_aaudio_enabled};
pub use piulink_client_engine::{net_utils, session, Codec};

#[cfg(target_os = "android")]
pub use piulink_tunnel::android_jni::*;
