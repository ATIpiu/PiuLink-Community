#include <cstdint>
#include <iostream>
#include <sstream>
#include "nvEncodeAPI.h"
struct Driver {
    bool fail{}, idr{};
    NVENCSTATUS nvEncReconfigureEncoder(void*, NV_ENC_RECONFIGURE_PARAMS* p) {
        if (fail) return NV_ENC_ERR_INVALID_PARAM;
        idr = p->forceIDR && p->resetEncoder;
        return NV_ENC_SUCCESS;
    }
};
struct nvenc_base {
    NV_ENC_CONFIG saved_config{};
    NV_ENC_INITIALIZE_PARAMS saved_init{};
    void* encoder = this;
    Driver* nvenc;
    struct { void applied(uint32_t) {} } content_rate_controller;
    bool nvenc_failed(NVENCSTATUS status) { return status != NV_ENC_SUCCESS; }
    bool apply_bitrate(uint32_t);
};
static std::ostringstream log_text;
#define BOOST_LOG(level) log_text
#include "apply.inc"
int main(int argc, char** argv) {
    if (argc!=5) return 2;
    Driver driver; nvenc_base e; e.nvenc=&driver;
    e.saved_init.frameRateNum=60;
    e.saved_config.rcParams.averageBitRate=std::stoul(argv[2])*1000;
    e.saved_config.rcParams.vbvBufferSize=e.saved_config.rcParams.averageBitRate/60;
    auto step=[&](uint32_t target,bool fail){
        driver.fail=fail;driver.idr=false;
        const bool ok=e.apply_bitrate(target);
        std::cout << ok << ' ' << e.saved_config.rcParams.averageBitRate << ' '
                  << e.saved_config.rcParams.vbvBufferSize << ' ' << driver.idr << '\n';
    };
    step(std::stoul(argv[3]),std::string(argv[4])=="1");step(6000,false);
}
