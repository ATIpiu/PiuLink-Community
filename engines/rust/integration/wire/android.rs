extern crate core;
#[cfg(target_os = "android")]
pub extern crate piulink_tunnel;
pub mod block;
pub mod loss;
pub mod fec;
pub mod frame;
pub mod recovery;
pub mod annexb;
pub mod video_header;
pub mod byte_buffer;
pub mod keyboard;
pub mod rtsp;
pub mod pointer;
pub mod input_batch;
pub mod gamepad;
pub mod audio_queue;
pub mod audio_sender;
pub mod session;
pub mod connection;
pub mod opus_stream;
#[cfg(target_os = "android")]
pub mod android_media;
#[cfg(any(target_os = "android", test))]
pub mod android_connection_start;
#[cfg(any(target_os = "android", test))]
pub mod android_input_worker;
#[cfg(any(target_os = "android", test))]
pub mod android_input_state;
#[cfg(any(target_os = "android", test))]
pub mod android_feedback;
#[cfg(any(target_os = "android", test))]
pub mod android_crash_frames;
#[cfg(any(target_os = "android", test))]
pub mod android_viewport;
#[cfg(any(target_os = "android", test))]
pub mod android_display_routes;
#[cfg(any(target_os = "android", test))]
pub mod android_host_xml;
#[cfg(any(target_os = "android", test))]
pub mod android_trackpad;
pub mod android_client_identity;
#[cfg(any(target_os = "android", test))]
pub mod android_stream_settings;
pub mod client_frame_feedback;
#[cfg(any(target_os = "android", test))]
pub mod android_control_poll;
#[cfg(any(target_os = "android", test))]
pub mod android_control_stop;
#[cfg(any(target_os = "android", test))]
pub mod android_control_send;
#[cfg(any(target_os = "android", test))]
pub mod android_control_receive;
#[cfg(any(target_os = "android", test))]
pub mod android_audio_lifecycle;
#[cfg(any(target_os = "android", test))]
pub mod android_video_lifecycle;
#[cfg(any(target_os = "android", test))]
pub mod android_audio_decode;
#[cfg(any(target_os = "android", test))]
pub mod android_video_reconstruct;
#[cfg(any(target_os = "android", test))]
pub mod android_video_transition;
#[cfg(any(target_os = "android", test))]
pub mod android_video_rfi;
#[cfg(any(target_os = "android", test))]
pub mod android_video_recovery;
#[cfg(any(target_os = "android", test))]
pub mod android_video_header_state;
#[cfg(any(target_os = "android", test))]
pub mod android_video_packet_sequence;
#[cfg(any(target_os = "android", test))]
pub mod android_video_packet_stats;
#[cfg(any(target_os = "android", test))]
pub mod android_video_list;
#[cfg(any(target_os = "android", test))]
pub mod android_video_final_gate;
#[cfg(any(target_os = "android", test))]
pub mod android_video_reassembly;
#[cfg(any(target_os = "android", test))]
pub mod android_auto_bitrate;
#[cfg(any(target_os = "android", test))]
pub mod android_decoder_recovery;
#[cfg(any(target_os = "android", test))]
pub use android_auto_bitrate::{
    pl_android_auto_bitrate_feedback_init,
    pl_android_auto_bitrate_feedback_step,
    pl_android_auto_bitrate_startup,
};
pub mod decode_unit;
pub mod display_queue;
pub mod feedback;
pub mod client_control_route;
#[cfg(target_os = "android")]
#[path = "../portable/client_rtsp_enet.rs"]
pub mod client_rtsp_enet;
#[path = "../portable/client_sdp_offer.rs"]
pub mod client_sdp_offer;
pub mod rtsp_record;
pub mod video_cipher;
pub mod rtsp_tcp;
pub mod media_crypto;
pub mod decoder;
pub mod enet;
pub mod pair_client;
