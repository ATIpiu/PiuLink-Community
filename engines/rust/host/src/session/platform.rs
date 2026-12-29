use anyhow::Result;
use std::sync::Mutex;

pub(crate) struct NvidiaProfiles {
    high_power: bool,
    global_dxgi: bool,
    global: Mutex<Option<crate::nvprefs::GlobalProfile>>,
}

fn is_missing_nvapi_dll(error: &anyhow::Error) -> bool {
    error.chain().any(|cause| {
        cause
            .downcast_ref::<std::io::Error>()
            .and_then(std::io::Error::raw_os_error)
            == Some(126)
    })
}

impl NvidiaProfiles {
    pub(crate) fn start(high_power: bool, global_dxgi: bool) -> Self {
        let profiles = Self {
            high_power,
            global_dxgi,
            global: Mutex::new(None),
        };
        profiles.refresh();
        profiles
    }

    fn refresh(&self) {
        if let Err(error) = crate::nvprefs::configure_application(self.high_power) {
            if !is_missing_nvapi_dll(&error) {
                eprintln!("NVIDIA application profile: {error:#}");
            }
        }
        if let Err(error) = crate::nvprefs::GlobalProfile::refresh(
            &mut self.global.lock().unwrap(),
            self.global_dxgi,
        ) {
            if !is_missing_nvapi_dll(&error) {
                eprintln!("NVIDIA global profile: {error:#}");
            }
        }
    }

    pub(super) fn restore(&self) -> Result<()> {
        if let Some(mut profile) = self.global.lock().unwrap().take() {
            profile.finish()?;
        }
        Ok(())
    }
}

#[derive(Default)]
pub(super) struct WindowsSessionSettings {
    pub(super) nvidia: Option<NvidiaProfiles>,
    pub(super) platform: crate::stream_platform::Shared,
}

impl WindowsSessionSettings {
    pub(super) fn begin(&self) -> Option<crate::stream_platform::Lease> {
        if let Some(nvidia) = &self.nvidia {
            nvidia.refresh();
        }
        match self.platform.acquire() {
            Ok(lease) => Some(lease),
            Err(error) => {
                eprintln!("Session Windows platform settings: {error}");
                None
            }
        }
    }
}
