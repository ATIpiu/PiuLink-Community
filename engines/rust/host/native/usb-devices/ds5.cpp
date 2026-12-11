#include "ds5.h"
#include "ds5_vectors.h"
#include "src/ds5/button_map.h"
#include <algorithm>
#include <string>
using virtual_usb::control_result;

namespace {
constexpr uint8_t device_desc[] = {18,1,0,2,0,0,0,64,0x4c,0x05,0xe6,0x0c,0,1,1,2,3,1};
constexpr uint8_t hid_desc[] = {9,0x21,0x11,0x01,0,1,0x22,uint8_t(sizeof(hid_report)),uint8_t(sizeof(hid_report)>>8)};
std::vector<uint8_t> configuration() {
    std::vector<uint8_t> data{9,2,41,0,1,1,0,0x80,50, 9,4,0,0,2,3,0,0,0};
    data.insert(data.end(),std::begin(hid_desc),std::end(hid_desc));
    data.insert(data.end(),{7,5,0x84,3,64,0,4, 7,5,0x03,3,64,0,4});
    return data;
}
std::vector<uint8_t> string_desc(std::string text) {
    std::vector<uint8_t> data{uint8_t(2 + 2*text.size()),3};
    for (char ch:text) { data.push_back(uint8_t(ch)); data.push_back(0); }
    return data;
}
template <size_t N> std::vector<uint8_t> copy_bytes(const uint8_t (&a)[N]) { return {a,a+N}; }
}
namespace piulink {
dualsense::dualsense(unsigned slot):slot_(slot) {
    id_.vendor_id=0x054c; id_.product_id=0x0ce6; id_.device_bcd=0x0100;
    id_.speed=virtual_usb::bus_speed::full; id_.interfaces={{3,0,0}};
    state_.struct_size=sizeof(state_); state_.abi=ALK_DS5_CORE_ABI_VERSION;
    pad(0,0,0,0,0,0,0);
}
void dualsense::pad(uint32_t flags,uint8_t lt,uint8_t rt,int16_t lx,int16_t ly,int16_t rx,int16_t ry) {
    std::lock_guard guard(lock_);
    auto axis=[](int32_t value){ return uint8_t((value+32768)>>8); };
    state_.buttons=ds5::button_map::buttons(flags,lt,rt); state_.hat=ds5::button_map::hat(flags);
    state_.left_trigger=lt; state_.right_trigger=rt;
    state_.left_x=axis(lx); state_.right_x=axis(rx); state_.left_y=255-axis(ly); state_.right_y=255-axis(ry);
}
void dualsense::bus_reset() {
    std::lock_guard guard(lock_); configured_=false; pending_feedback_=false; feedback_={};
}
bool dualsense::feedback(uint8_t output[5]) {
    std::lock_guard guard(lock_);
    if (!pending_feedback_) return false;
    std::copy(feedback_.begin(),feedback_.end(),output); pending_feedback_=false; return true;
}
control_result dualsense::interrupt(uint32_t ep,bool input,std::span<const uint8_t> bytes) {
    std::lock_guard guard(lock_);
    if (!configured_ || !has_interrupt(ep,input)) return control_result::stalled();
    if (input) {
        ++state_.sequence;
        std::vector<uint8_t> report(ALK_DS5_USB_INPUT_REPORT_BYTES);
        size_t length=0;
        if (alk_ds5_build_input_report(&state_,report.data(),report.size(),&length)!=ALK_DS5_OK) return control_result::stalled();
        report.resize(length); return control_result::ok(std::move(report));
    }
    AlkDs5Feedback update{}; update.struct_size=sizeof(update); update.abi=ALK_DS5_CORE_ABI_VERSION;
    if (alk_ds5_parse_output_report_ex(bytes.data(),bytes.size(),&update)!=ALK_DS5_OK) return control_result::stalled();
    if ((update.valid_flag0 & 1) || (update.valid_flag2 & 4)) {
        feedback_[0]=update.motor_right; feedback_[1]=update.motor_left; pending_feedback_=true;
    }
    if (update.valid_flag1 & 4) {
        std::copy_n(update.lightbar_rgb,3,feedback_.begin()+2); pending_feedback_=true;
    }
    return control_result::ok();
}
control_result dualsense::control(const virtual_usb::setup_packet &q,std::span<const uint8_t> payload) {
    std::vector<uint8_t> out;
    const unsigned kind=q.value>>8, index=q.value&255;
    if (q.type()==0 && q.request==6 && q.device_to_host()) {
        switch(kind) {
        case 1: out=copy_bytes(device_desc); break;
        case 2: out=configuration(); break;
        case 3:
            switch(index) {
            case 0: out={4,3,9,4}; break;
            case 1: out=string_desc("Sony Interactive Entertainment"); break;
            case 2: out=string_desc("DualSense Wireless Controller"); break;
            case 3: out=string_desc("PIULINKDS5-"+std::to_string(slot_)); break;
            default: return control_result::stalled();
            } break;
        case 0x21: out=copy_bytes(hid_desc); break;
        case 0x22: out=copy_bytes(hid_report); break;
        default: return control_result::stalled();
        }
    } else if (q.type()==0 && q.request==9 && !q.device_to_host() && q.value<=1) {
        std::lock_guard guard(lock_); configured_=q.value==1;
    } else if (q.type()==0 && q.request==8 && q.device_to_host()) {
        std::lock_guard guard(lock_); out={uint8_t(configured_)};
    } else if (q.type()==0 && q.request==0 && q.device_to_host()) out={0,0};
    else if (q.type()==0 && q.request==10 && q.device_to_host()) out={0};
    else if (q.type()==0 && !q.device_to_host() && (q.request==5 || (q.request==11 && q.value==0) || (q.request==1 && q.value==0))) {}
    else if (q.type()==1 && q.request==1 && q.device_to_host() && kind==3) {
        if (index==5) out=copy_bytes(calibration);
        else if (index==0x20) out=copy_bytes(firmware);
        else if (index==9) { out.resize(20); out[0]=9;out[1]=uint8_t(slot_+1);out[6]=0x02; }
        else return control_result::stalled();
    } else if (q.type()==1 && q.request==9 && !q.device_to_host() && kind==2) {
        return interrupt(3,false,payload);
    } else if (q.type()==1 && !q.device_to_host() && (q.request==10 || q.request==11)) {}
    else return control_result::stalled();
    if(out.size()>q.length) out.resize(q.length);
    return control_result::ok(std::move(out));
}
}
