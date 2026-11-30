#[path = "../wire/video_header.rs"]
mod video_header;
#[path = "../wire/annexb.rs"]
mod annexb;
#[path = "../wire/byte_buffer.rs"]
mod byte_buffer;
#[path = "../wire/recovery.rs"]
mod recovery;
#[path = "../wire/rtsp.rs"]
mod rtsp;
#[path = "../wire/loss.rs"]
mod loss;
#[path = "../wire/frame.rs"]
mod frame;
#[cfg(any(target_os = "windows", test))]
mod client_audio;
#[cfg(any(target_os = "windows", test))]
mod client_connection;
#[cfg(any(target_os = "windows", test))]
mod client_decoder;
#[cfg(any(target_os = "windows", test))]
mod client_pacer;
#[cfg(any(target_os = "windows", test))]
mod client_soundio;
#[cfg(any(target_os = "windows", test))]
mod client_termination;
#[cfg(any(target_os = "windows", test))]
#[path = "../wire/gamepad.rs"]
mod gamepad;
#[cfg(any(target_os = "windows", test))]
#[path = "../wire/input_batch.rs"]
mod input_batch;
#[cfg(any(target_os = "windows", test))]
#[path = "../wire/keyboard.rs"]
mod keyboard;
#[cfg(any(target_os = "windows", test))]
#[path = "../wire/pointer.rs"]
mod pointer;
#[cfg(any(target_env = "ohos", test))]
#[path = "../wire/audio_playout.rs"]
mod audio_playout;
