/*
 * PiuLink for HarmonyOS - Native P2P Tunnel NAPI Bridge
 *
 * Statically linked against piulink-tunnel (libpiulink_stream_core.a).
 */

#define LOG_TAG "PiuLinkTunnel"
#define LOG_DOMAIN 0x0000

#include "tunnel_napi.h"

#include <atomic>
#include <cstddef>
#include <cstdint>
#include <cstring>
#include <hilog/log.h>
#include <memory>
#include <mutex>
#include <string>
#include <unordered_map>
#include <vector>

#define LOGI(...) OH_LOG_INFO(LOG_APP, __VA_ARGS__)
#define LOGE(...) OH_LOG_ERROR(LOG_APP, __VA_ARGS__)

extern "C" {
typedef int (*pl_transfer_active_fn)(void* ctx);
typedef void (*pl_transfer_progress_fn)(void* ctx, uint64_t sent, uint64_t total);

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
int pl_mobile_send_file(const char* host,
                        uint16_t companion_port,
                        uint16_t tunnel_file_port,
                        const uint8_t* host_certificate,
                        size_t host_certificate_len,
                        const uint8_t* client_certificate,
                        size_t client_certificate_len,
                        const uint8_t* client_key,
                        size_t client_key_len,
                        const char* device_name,
                        const char* path,
                        pl_transfer_active_fn active,
                        pl_transfer_progress_fn progress,
                        void* context,
                        char** error_out);
}

