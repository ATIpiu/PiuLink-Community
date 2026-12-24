use jni::{objects::JString, JNIEnv};

mod android_host;
mod moon_bridge;
mod moon_bridge_rust;
mod platform_helpers;

pub use android_host::*;
pub use moon_bridge::*;
pub use moon_bridge_rust::*;
pub use platform_helpers::*;

pub(super) fn jstr_opt(env: &mut JNIEnv<'_>, s: &JString<'_>) -> Option<String> {
    if s.is_null() {
        return None;
    }
    env.get_string(s).ok().map(Into::into)
}
