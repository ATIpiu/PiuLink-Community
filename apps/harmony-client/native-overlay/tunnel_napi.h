/*
 * PiuLink for HarmonyOS - Native P2P Tunnel NAPI Bridge
 */

#ifndef PIULINK_TUNNEL_NAPI_H
#define PIULINK_TUNNEL_NAPI_H

#include <napi/native_api.h>

#ifdef __cplusplus
extern "C" {
#endif

napi_value TunnelNapi_StartJson(napi_env env, napi_callback_info info);
napi_value TunnelNapi_StartInvite(napi_env env, napi_callback_info info);
napi_value TunnelNapi_Alive(napi_env env, napi_callback_info info);
napi_value TunnelNapi_PeerAddress(napi_env env, napi_callback_info info);
napi_value TunnelNapi_StatsJson(napi_env env, napi_callback_info info);
napi_value TunnelNapi_FileTransferPort(napi_env env, napi_callback_info info);
napi_value TunnelNapi_Stop(napi_env env, napi_callback_info info);
napi_value TunnelNapi_SendFile(napi_env env, napi_callback_info info);
napi_value TunnelNapi_CancelSendFile(napi_env env, napi_callback_info info);

#ifdef __cplusplus
}
#endif

#endif // PIULINK_TUNNEL_NAPI_H