namespace {

std::mutex g_tunnelMutex;
std::unordered_map<int32_t, void*> g_tunnels;
int32_t g_nextHandle = 1;

std::mutex g_uploadMutex;
std::unordered_map<int32_t, std::shared_ptr<std::atomic<bool>>> g_uploadCancelFlags;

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

napi_value MakeSendFileResult(napi_env env, int32_t code, const std::string& error) {
    napi_value obj = nullptr;
    napi_create_object(env, &obj);
    napi_set_named_property(env, obj, "code", MakeInt32(env, code));
    napi_set_named_property(env, obj, "error", MakeString(env, error.c_str()));
    return obj;
}

struct StartInviteAsyncContext {
    napi_async_work work = nullptr;
    napi_deferred deferred = nullptr;
    std::string inviteUrl;
    std::vector<uint8_t> certPem;
    std::vector<uint8_t> keyPem;
    std::vector<uint8_t> pinnedDer;
    void* session = nullptr;
    std::string errorMsg;
};

void StartInviteExecute(napi_env /*env*/, void* data) {
    auto* ctx = static_cast<StartInviteAsyncContext*>(data);
    char* errOut = nullptr;
    ctx->session = pl_tunnel_start_invite(
        ctx->inviteUrl.c_str(),
        ctx->certPem.empty() ? nullptr : ctx->certPem.data(),
        ctx->certPem.size(),
        ctx->keyPem.empty() ? nullptr : ctx->keyPem.data(),
        ctx->keyPem.size(),
        ctx->pinnedDer.empty() ? nullptr : ctx->pinnedDer.data(),
        ctx->pinnedDer.size(),
        &errOut);
    if (errOut != nullptr) {
        ctx->errorMsg.assign(errOut);
        pl_tunnel_free_string(errOut);
    }
}

void StartInviteComplete(napi_env env, napi_status status, void* data) {
    auto* ctx = static_cast<StartInviteAsyncContext*>(data);
    int32_t handle = -1;
    if (!ctx->errorMsg.empty()) {
        LOGE("pl_tunnel_start_invite failed (len=%{public}zu): %{private}s",
             ctx->errorMsg.size(), ctx->errorMsg.c_str());
    }
    if (status == napi_ok && ctx->session != nullptr) {
        handle = InsertSession(ctx->session);
        ctx->session = nullptr;
        LOGI("tunnelStartInvite started async handle=%{public}d", handle);
    } else if (ctx->session != nullptr) {
        pl_tunnel_stop(ctx->session);
        ctx->session = nullptr;
    }

    napi_resolve_deferred(env, ctx->deferred, MakeInt32(env, handle));
    if (ctx->work != nullptr) {
        napi_delete_async_work(env, ctx->work);
    }
    delete ctx;
}

struct ProgressEvent {
    uint64_t sent;
    uint64_t total;
};

struct SendFileAsyncContext {
    napi_async_work work = nullptr;
    napi_deferred deferred = nullptr;
    napi_threadsafe_function progressTsfn = nullptr;
    std::string host;
    uint16_t companionPort = 0;
    uint16_t tunnelFilePort = 0;
    std::vector<uint8_t> hostCert;
    std::vector<uint8_t> clientCert;
    std::vector<uint8_t> clientKey;
    std::string deviceName;
    std::string filePath;
    int32_t taskId = 0;
    std::shared_ptr<std::atomic<bool>> cancelFlag;
    std::atomic<uint64_t> lastReportedBytes{0};
    int32_t rc = -1;
    std::string errorMsg;
};

void SendFileProgressCallJs(napi_env env, napi_value jsCallback, void* /*context*/, void* data) {
    auto* ev = static_cast<ProgressEvent*>(data);
    if (ev == nullptr) {
        return;
    }
    uint64_t sent = ev->sent;
    uint64_t total = ev->total;
    delete ev;
    if (env == nullptr || jsCallback == nullptr) {
        return;
    }
    napi_value argv[2] = { nullptr, nullptr };
    napi_create_double(env, static_cast<double>(sent), &argv[0]);
    napi_create_double(env, static_cast<double>(total), &argv[1]);
    napi_value undef = nullptr;
    napi_get_undefined(env, &undef);
    napi_value result = nullptr;
    napi_call_function(env, undef, jsCallback, 2, argv, &result);
}

int SendFileActiveCb(void* opaque) {
    auto* ctx = static_cast<SendFileAsyncContext*>(opaque);
    if (ctx != nullptr && ctx->cancelFlag && ctx->cancelFlag->load(std::memory_order_acquire)) {
        return 0;
    }
    return 1;
}

void SendFileProgressCb(void* opaque, uint64_t sent, uint64_t total) {
    auto* ctx = static_cast<SendFileAsyncContext*>(opaque);
    if (ctx == nullptr || ctx->progressTsfn == nullptr) {
        return;
    }
    constexpr uint64_t kMinStep = 65536;
    uint64_t prev = ctx->lastReportedBytes.load(std::memory_order_relaxed);
    if (sent > 0 && sent < total && sent >= prev && (sent - prev) < kMinStep) {
        return;
    }
    ctx->lastReportedBytes.store(sent, std::memory_order_relaxed);
    auto* ev = new ProgressEvent{ sent, total };
    if (napi_call_threadsafe_function(ctx->progressTsfn, ev, napi_tsfn_nonblocking) != napi_ok) {
        delete ev;
    }
}

void SendFileExecute(napi_env /*env*/, void* data) {
    auto* ctx = static_cast<SendFileAsyncContext*>(data);
    char* errOut = nullptr;
    ctx->rc = pl_mobile_send_file(
        ctx->host.c_str(),
        ctx->companionPort,
        ctx->tunnelFilePort,
        ctx->hostCert.empty() ? nullptr : ctx->hostCert.data(),
        ctx->hostCert.size(),
        ctx->clientCert.empty() ? nullptr : ctx->clientCert.data(),
        ctx->clientCert.size(),
        ctx->clientKey.empty() ? nullptr : ctx->clientKey.data(),
        ctx->clientKey.size(),
        ctx->deviceName.c_str(),
        ctx->filePath.c_str(),
        SendFileActiveCb,
        ctx->progressTsfn != nullptr ? SendFileProgressCb : nullptr,
        ctx,
        &errOut);
    if (errOut != nullptr) {
        ctx->errorMsg.assign(errOut);
        pl_tunnel_free_string(errOut);
    }
}

void SendFileComplete(napi_env env, napi_status status, void* data) {
    auto* ctx = static_cast<SendFileAsyncContext*>(data);
    if (ctx->taskId > 0) {
        std::lock_guard<std::mutex> lock(g_uploadMutex);
        auto it = g_uploadCancelFlags.find(ctx->taskId);
        if (it != g_uploadCancelFlags.end() && it->second == ctx->cancelFlag) {
            g_uploadCancelFlags.erase(it);
        }
    }
    if (ctx->progressTsfn != nullptr) {
        napi_release_threadsafe_function(ctx->progressTsfn, napi_tsfn_release);
        ctx->progressTsfn = nullptr;
    }
    int32_t code = (status == napi_ok) ? ctx->rc : -1;
    std::string err = (status == napi_ok)
        ? ctx->errorMsg
        : (ctx->errorMsg.empty() ? "File transfer cancelled." : ctx->errorMsg);
    if (code != 0 && !err.empty()) {
        LOGE("pl_mobile_send_file failed (code=%{public}d, len=%{public}zu): %{private}s",
             code, err.size(), err.c_str());
    } else if (code == 0) {
        LOGI("pl_mobile_send_file succeeded");
    }
    napi_resolve_deferred(env, ctx->deferred, MakeSendFileResult(env, code, err));
    if (ctx->work != nullptr) {
        napi_delete_async_work(env, ctx->work);
    }
    delete ctx;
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
    napi_deferred deferred = nullptr;
    napi_value promise = nullptr;
    if (napi_create_promise(env, &deferred, &promise) != napi_ok) {
        return MakeInt32(env, -1);
    }

    size_t argc = 4;
    napi_value args[4] = { nullptr, nullptr, nullptr, nullptr };
    if (napi_get_cb_info(env, info, &argc, args, nullptr, nullptr) != napi_ok || argc < 1) {
        napi_resolve_deferred(env, deferred, MakeInt32(env, -1));
        return promise;
    }

    auto* ctx = new StartInviteAsyncContext();
    ctx->deferred = deferred;
    if (!ExtractUtf8String(env, args[0], ctx->inviteUrl)) {
        delete ctx;
        napi_resolve_deferred(env, deferred, MakeInt32(env, -1));
        return promise;
    }

    // Support both:
    //   tunnelStartInvite(inviteUrl, localPort)
    //   tunnelStartInvite(inviteUrl, certPem, keyPem, pinnedDer?)
    if (argc >= 2) {
        napi_valuetype t1 = napi_undefined;
        napi_typeof(env, args[1], &t1);
        if (t1 != napi_number && t1 != napi_undefined && t1 != napi_null) {
            ExtractBytes(env, args[1], ctx->certPem);
            if (argc >= 3) {
                ExtractBytes(env, args[2], ctx->keyPem);
            }
            if (argc >= 4) {
                ExtractBytes(env, args[3], ctx->pinnedDer);
            }
        }
    }

    napi_value workName = MakeString(env, "PiuLinkTunnelStartInvite");
    if (napi_create_async_work(env, nullptr, workName, StartInviteExecute, StartInviteComplete, ctx, &ctx->work) != napi_ok ||
        napi_queue_async_work(env, ctx->work) != napi_ok) {
        if (ctx->work != nullptr) {
            napi_delete_async_work(env, ctx->work);
        }
        delete ctx;
        napi_resolve_deferred(env, deferred, MakeInt32(env, -1));
        return promise;
    }

    return promise;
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

napi_value TunnelNapi_SendFile(napi_env env, napi_callback_info info) {
    napi_deferred deferred = nullptr;
    napi_value promise = nullptr;
    if (napi_create_promise(env, &deferred, &promise) != napi_ok) {
        return MakeSendFileResult(env, -1, "Failed to create Promise");
    }

    size_t argc = 10;
    napi_value args[10] = { nullptr };
    if (napi_get_cb_info(env, info, &argc, args, nullptr, nullptr) != napi_ok || argc < 8) {
        napi_resolve_deferred(env, deferred, MakeSendFileResult(env, -1, "Invalid arguments for mobileSendFile"));
        return promise;
    }

    auto* ctx = new SendFileAsyncContext();
    ctx->deferred = deferred;

    int32_t companionPort = 0;
    int32_t tunnelFilePort = 0;
    if (!ExtractUtf8String(env, args[0], ctx->host) ||
        napi_get_value_int32(env, args[1], &companionPort) != napi_ok ||
        napi_get_value_int32(env, args[2], &tunnelFilePort) != napi_ok ||
        !ExtractBytes(env, args[3], ctx->hostCert) ||
        !ExtractBytes(env, args[4], ctx->clientCert) ||
        !ExtractBytes(env, args[5], ctx->clientKey) ||
        !ExtractUtf8String(env, args[6], ctx->deviceName) ||
        !ExtractUtf8String(env, args[7], ctx->filePath) ||
        companionPort < 0 || companionPort > 65535 ||
        tunnelFilePort < 0 || tunnelFilePort > 65535) {
        delete ctx;
        napi_resolve_deferred(env, deferred, MakeSendFileResult(env, -1, "Invalid parameters for mobileSendFile"));
        return promise;
    }

    ctx->companionPort = static_cast<uint16_t>(companionPort);
    ctx->tunnelFilePort = static_cast<uint16_t>(tunnelFilePort);
    ctx->cancelFlag = std::make_shared<std::atomic<bool>>(false);

    if (argc >= 9) {
        napi_valuetype t8 = napi_undefined;
        if (napi_typeof(env, args[8], &t8) == napi_ok && t8 == napi_number) {
            int32_t taskId = 0;
            if (napi_get_value_int32(env, args[8], &taskId) == napi_ok && taskId > 0) {
                ctx->taskId = taskId;
                std::lock_guard<std::mutex> lock(g_uploadMutex);
                g_uploadCancelFlags[taskId] = ctx->cancelFlag;
            }
        }
    }

    if (argc >= 10) {
        napi_valuetype t9 = napi_undefined;
        if (napi_typeof(env, args[9], &t9) == napi_ok && t9 == napi_function) {
            napi_value tsfnName = MakeString(env, "PiuLinkSendFileProgress");
            if (napi_create_threadsafe_function(
                    env,
                    args[9],
                    nullptr,
                    tsfnName,
                    0,
                    1,
                    nullptr,
                    nullptr,
                    nullptr,
                    SendFileProgressCallJs,
                    &ctx->progressTsfn) != napi_ok) {
                ctx->progressTsfn = nullptr;
            }
        }
    }

    napi_value workName = MakeString(env, "PiuLinkMobileSendFile");
    if (napi_create_async_work(env, nullptr, workName, SendFileExecute, SendFileComplete, ctx, &ctx->work) != napi_ok ||
        napi_queue_async_work(env, ctx->work) != napi_ok) {
        if (ctx->taskId > 0) {
            std::lock_guard<std::mutex> lock(g_uploadMutex);
            auto it = g_uploadCancelFlags.find(ctx->taskId);
            if (it != g_uploadCancelFlags.end() && it->second == ctx->cancelFlag) {
                g_uploadCancelFlags.erase(it);
            }
        }
        if (ctx->progressTsfn != nullptr) {
            napi_release_threadsafe_function(ctx->progressTsfn, napi_tsfn_abort);
        }
        if (ctx->work != nullptr) {
            napi_delete_async_work(env, ctx->work);
        }
        delete ctx;
        napi_resolve_deferred(env, deferred, MakeSendFileResult(env, -1, "Failed to schedule mobileSendFile work"));
        return promise;
    }

    return promise;
}

napi_value TunnelNapi_CancelSendFile(napi_env env, napi_callback_info info) {
    size_t argc = 1;
    napi_value args[1] = { nullptr };
    int32_t taskId = 0;
    if (napi_get_cb_info(env, info, &argc, args, nullptr, nullptr) != napi_ok ||
        argc < 1 || napi_get_value_int32(env, args[0], &taskId) != napi_ok || taskId <= 0) {
        return MakeBool(env, false);
    }

    std::lock_guard<std::mutex> lock(g_uploadMutex);
    auto it = g_uploadCancelFlags.find(taskId);
    if (it == g_uploadCancelFlags.end() || !it->second) {
        return MakeBool(env, false);
    }
    it->second->store(true, std::memory_order_release);
    LOGI("mobileCancelSendFile cancelled taskId=%{public}d", taskId);
    return MakeBool(env, true);
}

} // extern "C"
