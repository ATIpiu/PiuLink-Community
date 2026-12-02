extern crate core;
mod block;
mod loss;
mod fec;
mod frame;
mod recovery;
mod annexb;
mod video_header;
mod byte_buffer;
mod keyboard;
mod rtsp;
mod pointer;
mod input_batch;
mod gamepad;
mod audio_queue;
mod audio_sender;
mod session;
mod connection;
mod opus_stream;
#[cfg(target_os = "android")]
mod android_media;
#[cfg(any(target_os = "android", test))]
mod android_connection_start;
#[cfg(any(target_os = "android", test))]
mod android_input_worker;
#[cfg(any(target_os = "android", test))]
mod android_input_state;
#[cfg(any(target_os = "android", test))]
mod android_feedback;
#[cfg(any(target_os = "android", test))]
mod android_crash_frames;
#[cfg(any(target_os = "android", test))]
mod android_viewport;
#[cfg(any(target_os = "android", test))]
mod android_display_routes;
#[cfg(any(target_os = "android", test))]
mod android_host_xml;
#[cfg(any(target_os = "android", test))]
mod android_trackpad;
#[cfg(target_os = "android")]
mod android_client_identity;
#[cfg(any(target_os = "android", test))]
mod android_stream_settings;
mod client_frame_feedback;
#[cfg(any(target_os = "android", test))]
mod android_control_poll;
#[cfg(any(target_os = "android", test))]
mod android_control_stop;
#[cfg(any(target_os = "android", test))]
mod android_control_send;
#[cfg(any(target_os = "android", test))]
mod android_control_receive;
#[cfg(any(target_os = "android", test))]
mod android_audio_lifecycle;
#[cfg(any(target_os = "android", test))]
mod android_video_lifecycle;
#[cfg(any(target_os = "android", test))]
mod android_audio_decode;
#[cfg(any(target_os = "android", test))]
mod android_video_reconstruct;
#[cfg(any(target_os = "android", test))]
mod android_video_transition;
#[cfg(any(target_os = "android", test))]
mod android_video_rfi;
#[cfg(any(target_os = "android", test))]
mod android_video_recovery;
#[cfg(any(target_os = "android", test))]
mod android_video_header_state;
#[cfg(any(target_os = "android", test))]
mod android_video_packet_sequence;
#[cfg(any(target_os = "android", test))]
mod android_video_packet_stats;
#[cfg(any(target_os = "android", test))]
mod android_video_list;
#[cfg(any(target_os = "android", test))]
mod android_video_final_gate;
#[cfg(any(target_os = "android", test))]
mod android_video_reassembly;
#[cfg(any(target_os = "android", test))]
mod android_auto_bitrate;
#[cfg(any(target_os = "android", test))]
mod android_decoder_recovery;
#[cfg(any(target_os = "android", test))]
pub use android_auto_bitrate::{
    pl_android_auto_bitrate_feedback_init,
    pl_android_auto_bitrate_feedback_step,
    pl_android_auto_bitrate_startup,
};
mod decode_unit;
mod display_queue;
mod feedback;
mod client_control_route;
#[cfg(target_os = "android")]
#[path = "../portable/client_rtsp_enet.rs"]
mod client_rtsp_enet;
#[cfg(any(target_os = "android", test))]
#[path = "../portable/client_sdp_offer.rs"]
mod client_sdp_offer;
mod rtsp_record;
mod video_cipher;
mod rtsp_tcp;
mod media_crypto;
mod decoder;
mod enet;
mod pair_client;
