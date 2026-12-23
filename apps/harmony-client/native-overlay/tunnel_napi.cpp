/*
 * PiuLink for HarmonyOS - Native P2P Tunnel NAPI Bridge
 *
 * Statically linked against piulink-tunnel (libpiulink_stream_core.a).
 */

#define LOG_TAG "PiuLinkTunnel"
#define LOG_DOMAIN 0x0000

#include "tunnel_napi.h"

#include <cstddef>
#include <cstdint>
#include <cstring>
#include <hilog/log.h>
#include <mutex>
#include <string>
#include <unordered_map>
#include <vector>

#define LOGI(...) OH_LOG_INFO(LOG_APP, __VA_ARGS__)
#define LOGE(...) OH_LOG_ERROR(LOG_APP, __VA_ARGS__)

extern "C" {
void* pl_tunnel_start_json(const char* config_json, char** error_out);
void* pl_tunnel_start_invite(const char* link,
                             const uint8_t* cert_pem,
                             size_t cert_len,
                             const uint8_t* key_pem,
                             size_t key_len,
                             const uint8_t* pinned_der,
                             size_t pinned_len,
                             char** error_out);
int pl_tunnel_alive(const void* session);
char* pl_tunnel_peer_address(const void* session);
char* pl_tunnel_stats_json(const void* session);
int pl_tunnel_file_transfer_port(const void* session);
void pl_tunnel_stop(void* session);
void pl_tunnel_free_string(char* ptr);
}

namespace {

std::mutex g_tunnelMutex;
std::unordered_map<int32_t, void*> g_tunnels;
int32_t g_nextHandle = 1;

int32_t InsertSession(void* session) {
    if (session == nullptr) {
        return -1;
    }
    std::lock_guard<std::mutex> lock(g_tunnelMutex);
    int32_t handle = g_nextHandle++;
    if (g_nextHandle <= 0) {
        g_nextHandle = 1;
    }
    while (g_tunnels.find(handle) != g_tunnels.end()) {
        handle = g_nextHandle++;
        if (g_nextHandle <= 0) {
            g_nextHandle = 1;
        }
    }
    g_tunnels.emplace(handle, session);
    return handle;
}

bool ExtractUtf8String(napi_env env, napi_value value, std::string& out) {
    napi_valuetype type = napi_undefined;
    if (napi_typeof(env, value, &type) != napi_ok || type != napi_string) {
        return false;
    }
    size_t len = 0;
    if (napi_get_value_string_utf8(env, value, nullptr, 0, &len) != napi_ok) {
        return false;
    }
    out.resize(len);
    size_t copied = 0;
    if (napi_get_value_string_utf8(env, value, out.data(), len + 1, &copied) != napi_ok) {
        return false;
    }
    out.resize(copied);
    return true;
}

bool ExtractBytes(napi_env env, napi_value value, std::vector<uint8_t>& out) {
    out.clear();
    napi_valuetype type = napi_undefined;
    if (napi_typeof(env, value, &type) != napi_ok ||
        type == napi_undefined || type == napi_null) {
        return false;
    }
    if (type == napi_string) {
        std::string s;
        if (!ExtractUtf8String(env, value, s)) {
            return false;
        }
        out.assign(s.begin(), s.end());
        return true;
    }
    bool isTypedArray = false;
    if (napi_is_typedarray(env, value, &isTypedArray) == napi_ok && isTypedArray) {
        napi_typedarray_type taType;
        size_t len = 0;
        void* data = nullptr;
        napi_value ab = nullptr;
        size_t offset = 0;
        if (napi_get_typedarray_info(env, value, &taType, &len, &data, &ab, &offset) == napi_ok &&
            data != nullptr && len > 0) {
            const auto* bytes = static_cast<const uint8_t*>(data);
            out.assign(bytes, bytes + len);
            return true;
        }
        return false;
    }
    bool isArrayBuffer = false;
    if (napi_is_arraybuffer(env, value, &isArrayBuffer) == napi_ok && isArrayBuffer) {
        void* data = nullptr;
        size_t len = 0;
        if (napi_get_arraybuffer_info(env, value, &data, &len) == napi_ok &&
            data != nullptr && len > 0) {
            const auto* bytes = static_cast<const uint8_t*>(data);
            out.assign(bytes, bytes + len);
            return true;
        }
        return false;
    }
    return false;
}

napi_value MakeInt32(napi_env env, int32_t v) {
    napi_value res = nullptr;
    napi_create_int32(env, v, &res);
    return res;
}

napi_value MakeBool(napi_env env, bool v) {
    napi_value res = nullptr;
    napi_get_boolean(env, v, &res);
    return res;
}

napi_value MakeString(napi_env env, const char* s) {
    napi_value res = nullptr;
    const char* safe = (s != nullptr) ? s : "";
    napi_create_string_utf8(env, safe, NAPI_AUTO_LENGTH, &res);
    return res;
}

} // namespace

