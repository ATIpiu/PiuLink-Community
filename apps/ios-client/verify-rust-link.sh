#!/bin/bash
# Verify the Rust receiver is linked into the actual iOS application.
set -euo pipefail

app=${1:?Usage: verify-rust-link.sh PiuLink.app}
executable=$(/usr/libexec/PlistBuddy -c 'Print :CFBundleExecutable' "$app/Info.plist")
symbols=$(xcrun nm -gUj "$app/$executable")
for symbol in _pl_video_recover _pl_audio_recover _pl_frame_stage _pl_block_readiness _pl_nal_fragment_policy _pl_rtsp_parse _pl_client_opus_sdp; do
  if ! grep -Fxq "$symbol" <<< "$symbols"; then
    echo "Missing Rust receiver symbol $symbol in $app/$executable" >&2
    exit 1
  fi
done
