#pragma once
#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

uint8_t pl_block_readiness(uint32_t total, uint32_t needed, uint32_t pending,
                           uint32_t missing, bool reported, bool reordered);
int32_t pl_video_recover(uint8_t *const *shards, const uint8_t *marks,
                         uint32_t data, uint32_t parity, uint32_t bytes);
int32_t pl_audio_recover(uint8_t *const *shards, const uint8_t *marks, uint32_t bytes);

/* Cross-platform Client Identity & Host XML */
typedef struct {
    uint8_t pem[4096];
    uint8_t pkcs8[4096];
    size_t pem_len;
    size_t pkcs8_len;
} PlIdentityBytes;

bool pl_android_generate_client_identity(const char *not_before, const char *not_after,
                                         PlIdentityBytes *output);

/* Cross-platform P2P Direct Tunnel & Block-Delta Updater */
uint64_t pl_tunnel_start(const char *invite, const char *local_ip, uint64_t network_handle,
                         char **error_out);
int32_t pl_tunnel_alive(uint64_t handle);
char *pl_tunnel_peer_address(uint64_t handle);
int32_t pl_tunnel_file_port(uint64_t handle);
char *pl_tunnel_stats_json(uint64_t handle);
void pl_tunnel_stop(uint64_t handle);
char *pl_tunnel_check_update(const char *manifest_url, const char *installed_version,
                             const char *channel, char **error_out);
char *pl_tunnel_prepare_update(const char *manifest_url, const char *confirmed_version,
                               const char *confirmed_sha256, const char *current_package_path,
                               const char *output_path, char **error_out);
uint64_t pl_tunnel_mobile_start(const char *invite, uint64_t network_handle, char **error_out);
char *pl_tunnel_mobile_access_invite_json(const char *invite, char **error_out);
char *pl_tunnel_mobile_access_device_id(const char *storage_dir, char **error_out);
char *pl_tunnel_mobile_access_request(const char *storage_dir, const char *invite,
                                      const char *client_name, const char *password,
                                      int32_t remember_device, uint64_t network_handle,
                                      char **error_out);
int32_t pl_tunnel_mobile_access_has_grant(const char *storage_dir, const char *host_id);
void pl_tunnel_mobile_access_forget_grant(const char *storage_dir, const char *host_id);
int32_t pl_tunnel_mobile_prepare_desktop(const char *peer_host, int32_t https_port,
                                         const uint8_t *server_cert_der, size_t server_cert_len,
                                         const uint8_t *client_cert_pem, size_t client_cert_len,
                                         const uint8_t *client_key_der, size_t client_key_len,
                                         int32_t width, int32_t height, int32_t fps,
                                         int32_t scale_percent, uint64_t network_handle,
                                         char **error_out);
void pl_tunnel_free_string(char *ptr);
