//! macOS system output audio muting via Core Audio HAL.

use std::ffi::c_void;
use std::mem::size_of;
use std::ptr::NonNull;

use dictation_types::{AppError, AppResult};
use objc2_core_audio::{
    AudioObjectGetPropertyData, AudioObjectGetPropertyDataSize, AudioObjectHasProperty,
    AudioObjectID, AudioObjectIsPropertySettable, AudioObjectPropertyAddress,
    AudioObjectPropertyElement, AudioObjectPropertyScope, AudioObjectPropertySelector,
    AudioObjectSetPropertyData, kAudioDevicePropertyDeviceUID, kAudioDevicePropertyMute,
    kAudioDevicePropertyPreferredChannelsForStereo, kAudioDevicePropertyStreamConfiguration,
    kAudioDevicePropertyVolumeScalar, kAudioHardwareNoError,
    kAudioHardwarePropertyDefaultOutputDevice, kAudioHardwarePropertyDevices,
    kAudioObjectPropertyElementMain, kAudioObjectPropertyScopeGlobal,
    kAudioObjectPropertyScopeOutput, kAudioObjectSystemObject, kAudioObjectUnknown,
};
use objc2_core_audio_types::AudioBufferList;
use objc2_core_foundation::{CFRetained, CFString};

use crate::mute::{MuteControlSnapshot, OutputMuteSnapshot};

const BACKEND_NAME: &str = "coreaudio";
const SYSTEM_OBJECT: AudioObjectID = kAudioObjectSystemObject as AudioObjectID;
type OSStatus = i32;

fn address(
    selector: AudioObjectPropertySelector,
    scope: AudioObjectPropertyScope,
    element: AudioObjectPropertyElement,
) -> AudioObjectPropertyAddress {
    AudioObjectPropertyAddress {
        mSelector: selector,
        mScope: scope,
        mElement: element,
    }
}

fn has_settable_property(
    object_id: AudioObjectID,
    selector: AudioObjectPropertySelector,
    scope: AudioObjectPropertyScope,
    element: AudioObjectPropertyElement,
) -> bool {
    let prop = address(selector, scope, element);
    let present = unsafe { AudioObjectHasProperty(object_id, NonNull::from(&prop)) };
    if !present {
        return false;
    }
    let mut settable: u8 = 0;
    let status = unsafe {
        AudioObjectIsPropertySettable(
            object_id,
            NonNull::from(&prop),
            NonNull::from(&mut settable),
        )
    };
    status == kAudioHardwareNoError && settable != 0
}

fn get_property<T: Copy>(
    object_id: AudioObjectID,
    prop: &AudioObjectPropertyAddress,
    mut value: T,
) -> Result<T, OSStatus> {
    let mut size = size_of::<T>() as u32;
    let status = unsafe {
        AudioObjectGetPropertyData(
            object_id,
            NonNull::from(prop),
            0,
            std::ptr::null(),
            NonNull::from(&mut size),
            NonNull::from(&mut value).cast(),
        )
    };
    if status == kAudioHardwareNoError {
        Ok(value)
    } else {
        Err(status)
    }
}

fn set_property<T: Copy>(
    object_id: AudioObjectID,
    prop: &AudioObjectPropertyAddress,
    value: T,
) -> Result<(), OSStatus> {
    let status = unsafe {
        AudioObjectSetPropertyData(
            object_id,
            NonNull::from(prop),
            0,
            std::ptr::null(),
            size_of::<T>() as u32,
            NonNull::from(&value).cast::<c_void>(),
        )
    };
    if status == kAudioHardwareNoError {
        Ok(())
    } else {
        Err(status)
    }
}

fn default_output_device() -> AppResult<AudioObjectID> {
    let prop = address(
        kAudioHardwarePropertyDefaultOutputDevice,
        kAudioObjectPropertyScopeGlobal,
        kAudioObjectPropertyElementMain,
    );
    let device_id = get_property(SYSTEM_OBJECT, &prop, kAudioObjectUnknown).map_err(|status| {
        AppError::audio(format!(
            "Core Audio failed to read default output device (OSStatus {status})"
        ))
    })?;
    if device_id == kAudioObjectUnknown {
        return Err(AppError::audio(
            "Core Audio reported no default output device",
        ));
    }
    Ok(device_id)
}

