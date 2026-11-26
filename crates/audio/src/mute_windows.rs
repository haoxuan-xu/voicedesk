//! Windows system output audio muting via WASAPI Endpoint Volume COM interfaces.

use dictation_types::{AppError, AppResult};
use windows::Win32::Foundation::RPC_E_CHANGED_MODE;
use windows::Win32::Media::Audio::Endpoints::IAudioEndpointVolume;
use windows::Win32::Media::Audio::{
    IMMDevice, IMMDeviceEnumerator, MMDeviceEnumerator, eConsole, eRender,
};
use windows::Win32::System::Com::{
    CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree,
    CoUninitialize,
};
use windows::core::PCWSTR;

use crate::mute::{MuteControlSnapshot, OutputMuteSnapshot};

const BACKEND_NAME: &str = "wasapi";

struct ComGuard {
    should_uninit: bool,
}

impl ComGuard {
    fn init() -> AppResult<Self> {
        let hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        if hr.is_ok() {
            return Ok(Self {
                should_uninit: true,
            });
        }
        if hr == RPC_E_CHANGED_MODE {
            return Ok(Self {
                should_uninit: false,
            });
        }
        Err(AppError::audio(format!(
            "WASAPI failed to initialize COM ({hr:?})"
        )))
    }
}

impl Drop for ComGuard {
    fn drop(&mut self) {
        if self.should_uninit {
            unsafe {
                CoUninitialize();
            }
        }
    }
}

fn enumerator() -> AppResult<IMMDeviceEnumerator> {
    unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) }.map_err(|error| {
        AppError::audio(format!(
            "WASAPI failed to create MMDeviceEnumerator: {error}"
        ))
    })
}

fn device_id(device: &IMMDevice) -> Option<String> {
    let raw = unsafe { device.GetId() }.ok()?;
    let text = unsafe { raw.to_string() }.ok();
    unsafe { CoTaskMemFree(Some(raw.0.cast())) };
    text.filter(|value| !value.is_empty())
}

fn resolve_device(
    enumerator: &IMMDeviceEnumerator,
    target_id: Option<&str>,
) -> AppResult<IMMDevice> {
    if let Some(id) = target_id {
        let wide: Vec<u16> = id.encode_utf16().chain(std::iter::once(0)).collect();
        match unsafe { enumerator.GetDevice(PCWSTR(wide.as_ptr())) } {
            Ok(device) => return Ok(device),
            Err(error) => {
                log::warn!(
                    target: "audio::mute",
                    "Recorded WASAPI output endpoint '{id}' is no longer available ({error}); falling back to default output endpoint"
                );
            }
        }
    }
    unsafe { enumerator.GetDefaultAudioEndpoint(eRender, eConsole) }.map_err(|error| {
        AppError::audio(format!(
            "WASAPI failed to get default render audio endpoint: {error}"
        ))
    })
}

fn endpoint_volume(device: &IMMDevice) -> AppResult<IAudioEndpointVolume> {
    unsafe { device.Activate::<IAudioEndpointVolume>(CLSCTX_ALL, None) }.map_err(|error| {
        AppError::audio(format!(
            "WASAPI failed to activate IAudioEndpointVolume: {error}"
        ))
    })
}

fn capture_device(device: &IMMDevice) -> AppResult<OutputMuteSnapshot> {
    let volume = endpoint_volume(device)?;
    let id = device_id(device);
    match unsafe { volume.GetMute() } {
        Ok(muted) => Ok(OutputMuteSnapshot {
            backend: BACKEND_NAME.to_owned(),
            target_id: id,
            control: MuteControlSnapshot::Switch {
                muted: muted.as_bool(),
                channels: Vec::new(),
            },
        }),
        Err(mute_error) => {
            log::warn!(
                target: "audio::mute",
                "WASAPI GetMute failed ({mute_error}); falling back to master scalar volume"
            );
            let scalar = unsafe { volume.GetMasterVolumeLevelScalar() }.map_err(|error| {
                AppError::audio(format!(
                    "WASAPI failed to read master scalar volume: {error}"
                ))
            })?;
            Ok(OutputMuteSnapshot {
                backend: BACKEND_NAME.to_owned(),
                target_id: id,
                control: MuteControlSnapshot::ScalarVolumes {
                    channels: vec![(0, scalar)],
                },
            })
        }
    }
}

