    struct Submission {
      nvenc_base &engine;
      NVENCSTATUS status = NV_ENC_SUCCESS;
      uint32_t applied_bps = 0;
    } submission {*this};

    const bool accepted = content_rate_controller.change(change, kbps, saved_config.rcParams.averageBitRate,
        saved_config.rcParams.vbvBufferSize, encoder && saved_init.frameRateNum, &submission,
        [](void *opaque, uint32_t bps, uint32_t vbv) noexcept {
          auto &update = *static_cast<Submission *>(opaque);
          auto &self = update.engine;
          auto candidate = self.saved_config;
          candidate.rcParams.averageBitRate = bps;
          candidate.rcParams.maxBitRate = bps;
          candidate.rcParams.vbvBufferSize = vbv;
          NV_ENC_RECONFIGURE_PARAMS params {NV_ENC_RECONFIGURE_PARAMS_VER};
          params.reInitEncodeParams = self.saved_init;
          params.reInitEncodeParams.encodeConfig = &candidate;
          params.resetEncoder = 1;
          params.forceIDR = 1;
          update.status = self.nvenc->nvEncReconfigureEncoder(self.encoder, &params);
          if (update.status != NV_ENC_SUCCESS) return false;
          self.saved_config = candidate;
          update.applied_bps = bps;
          return true;
        });
    if (submission.status != NV_ENC_SUCCESS) nvenc_failed(submission.status);
    if (submission.applied_bps) {
      BOOST_LOG(info) << "PiuLink live bitrate applied: " << submission.applied_bps / 1000 << " Kbps";
    }
    return accepted;
