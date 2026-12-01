#include <cstdint>
#include <iostream>
#include <optional>
#include <string>

using NvAPI_Status = int;
using NvDRSProfileHandle = void *;
constexpr NvAPI_Status NVAPI_OK = 0;
constexpr NvAPI_Status NVAPI_SETTING_NOT_FOUND = -160;
constexpr NvAPI_Status NVAPI_INVALID_ARGUMENT = -5;
constexpr std::uint32_t NVDRS_SETTING_VER1 = 1;
constexpr std::uint32_t NVDRS_SETTING_VER = NVDRS_SETTING_VER1;
constexpr std::uint32_t NVDRS_CURRENT_PROFILE_LOCATION = 0;
constexpr std::uint32_t NVDRS_DWORD_TYPE = 0;
constexpr std::uint32_t PREFERRED_PSTATE_ID = 0x1057EB71;
constexpr std::uint32_t PREFERRED_PSTATE_PREFER_MAX = 1;
constexpr std::uint32_t OGL_CPL_PREFER_DXPRESENT_ID = 0x20D690F8;
constexpr std::uint32_t OGL_CPL_PREFER_DXPRESENT_PREFER_ENABLED = 1;
constexpr auto sunshine_application_path = L"PiuLink.Engine.exe";

struct NVDRS_SETTING {
  std::uint32_t version, settingId, settingType, settingLocation, u32CurrentValue;
};

struct Swapchain {
  std::uint32_t our_value;
  std::optional<std::uint32_t> undo_value;
};

struct Undo {
  std::optional<Swapchain> swapchain;

  const auto &get_opengl_swapchain() const {
    return swapchain;
  }

  void set_opengl_swapchain(std::uint32_t current, std::optional<std::uint32_t> original) {
    swapchain = Swapchain {current, original};
  }
};
using undo_data_t = Undo;

struct Options {
  bool sunshine_high_power_mode;
  bool opengl_vulkan_on_dxgi;
};

static Options options;
static NvAPI_Status lookup;
static NVDRS_SETTING effective;
static std::string action = "Keep";
static void *session_handle = nullptr;

Options get_nvprefs_options() { return options; }
void info_message(const std::string &) {}
void info_message(const std::wstring &) {}
void error_message(const std::string &) {}
void nvapi_error_message(NvAPI_Status) {}

NvAPI_Status NvAPI_DRS_GetBaseProfile(void *, NvDRSProfileHandle *) {
  return NVAPI_OK;
}

NvAPI_Status NvAPI_DRS_GetSetting(void *, NvDRSProfileHandle, std::uint32_t, NVDRS_SETTING *setting) {
  *setting = effective;
  return lookup;
}

NvAPI_Status NvAPI_DRS_SetSetting(void *, NvDRSProfileHandle, NVDRS_SETTING *setting) {
  action = "Set:" + std::to_string(setting->u32CurrentValue);
  return NVAPI_OK;
}

NvAPI_Status NvAPI_DRS_DeleteProfileSetting(void *, NvDRSProfileHandle, std::uint32_t) {
  action = "Remove";
  return NVAPI_OK;
}

bool original_power() {
  bool modified = false;
  NvDRSProfileHandle profile_handle = nullptr;
  NvAPI_Status status;
#include "original_power.inc"
}

bool original_global(std::optional<Undo> &undo_data) {
  NvAPI_Status status;
#include "original_global.inc"
}

bool original_restore(const Undo &undo_data) {
  #include "original_restore.inc"
}

int main(int argc, char **argv) {
  if (argc != 6) return 2;
  const std::string mode = argv[1];
  const bool enabled = std::string(argv[2]) == "1";
  const std::string location = argv[3];
  lookup = location == "missing" ? NVAPI_SETTING_NOT_FOUND :
           location == "error" ? NVAPI_INVALID_ARGUMENT : NVAPI_OK;
  effective.settingLocation = location == "local" ? NVDRS_CURRENT_PROFILE_LOCATION : 2;
  effective.u32CurrentValue = std::stoul(argv[4]);
  const std::string previous = argv[5];
  options.sunshine_high_power_mode = enabled;
  options.opengl_vulkan_on_dxgi = enabled;
  Undo undo {};
  if (enabled) {
    undo.swapchain = Swapchain {1, std::nullopt};
    if (previous != "none") undo.swapchain->undo_value = std::stoul(previous);
  }
  std::optional<Undo> snapshot;
  const bool accepted = mode == "power" ? original_power() :
      mode == "global" ? original_global(snapshot) : original_restore(undo);
  if (snapshot && snapshot->swapchain) {
    const auto value = snapshot->swapchain->undo_value;
    action += value ? ":" + std::to_string(*value) : ":none";
  }
  std::cout << (accepted ? action : "Error") << '\n';
}