pub(crate) fn capture_current() -> AppResult<OutputMuteSnapshot> {
    let _com = ComGuard::init()?;
    let enumerator = enumerator()?;
    let device = resolve_device(&enumerator, None)?;
    capture_device(&device)
}

pub(crate) fn read_for(snapshot: &OutputMuteSnapshot) -> AppResult<OutputMuteSnapshot> {
    let _com = ComGuard::init()?;
    let enumerator = enumerator()?;
    let device = resolve_device(&enumerator, snapshot.target_id.as_deref())?;
    let volume = endpoint_volume(&device)?;
    let id = device_id(&device);
    match &snapshot.control {
        MuteControlSnapshot::Switch { .. } => {
            let muted = unsafe { volume.GetMute() }.map_err(|error| {
                AppError::audio(format!(
                    "WASAPI failed to read endpoint mute state: {error}"
                ))
            })?;
            Ok(OutputMuteSnapshot {
                backend: BACKEND_NAME.to_owned(),
                target_id: id,
                control: MuteControlSnapshot::Switch {
                    muted: muted.as_bool(),
                    channels: Vec::new(),
                },
            })
        }
        MuteControlSnapshot::ScalarVolumes { .. } => {
            let scalar = unsafe { volume.GetMasterVolumeLevelScalar() }.map_err(|error| {
                AppError::audio(format!(
                    "WASAPI failed to read master scalar volume: {error}"
                ))
            })?;
            Ok(OutputMuteSnapshot {
                backend: BACKEND_NAME.to_owned(),
                target_id: id,
                control: MuteControlSnapshot::ScalarVolumes {
                    channels: vec![(0, scalar)],
                },
            })
        }
        MuteControlSnapshot::IntegerVolumes { .. } => capture_device(&device),
    }
}

pub(crate) fn apply_mute(snapshot: &OutputMuteSnapshot) -> AppResult<()> {
    let _com = ComGuard::init()?;
    let enumerator = enumerator()?;
    let device = resolve_device(&enumerator, snapshot.target_id.as_deref())?;
    let volume = endpoint_volume(&device)?;
    match &snapshot.control {
        MuteControlSnapshot::Switch { .. } => unsafe { volume.SetMute(true, std::ptr::null()) }
            .map_err(|error| {
                AppError::audio(format!("WASAPI failed to mute output endpoint: {error}"))
            }),
        MuteControlSnapshot::ScalarVolumes { .. } => {
            unsafe { volume.SetMasterVolumeLevelScalar(0.0, std::ptr::null()) }.map_err(|error| {
                AppError::audio(format!(
                    "WASAPI failed to set master scalar volume to 0: {error}"
                ))
            })
        }
        MuteControlSnapshot::IntegerVolumes { .. } => Err(AppError::validation(
            "WASAPI does not use integer mixer volume snapshots",
        )),
    }
}

pub(crate) fn restore(snapshot: &OutputMuteSnapshot) -> AppResult<()> {
    let _com = ComGuard::init()?;
    let enumerator = enumerator()?;
    let device = resolve_device(&enumerator, snapshot.target_id.as_deref())?;
    let volume = endpoint_volume(&device)?;
    match &snapshot.control {
        MuteControlSnapshot::Switch { muted, .. } => {
            unsafe { volume.SetMute(*muted, std::ptr::null()) }.map_err(|error| {
                AppError::audio(format!(
                    "WASAPI failed to restore output endpoint mute state: {error}"
                ))
            })
        }
        MuteControlSnapshot::ScalarVolumes { channels } => {
            let original = channels.first().map_or(1.0, |&(_, v)| v.clamp(0.0, 1.0));
            unsafe { volume.SetMasterVolumeLevelScalar(original, std::ptr::null()) }.map_err(
                |error| {
                    AppError::audio(format!(
                        "WASAPI failed to restore master scalar volume: {error}"
                    ))
                },
            )
        }
        MuteControlSnapshot::IntegerVolumes { .. } => Err(AppError::validation(
            "WASAPI does not use integer mixer volume snapshots",
        )),
    }
}
