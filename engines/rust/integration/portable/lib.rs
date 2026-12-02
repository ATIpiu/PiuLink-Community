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
#[path = "../wire/block.rs"]
mod block;
#[cfg(any(target_os = "windows", test))]
#[path = "../wire/android_control_poll.rs"]
mod client_control_poll;
#[cfg(any(target_os = "windows", test))]
#[path = "../wire/client_control_route.rs"]
mod client_control_route;
#[cfg(any(target_os = "windows", test))]
#[path = "../wire/android_feedback.rs"]
mod client_feedback;
#[cfg(any(target_os = "windows", test))]
#[path = "../wire/client_frame_feedback.rs"]
mod client_frame_feedback;
#[cfg(any(target_os = "windows", test))]
#[path = "../wire/enet.rs"]
mod enet;
#[cfg(any(target_os = "windows", test))]
mod client_audio;
#[cfg(target_os = "windows")]
#[path = "../wire/android_audio_decode.rs"]
mod audio_decode;
#[cfg(target_os = "windows")]
#[path = "../wire/audio_sender.rs"]
mod audio_sender;
#[cfg(any(target_os = "windows", test))]
mod client_audio_sync;
#[cfg(any(target_os = "windows", test))]
mod client_video_receive;
#[cfg(any(target_os = "windows", test))]
mod client_video_loss;
#[cfg(any(target_os = "windows", test))]
mod client_render_color;
#[cfg(any(target_os = "windows", test))]
mod client_auto_bitrate;
#[cfg(any(target_os = "windows", test))]
mod client_connection;
#[cfg(any(target_os = "windows", test))]
mod client_host;
#[cfg(target_os = "windows")]
mod client_control_cipher;
#[cfg(any(target_os = "windows", test))]
mod client_decoder;
#[cfg(any(target_os = "windows", test))]
mod client_video_reconstruct;
#[cfg(any(target_os = "windows", test))]
mod client_video_transition;
#[cfg(any(target_os = "windows", test))]
#[path = "../wire/android_video_recovery.rs"]
mod client_video_recovery;
#[cfg(any(target_os = "windows", test))]
#[path = "../wire/android_video_header_state.rs"]
mod client_video_header_state;
#[cfg(any(target_os = "windows", test))]
#[path = "../wire/android_video_packet_sequence.rs"]
mod client_video_packet_sequence;
#[cfg(any(target_os = "windows", test))]
#[path = "../wire/android_video_final_gate.rs"]
mod client_video_final_gate;
#[cfg(any(target_os = "windows", test))]
#[path = "../wire/android_video_reassembly.rs"]
mod client_video_reassembly;
#[cfg(target_os = "windows")]
mod client_opus_sdp;
#[cfg(any(target_os = "windows", test))]
mod client_pacer;
#[cfg(target_os = "windows")]
mod client_rtsp_enet;
#[cfg(target_os = "windows")]
mod client_rtsp_handshake;
#[cfg(target_os = "windows")]
mod client_rtsp_record;
#[cfg(target_os = "windows")]
mod client_rtsp_request;
#[cfg(target_os = "windows")]
mod client_rtsp_tcp;
#[cfg(target_os = "windows")]
mod client_sdp_offer;
#[cfg(any(target_os = "windows", test))]
mod client_soundio;
#[cfg(any(target_os = "windows", test))]
mod client_termination;
#[cfg(target_os = "windows")]
mod client_stream_bar;
#[cfg(target_os = "windows")]
#[path = "../wire/pair_client.rs"]
mod client_pair;
#[cfg(any(target_os = "windows", test))]
mod client_headless_launch;
#[cfg(target_os = "windows")]
mod client_key_mapping_window;
#[cfg(any(target_os = "windows", test))]
mod windows_bridge_policy;
#[cfg(any(target_os = "windows", test))]
#[path = "../wire/gamepad.rs"]
mod gamepad;
#[cfg(any(target_os = "windows", test))]
#[path = "../wire/input_batch.rs"]
mod input_batch;
#[cfg(any(target_os = "windows", test))]
#[path = "../wire/android_input_worker.rs"]
mod input_worker;
#[cfg(any(target_os = "windows", test))]
#[path = "../wire/keyboard.rs"]
mod keyboard;
#[cfg(any(target_os = "windows", test))]
#[path = "../wire/pointer.rs"]
mod pointer;
#[cfg(target_os = "windows")]
#[path = "../wire/media_crypto.rs"]
mod media_crypto;
#[cfg(target_os = "windows")]
#[path = "../wire/rtsp_record.rs"]
mod rtsp_record;
#[cfg(any(target_env = "ohos", test))]
#[path = "../wire/audio_playout.rs"]
mod audio_playout;
#[cfg(any(target_os = "windows", test))]
#[path = "../wire/audio_queue.rs"]
mod audio_queue;