fn device_uid(device_id: AudioObjectID) -> Option<String> {
    let prop = address(
        kAudioDevicePropertyDeviceUID,
        kAudioObjectPropertyScopeGlobal,
        kAudioObjectPropertyElementMain,
    );
    let mut raw: *const CFString = std::ptr::null();
    let mut size = size_of::<*const CFString>() as u32;
    let status = unsafe {
        AudioObjectGetPropertyData(
            device_id,
            NonNull::from(&prop),
            0,
            std::ptr::null(),
            NonNull::from(&mut size),
            NonNull::from(&mut raw).cast(),
        )
    };
    if status != kAudioHardwareNoError {
        return None;
    }
    let ptr = NonNull::new(raw.cast_mut())?;
    // SAFETY: `kAudioDevicePropertyDeviceUID` returns a +1 owned `CFString`.
    let uid = unsafe { CFRetained::from_raw(ptr) };
    let text = uid.to_string();
    (!text.is_empty()).then_some(text)
}

fn find_device_by_uid(target_uid: &str) -> Option<AudioObjectID> {
    let prop = address(
        kAudioHardwarePropertyDevices,
        kAudioObjectPropertyScopeGlobal,
        kAudioObjectPropertyElementMain,
    );
    let mut size: u32 = 0;
    let status = unsafe {
        AudioObjectGetPropertyDataSize(
            SYSTEM_OBJECT,
            NonNull::from(&prop),
            0,
            std::ptr::null(),
            NonNull::from(&mut size),
        )
    };
    let count = (size as usize) / size_of::<AudioObjectID>();
    if status != kAudioHardwareNoError || count == 0 {
        return None;
    }
    let mut devices = vec![kAudioObjectUnknown; count];
    let status = unsafe {
        AudioObjectGetPropertyData(
            SYSTEM_OBJECT,
            NonNull::from(&prop),
            0,
            std::ptr::null(),
            NonNull::from(&mut size),
            NonNull::new(devices.as_mut_ptr())?.cast(),
        )
    };
    if status != kAudioHardwareNoError {
        return None;
    }
    devices
        .into_iter()
        .find(|&id| id != kAudioObjectUnknown && device_uid(id).as_deref() == Some(target_uid))
}

fn resolve_device(target_uid: Option<&str>) -> AppResult<AudioObjectID> {
    if let Some(uid) = target_uid {
        if let Some(device_id) = find_device_by_uid(uid) {
            return Ok(device_id);
        }
        log::warn!(
            target: "audio::mute",
            "Recorded Core Audio output device UID '{uid}' is no longer connected; falling back to default output device"
        );
    }
    default_output_device()
}

fn output_channels(device_id: AudioObjectID) -> Vec<u32> {
    let stereo_prop = address(
        kAudioDevicePropertyPreferredChannelsForStereo,
        kAudioObjectPropertyScopeOutput,
        kAudioObjectPropertyElementMain,
    );
    if let Ok(pair) = get_property(device_id, &stereo_prop, [0_u32; 2]) {
        let channels: Vec<u32> = pair.into_iter().filter(|&ch| ch > 0).collect();
        if !channels.is_empty() {
            return channels;
        }
    }
    let config_prop = address(
        kAudioDevicePropertyStreamConfiguration,
        kAudioObjectPropertyScopeOutput,
        kAudioObjectPropertyElementMain,
    );
    let mut size: u32 = 0;
    let status = unsafe {
        AudioObjectGetPropertyDataSize(
            device_id,
            NonNull::from(&config_prop),
            0,
            std::ptr::null(),
            NonNull::from(&mut size),
        )
    };
    if status != kAudioHardwareNoError || (size as usize) < size_of::<AudioBufferList>() {
        return vec![1, 2];
    }
    let words = (size as usize).div_ceil(size_of::<u64>());
    let mut storage = vec![0_u64; words];
    let Some(ptr) = NonNull::new(storage.as_mut_ptr()) else {
        return vec![1, 2];
    };
    let status = unsafe {
        AudioObjectGetPropertyData(
            device_id,
            NonNull::from(&config_prop),
            0,
            std::ptr::null(),
            NonNull::from(&mut size),
            ptr.cast(),
        )
    };
    if status != kAudioHardwareNoError {
        return vec![1, 2];
    }
    // SAFETY: `storage` is 8-byte aligned and holds at least `size` bytes written by Core Audio.
    let list = unsafe { &*(storage.as_ptr().cast::<AudioBufferList>()) };
    let buffer_count = list.mNumberBuffers as usize;
    let buffers = unsafe { std::slice::from_raw_parts(list.mBuffers.as_ptr(), buffer_count) };
    let total: u32 = buffers.iter().map(|buf| buf.mNumberChannels).sum();
    if total == 0 {
        vec![1, 2]
    } else {
        (1..=total).collect()
    }
}