extern "C" {

napi_value TunnelNapi_StartJson(napi_env env, napi_callback_info info) {
    size_t argc = 1;
    napi_value args[1] = { nullptr };
    if (napi_get_cb_info(env, info, &argc, args, nullptr, nullptr) != napi_ok || argc < 1) {
        return MakeInt32(env, -1);
    }

    std::string configJson;
    if (!ExtractUtf8String(env, args[0], configJson)) {
        return MakeInt32(env, -1);
    }

    char* errOut = nullptr;
    void* session = pl_tunnel_start_json(configJson.c_str(), &errOut);
    if (errOut != nullptr) {
        LOGE("pl_tunnel_start_json failed (len=%{public}zu): %{private}s", std::strlen(errOut), errOut);
        pl_tunnel_free_string(errOut);
    }
    if (session == nullptr) {
        return MakeInt32(env, -1);
    }

    int32_t handle = InsertSession(session);
    LOGI("tunnelStartJson started handle=%{public}d", handle);
    return MakeInt32(env, handle);
}

napi_value TunnelNapi_StartInvite(napi_env env, napi_callback_info info) {
    size_t argc = 4;
    napi_value args[4] = { nullptr, nullptr, nullptr, nullptr };
    if (napi_get_cb_info(env, info, &argc, args, nullptr, nullptr) != napi_ok || argc < 1) {
        return MakeInt32(env, -1);
    }

    std::string inviteUrl;
    if (!ExtractUtf8String(env, args[0], inviteUrl)) {
        return MakeInt32(env, -1);
    }

    std::vector<uint8_t> certPem;
    std::vector<uint8_t> keyPem;
    std::vector<uint8_t> pinnedDer;

    // Support both:
    //   tunnelStartInvite(inviteUrl, localPort)
    //   tunnelStartInvite(inviteUrl, certPem, keyPem, pinnedDer?)
    if (argc >= 2) {
        napi_valuetype t1 = napi_undefined;
        napi_typeof(env, args[1], &t1);
        if (t1 != napi_number && t1 != napi_undefined && t1 != napi_null) {
            ExtractBytes(env, args[1], certPem);
            if (argc >= 3) {
                ExtractBytes(env, args[2], keyPem);
            }
            if (argc >= 4) {
                ExtractBytes(env, args[3], pinnedDer);
            }
        }
    }

    char* errOut = nullptr;
    void* session = pl_tunnel_start_invite(
        inviteUrl.c_str(),
        certPem.empty() ? nullptr : certPem.data(),
        certPem.size(),
        keyPem.empty() ? nullptr : keyPem.data(),
        keyPem.size(),
        pinnedDer.empty() ? nullptr : pinnedDer.data(),
        pinnedDer.size(),
        &errOut);
    if (errOut != nullptr) {
        LOGE("pl_tunnel_start_invite failed (len=%{public}zu): %{private}s", std::strlen(errOut), errOut);
        pl_tunnel_free_string(errOut);
    }
    if (session == nullptr) {
        return MakeInt32(env, -1);
    }

    int32_t handle = InsertSession(session);
    LOGI("tunnelStartInvite started handle=%{public}d", handle);
    return MakeInt32(env, handle);
}

napi_value TunnelNapi_Alive(napi_env env, napi_callback_info info) {
    size_t argc = 1;
    napi_value args[1] = { nullptr };
    int32_t handle = -1;
    if (napi_get_cb_info(env, info, &argc, args, nullptr, nullptr) != napi_ok ||
        argc < 1 || napi_get_value_int32(env, args[0], &handle) != napi_ok) {
        return MakeBool(env, false);
    }

    std::lock_guard<std::mutex> lock(g_tunnelMutex);
    auto it = g_tunnels.find(handle);
    if (it == g_tunnels.end() || it->second == nullptr) {
        return MakeBool(env, false);
    }
    return MakeBool(env, pl_tunnel_alive(it->second) != 0);
}

napi_value TunnelNapi_PeerAddress(napi_env env, napi_callback_info info) {
    size_t argc = 1;
    napi_value args[1] = { nullptr };
    int32_t handle = -1;
    if (napi_get_cb_info(env, info, &argc, args, nullptr, nullptr) != napi_ok ||
        argc < 1 || napi_get_value_int32(env, args[0], &handle) != napi_ok) {
        return MakeString(env, "");
    }

    std::string addr;
    {
        std::lock_guard<std::mutex> lock(g_tunnelMutex);
        auto it = g_tunnels.find(handle);
        if (it != g_tunnels.end() && it->second != nullptr) {
            char* raw = pl_tunnel_peer_address(it->second);
            if (raw != nullptr) {
                addr.assign(raw);
                pl_tunnel_free_string(raw);
            }
        }
    }
    return MakeString(env, addr.c_str());
}

napi_value TunnelNapi_StatsJson(napi_env env, napi_callback_info info) {
    size_t argc = 1;
    napi_value args[1] = { nullptr };
    int32_t handle = -1;
    if (napi_get_cb_info(env, info, &argc, args, nullptr, nullptr) != napi_ok ||
        argc < 1 || napi_get_value_int32(env, args[0], &handle) != napi_ok) {
        return MakeString(env, "{}");
    }

    std::string stats = "{}";
    {
        std::lock_guard<std::mutex> lock(g_tunnelMutex);
        auto it = g_tunnels.find(handle);
        if (it != g_tunnels.end() && it->second != nullptr) {
            char* raw = pl_tunnel_stats_json(it->second);
            if (raw != nullptr) {
                stats.assign(raw);
                pl_tunnel_free_string(raw);
            }
        }
    }
    return MakeString(env, stats.c_str());
}

napi_value TunnelNapi_FileTransferPort(napi_env env, napi_callback_info info) {
    size_t argc = 1;
    napi_value args[1] = { nullptr };
    int32_t handle = -1;
    if (napi_get_cb_info(env, info, &argc, args, nullptr, nullptr) != napi_ok ||
        argc < 1 || napi_get_value_int32(env, args[0], &handle) != napi_ok) {
        return MakeInt32(env, 0);
    }

    std::lock_guard<std::mutex> lock(g_tunnelMutex);
    auto it = g_tunnels.find(handle);
    if (it == g_tunnels.end() || it->second == nullptr) {
        return MakeInt32(env, 0);
    }
    return MakeInt32(env, pl_tunnel_file_transfer_port(it->second));
}

napi_value TunnelNapi_Stop(napi_env env, napi_callback_info info) {
    size_t argc = 1;
    napi_value args[1] = { nullptr };
    int32_t handle = -1;
    if (napi_get_cb_info(env, info, &argc, args, nullptr, nullptr) == napi_ok &&
        argc >= 1 && napi_get_value_int32(env, args[0], &handle) == napi_ok) {
        void* session = nullptr;
        {
            std::lock_guard<std::mutex> lock(g_tunnelMutex);
            auto it = g_tunnels.find(handle);
            if (it != g_tunnels.end()) {
                session = it->second;
                g_tunnels.erase(it);
            }
        }
        if (session != nullptr) {
            pl_tunnel_stop(session);
            LOGI("tunnelStop stopped handle=%{public}d", handle);
        }
    }

    napi_value undef = nullptr;
    napi_get_undefined(env, &undef);
    return undef;
}

} // extern "C"
