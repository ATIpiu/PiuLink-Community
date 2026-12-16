#!/usr/bin/env bash
set -euo pipefail
port=$(cd -- "$(dirname -- "$0")" && pwd)
git apply "$port/piulink.patch" "$port/update-ui.patch" "$port/audio-playout.patch"
git apply "$port/peer-confirmation.patch"
cp -- "$port/ReleaseUpdate.ets" entry/src/main/ets/service/
cp -- "$port/UpdatePage.ets" entry/src/main/ets/pages/

"${PYTHON:-python3}" "$port/../../packages/client-security/prepare.py" harmony "$PWD"
git apply "$port/device-access.patch"
git apply "$port/stream-options.patch"
git apply "$port/video-size.patch"
git apply "$port/custom-port-and-home.patch"
git apply "$port/auto-codec.patch"
git apply "$port/invite-ux.patch"
git apply "$port/direct-desktop-launcher.patch"
"${PYTHON:-python3}" "$port/prepare-key-mapping.py" "$PWD"
git apply "$port/host-devices.patch"
git apply "$port/settings-unification.patch"
git apply "$port/stream-resilience.patch"
if [ ! -f entry/src/main/ets/config/DevKeySecret.ets ]; then
  mkdir -p entry/src/main/ets/config
  cat > entry/src/main/ets/config/DevKeySecret.ets <<'EOF'
/*
 * Auto-generated secret-free default for public/clean source builds.
 */
export const DEV_KEY_SALT = '';
EOF
fi
if [ ! -f entry/src/main/ets/config/GitHubOAuthConfig.ets ]; then
  mkdir -p entry/src/main/ets/config
  cat > entry/src/main/ets/config/GitHubOAuthConfig.ets <<'EOF'
/*
 * Auto-generated secret-free default for public/clean source builds.
 */
export const GITHUB_OAUTH_CLIENT_ID = '';
export const GITHUB_STAR_REPO_OWNER = 'ATIpiu';
export const GITHUB_STAR_REPO_NAME = 'PiuLink-Community';
EOF
fi
cp -- "$port/UsbCompanionMicrophone.ets" "$port/DeviceAccess.ets" \
  "$port/HostCompanionService.ets" "$port/AutoUnlockService.ets" \
  "$port/DiagnosticUpload.ets" "$port/InviteService.ets" \
  entry/src/main/ets/service/
cp -- "$port/AccessPrompt.ets" "$port/GlassMonitorArt.ets" entry/src/main/ets/components/
if [ -d "$port/parity-overlay" ]; then
  cp -r "$port/parity-overlay/"* entry/src/main/ets/
fi
if [ -d "$port/resources-overlay" ]; then
  cp -r "$port/resources-overlay/"* entry/src/main/resources/
fi
core="$port/../../engines/rust/integration"
native=nativelib/src/main/cpp
"${PYTHON:-python3}" "$core/portable/client.py" harmony "$native/moonlight-common-c/src"
rust_root="$native/rust"
mkdir -p \
  "$rust_root/engines/rust/integration/portable" \
  "$rust_root/engines/rust/integration/wire" \
  "$rust_root/engines/rust/apple-app" \
  "$rust_root/engines/rust/client-core" \
  "$rust_root/engines/rust/client-engine" \
  "$rust_root/engines/rust/tunnel" \
  "$rust_root/crates/piulink-matte-ui"
cp "$core/portable/"{Cargo.toml,Cargo.lock} "$core/portable/"*.rs "$rust_root/engines/rust/integration/portable/"
if [ -d "$core/portable/nix-shim" ]; then
  cp -r "$core/portable/nix-shim" "$rust_root/engines/rust/integration/portable/"
fi
if [ -d "$port/native-overlay" ]; then
  cp -r "$port/native-overlay/"* "$native/"
fi
cp "$core/wire/"{Cargo.toml,Cargo.lock} "$core/wire/"*.rs "$rust_root/engines/rust/integration/wire/"
cp -r "$port/../../engines/rust/apple-app/"* "$rust_root/engines/rust/apple-app/"
cp -r "$port/../../engines/rust/client-core/"* "$rust_root/engines/rust/client-core/"
cp -r "$port/../../engines/rust/client-engine/"* "$rust_root/engines/rust/client-engine/"
cp -r "$port/../../engines/rust/tunnel/"* "$rust_root/engines/rust/tunnel/"
cp -r "$port/../../crates/piulink-matte-ui/"* "$rust_root/crates/piulink-matte-ui/"
cp "$core/portable/piulink_audio_playout.h" "$native/"
cp "$port/rust-core.cmake" "$native/"
if ! grep -Fq 'rust-core.cmake' "$native/CMakeLists.txt"; then
  printf '\n' >> "$native/CMakeLists.txt"
  echo 'include("${CMAKE_CURRENT_LIST_DIR}/rust-core.cmake")' >> "$native/CMakeLists.txt"
fi