fn read_mute_switch(device_id: AudioObjectID, channels: &[u32]) -> AppResult<bool> {
    if channels.is_empty() {
        let prop = address(
            kAudioDevicePropertyMute,
            kAudioObjectPropertyScopeOutput,
            kAudioObjectPropertyElementMain,
        );
        let value = get_property(device_id, &prop, 0_u32).map_err(|status| {
            AppError::audio(format!(
                "Core Audio failed to read output mute state (OSStatus {status})"
            ))
        })?;
        return Ok(value != 0);
    }
    let mut all_muted = true;
    for &ch in channels {
        let prop = address(
            kAudioDevicePropertyMute,
            kAudioObjectPropertyScopeOutput,
            ch,
        );
        let value = get_property(device_id, &prop, 0_u32).map_err(|status| {
            AppError::audio(format!(
                "Core Audio failed to read output channel {ch} mute state (OSStatus {status})"
            ))
        })?;
        if value == 0 {
            all_muted = false;
        }
    }
    Ok(all_muted)
}

fn read_scalar_volumes(device_id: AudioObjectID, channels: &[u32]) -> AppResult<Vec<(u32, f32)>> {
    let mut out = Vec::with_capacity(channels.len());
    for &ch in channels {
        let prop = address(
            kAudioDevicePropertyVolumeScalar,
            kAudioObjectPropertyScopeOutput,
            ch,
        );
        let volume = get_property(device_id, &prop, 0.0_f32).map_err(|status| {
            AppError::audio(format!(
                "Core Audio failed to read output channel {ch} volume (OSStatus {status})"
            ))
        })?;
        out.push((ch, volume));
    }
    Ok(out)
}

fn settable_output_channels(
    device_id: AudioObjectID,
    selector: AudioObjectPropertySelector,
    candidates: &[u32],
) -> Vec<u32> {
    candidates
        .iter()
        .copied()
        .filter(|&ch| {
            has_settable_property(device_id, selector, kAudioObjectPropertyScopeOutput, ch)
        })
        .collect()
}

fn capture_device(device_id: AudioObjectID) -> AppResult<OutputMuteSnapshot> {
    let uid = device_uid(device_id);
    if has_settable_property(
        device_id,
        kAudioDevicePropertyMute,
        kAudioObjectPropertyScopeOutput,
        kAudioObjectPropertyElementMain,
    ) {
        let muted = read_mute_switch(device_id, &[])?;
        return Ok(OutputMuteSnapshot {
            backend: BACKEND_NAME.to_owned(),
            target_id: uid,
            control: MuteControlSnapshot::Switch {
                muted,
                channels: Vec::new(),
            },
        });
    }
    let candidates = output_channels(device_id);
    let mute_channels = settable_output_channels(device_id, kAudioDevicePropertyMute, &candidates);
    if !mute_channels.is_empty() {
        let muted = read_mute_switch(device_id, &mute_channels)?;
        return Ok(OutputMuteSnapshot {
            backend: BACKEND_NAME.to_owned(),
            target_id: uid,
            control: MuteControlSnapshot::Switch {
                muted,
                channels: mute_channels,
            },
        });
    }
    let volume_channels = if has_settable_property(
        device_id,
        kAudioDevicePropertyVolumeScalar,
        kAudioObjectPropertyScopeOutput,
        kAudioObjectPropertyElementMain,
    ) {
        vec![kAudioObjectPropertyElementMain]
    } else {
        settable_output_channels(device_id, kAudioDevicePropertyVolumeScalar, &candidates)
    };
    if !volume_channels.is_empty() {
        let volumes = read_scalar_volumes(device_id, &volume_channels)?;
        return Ok(OutputMuteSnapshot {
            backend: BACKEND_NAME.to_owned(),
            target_id: uid,
            control: MuteControlSnapshot::ScalarVolumes { channels: volumes },
        });
    }
    Err(AppError::unsupported(
        "Core Audio output device exposes neither a settable mute switch nor a settable volume control",
    ))
}

pub(crate) fn capture_current() -> AppResult<OutputMuteSnapshot> {
    let device_id = default_output_device()?;
    capture_device(device_id)
}

pub(crate) fn read_for(snapshot: &OutputMuteSnapshot) -> AppResult<OutputMuteSnapshot> {
    let device_id = resolve_device(snapshot.target_id.as_deref())?;
    let uid = device_uid(device_id);
    match &snapshot.control {
        MuteControlSnapshot::Switch { channels, .. } => {
            let muted = read_mute_switch(device_id, channels)?;
            Ok(OutputMuteSnapshot {
                backend: BACKEND_NAME.to_owned(),
                target_id: uid,
                control: MuteControlSnapshot::Switch {
                    muted,
                    channels: channels.clone(),
                },
            })
        }
        MuteControlSnapshot::ScalarVolumes { channels } => {
            let indices: Vec<u32> = channels.iter().map(|&(ch, _)| ch).collect();
            let current = read_scalar_volumes(device_id, &indices)?;
            Ok(OutputMuteSnapshot {
                backend: BACKEND_NAME.to_owned(),
                target_id: uid,
                control: MuteControlSnapshot::ScalarVolumes { channels: current },
            })
        }
        MuteControlSnapshot::IntegerVolumes { .. } => capture_device(device_id),
    }
}

fn write_control(snapshot: &OutputMuteSnapshot, silence: bool) -> AppResult<()> {
    let device_id = resolve_device(snapshot.target_id.as_deref())?;
    let action = if silence { "mute" } else { "restore" };
    match &snapshot.control {
        MuteControlSnapshot::Switch { muted, channels } => {
            let value = u32::from(silence || *muted);
            let fallback = [kAudioObjectPropertyElementMain];
            let elements: &[u32] = if channels.is_empty() {
                &fallback
            } else {
                channels
            };
            for &ch in elements {
                let prop = address(
                    kAudioDevicePropertyMute,
                    kAudioObjectPropertyScopeOutput,
                    ch,
                );
                set_property(device_id, &prop, value).map_err(|status| {
                    AppError::audio(format!(
                        "Core Audio failed to {action} output element {ch} mute state (OSStatus {status})"
                    ))
                })?;
            }
            Ok(())
        }
        MuteControlSnapshot::ScalarVolumes { channels } => {
            for &(ch, original) in channels {
                let target = if silence { 0.0_f32 } else { original };
                let prop = address(
                    kAudioDevicePropertyVolumeScalar,
                    kAudioObjectPropertyScopeOutput,
                    ch,
                );
                set_property(device_id, &prop, target).map_err(|status| {
                    AppError::audio(format!(
                        "Core Audio failed to {action} output channel {ch} volume (OSStatus {status})"
                    ))
                })?;
            }
            Ok(())
        }
        MuteControlSnapshot::IntegerVolumes { .. } => Err(AppError::validation(
            "Core Audio does not use integer mixer volume snapshots",
        )),
    }
}

pub(crate) fn apply_mute(snapshot: &OutputMuteSnapshot) -> AppResult<()> {
    write_control(snapshot, true)
}

pub(crate) fn restore(snapshot: &OutputMuteSnapshot) -> AppResult<()> {
    write_control(snapshot, false)
}
