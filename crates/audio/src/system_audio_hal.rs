//! Core Audio HAL property helpers, dynamic macOS 14.2 tap symbol lookup, and
//! tap/aggregate-device descriptor construction.

use std::ffi::{CStr, c_void};
use std::mem::{size_of, transmute};
use std::ptr::{NonNull, addr_of};
use std::sync::OnceLock;

use dictation_types::{AppError, AppResult};
use objc2::AnyThread;
use objc2::rc::Retained;
use objc2::runtime::AnyClass;
use objc2_core_audio::{
    AudioObjectGetPropertyData, AudioObjectGetPropertyDataSize, AudioObjectID,
    AudioObjectPropertyAddress, AudioObjectPropertyScope, AudioObjectPropertySelector,
    CATapDescription, CATapMuteBehavior, kAudioAggregateDeviceIsPrivateKey,
    kAudioAggregateDeviceIsStackedKey, kAudioAggregateDeviceNameKey,
    kAudioAggregateDeviceTapAutoStartKey, kAudioAggregateDeviceTapListKey,
    kAudioAggregateDeviceUIDKey, kAudioDevicePropertyNominalSampleRate,
    kAudioDevicePropertyStreams, kAudioHardwareNoError, kAudioHardwarePropertyDefaultOutputDevice,
    kAudioHardwarePropertyTranslatePIDToProcessObject, kAudioObjectPropertyElementMain,
    kAudioObjectPropertyScopeGlobal, kAudioObjectPropertyScopeInput, kAudioObjectSystemObject,
    kAudioObjectUnknown, kAudioStreamPropertyVirtualFormat, kAudioSubTapDriftCompensationKey,
    kAudioSubTapUIDKey, kAudioTapPropertyFormat, kAudioTapPropertyUID,
};
use objc2_core_audio_types::AudioStreamBasicDescription;
use objc2_core_foundation::{CFArray, CFDictionary, CFNumber, CFRetained, CFString, CFType};
use objc2_foundation::{NSArray, NSNumber, NSString, NSUUID};

use crate::system_audio_tap::SYSTEM_AUDIO_DEVICE_NAME;

pub(crate) type OSStatus = i32;
pub(crate) type CreateProcessTapFn =
    unsafe extern "C-unwind" fn(*const CATapDescription, *mut AudioObjectID) -> OSStatus;
pub(crate) type DestroyProcessTapFn = unsafe extern "C-unwind" fn(AudioObjectID) -> OSStatus;

const SYSTEM_OBJECT: AudioObjectID = kAudioObjectSystemObject as AudioObjectID;

#[derive(Clone, Copy)]
pub(crate) struct TapApi {
    pub(crate) create: CreateProcessTapFn,
    pub(crate) destroy: DestroyProcessTapFn,
}

/// Resolves the macOS 14.2 process-tap functions via `dlsym` so binaries still launch on
/// macOS 13.3 without unresolved symbol errors.
pub(crate) fn tap_api() -> AppResult<TapApi> {
    static API: OnceLock<Option<TapApi>> = OnceLock::new();
    let api = *API.get_or_init(|| {
        AnyClass::get(c"CATapDescription")?;
        // SAFETY: Core Audio is linked into this binary; `dlsym` returns null on macOS < 14.2.
        let create = unsafe {
            libc::dlsym(
                libc::RTLD_DEFAULT,
                c"AudioHardwareCreateProcessTap".as_ptr(),
            )
        };
        let destroy = unsafe {
            libc::dlsym(
                libc::RTLD_DEFAULT,
                c"AudioHardwareDestroyProcessTap".as_ptr(),
            )
        };
        if create.is_null() || destroy.is_null() {
            return None;
        }
        // SAFETY: signatures match Core Audio's process tap C functions.
        unsafe {
            Some(TapApi {
                create: transmute::<*mut c_void, CreateProcessTapFn>(create),
                destroy: transmute::<*mut c_void, DestroyProcessTapFn>(destroy),
            })
        }
    });
    api.ok_or_else(|| AppError::unsupported("system audio capture requires macOS 14.2 or later"))
}

pub(crate) fn property_address(
    selector: AudioObjectPropertySelector,
    scope: AudioObjectPropertyScope,
) -> AudioObjectPropertyAddress {
    AudioObjectPropertyAddress {
        mSelector: selector,
        mScope: scope,
        mElement: kAudioObjectPropertyElementMain,
    }
}

pub(crate) fn get_property<T: Copy>(
    object_id: AudioObjectID,
    address: &AudioObjectPropertyAddress,
    mut value: T,
) -> Result<T, OSStatus> {
    let mut size = size_of::<T>() as u32;
    let status = unsafe {
        AudioObjectGetPropertyData(
            object_id,
            NonNull::from(address),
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

fn zeroed_asbd() -> AudioStreamBasicDescription {
    AudioStreamBasicDescription {
        mSampleRate: 0.0,
        mFormatID: 0,
        mFormatFlags: 0,
        mBytesPerPacket: 0,
        mFramesPerPacket: 0,
        mBytesPerFrame: 0,
        mChannelsPerFrame: 0,
        mBitsPerChannel: 0,
        mReserved: 0,
    }
}

pub(crate) fn default_output_sample_rate_hz() -> u32 {
    let device_addr = property_address(
        kAudioHardwarePropertyDefaultOutputDevice,
        kAudioObjectPropertyScopeGlobal,
    );
    let Ok(device_id) = get_property(SYSTEM_OBJECT, &device_addr, kAudioObjectUnknown) else {
        return 0;
    };
    if device_id == kAudioObjectUnknown {
        return 0;
    }
    let rate_addr = property_address(
        kAudioDevicePropertyNominalSampleRate,
        kAudioObjectPropertyScopeGlobal,
    );
    let Ok(rate) = get_property(device_id, &rate_addr, 0.0_f64) else {
        return 0;
    };
    if rate.is_finite() && rate > 0.0 {
        rate.round() as u32
    } else {
        0
    }
}

fn current_process_audio_object() -> Option<AudioObjectID> {
    let pid = libc::pid_t::try_from(std::process::id()).ok()?;
    let address = property_address(
        kAudioHardwarePropertyTranslatePIDToProcessObject,
        kAudioObjectPropertyScopeGlobal,
    );
    let mut process_id = kAudioObjectUnknown;
    let mut size = size_of::<AudioObjectID>() as u32;
    let status = unsafe {
        AudioObjectGetPropertyData(
            SYSTEM_OBJECT,
            NonNull::from(&address),
            size_of::<libc::pid_t>() as u32,
            addr_of!(pid).cast(),
            NonNull::from(&mut size),
            NonNull::from(&mut process_id).cast(),
        )
    };
    (status == kAudioHardwareNoError && process_id != kAudioObjectUnknown).then_some(process_id)
}

/// Builds a private, unmuted stereo global tap excluding this process when it is registered
/// with Core Audio HAL.
pub(crate) fn build_tap_description() -> Retained<CATapDescription> {
    let excluded: Retained<NSArray<NSNumber>> = match current_process_audio_object() {
        Some(process_id) => NSArray::from_retained_slice(&[NSNumber::new_u32(process_id)]),
        None => NSArray::new(),
    };
    let description = unsafe {
        CATapDescription::initStereoGlobalTapButExcludeProcesses(
            CATapDescription::alloc(),
            &excluded,
        )
    };
    unsafe {
        description.setPrivate(true);
        description.setMuteBehavior(CATapMuteBehavior::Unmuted);
        description.setName(&NSString::from_str(SYSTEM_AUDIO_DEVICE_NAME));
    }
    description
}

pub(crate) fn tap_uid(tap_id: AudioObjectID) -> AppResult<CFRetained<CFString>> {
    let address = property_address(kAudioTapPropertyUID, kAudioObjectPropertyScopeGlobal);
    let mut raw: *const CFString = std::ptr::null();
    let mut size = size_of::<*const CFString>() as u32;
    let status = unsafe {
        AudioObjectGetPropertyData(
            tap_id,
            NonNull::from(&address),
            0,
            std::ptr::null(),
            NonNull::from(&mut size),
            NonNull::from(&mut raw).cast(),
        )
    };
    if status != kAudioHardwareNoError {
        return Err(AppError::audio(format!(
            "failed to read system audio tap UID (OSStatus {status})"
        )));
    }
    let ptr = NonNull::new(raw.cast_mut())
        .ok_or_else(|| AppError::audio("system audio tap reported a null UID"))?;
    // SAFETY: `kAudioTapPropertyUID` returns a +1 owned `CFString`.
    Ok(unsafe { CFRetained::from_raw(ptr) })
}

pub(crate) fn first_input_stream_format(
    device_id: AudioObjectID,
) -> Option<AudioStreamBasicDescription> {
    let streams_addr =
        property_address(kAudioDevicePropertyStreams, kAudioObjectPropertyScopeInput);
    let mut size = 0_u32;
    let status = unsafe {
        AudioObjectGetPropertyDataSize(
            device_id,
            NonNull::from(&streams_addr),
            0,
            std::ptr::null(),
            NonNull::from(&mut size),
        )
    };
    let count = (size as usize) / size_of::<AudioObjectID>();
    if status != kAudioHardwareNoError || count == 0 {
        return None;
    }
    let mut streams = vec![kAudioObjectUnknown; count];
    let status = unsafe {
        AudioObjectGetPropertyData(
            device_id,
            NonNull::from(&streams_addr),
            0,
            std::ptr::null(),
            NonNull::from(&mut size),
            NonNull::new(streams.as_mut_ptr())?.cast(),
        )
    };
    if status != kAudioHardwareNoError {
        return None;
    }
    let stream_id = *streams.first()?;
    let format_addr = property_address(
        kAudioStreamPropertyVirtualFormat,
        kAudioObjectPropertyScopeGlobal,
    );
    get_property(stream_id, &format_addr, zeroed_asbd()).ok()
}

pub(crate) fn tap_format(tap_id: AudioObjectID) -> AppResult<AudioStreamBasicDescription> {
    let address = property_address(kAudioTapPropertyFormat, kAudioObjectPropertyScopeGlobal);
    get_property(tap_id, &address, zeroed_asbd()).map_err(|status| {
        AppError::audio(format!(
            "failed to read system audio tap format (OSStatus {status})"
        ))
    })
}

fn cf_key(key: &CStr) -> CFRetained<CFString> {
    CFString::from_str(key.to_str().unwrap_or_default())
}

pub(crate) fn build_aggregate_description(
    tap_uid: &CFString,
) -> CFRetained<CFDictionary<CFString, CFType>> {
    let sub_uid_key = cf_key(kAudioSubTapUIDKey);
    let sub_drift_key = cf_key(kAudioSubTapDriftCompensationKey);
    let drift_on = CFNumber::new_i32(1);
    let sub_tap = CFDictionary::<CFString, CFType>::from_slices(
        &[&*sub_uid_key, &*sub_drift_key],
        &[tap_uid.as_ref(), drift_on.as_ref()],
    );
    let tap_list = CFArray::from_objects(&[sub_tap.as_opaque()]);

    let name_key = cf_key(kAudioAggregateDeviceNameKey);
    let uid_key = cf_key(kAudioAggregateDeviceUIDKey);
    let private_key = cf_key(kAudioAggregateDeviceIsPrivateKey);
    let stacked_key = cf_key(kAudioAggregateDeviceIsStackedKey);
    let auto_start_key = cf_key(kAudioAggregateDeviceTapAutoStartKey);
    let tap_list_key = cf_key(kAudioAggregateDeviceTapListKey);

    let name = CFString::from_str(SYSTEM_AUDIO_DEVICE_NAME);
    let unique_id = CFString::from_str(&NSUUID::new().UUIDString().to_string());
    let is_private = CFNumber::new_i32(1);
    let is_stacked = CFNumber::new_i32(0);
    let auto_start = CFNumber::new_i32(0);

    CFDictionary::<CFString, CFType>::from_slices(
        &[
            &*name_key,
            &*uid_key,
            &*private_key,
            &*stacked_key,
            &*auto_start_key,
            &*tap_list_key,
        ],
        &[
            name.as_ref(),
            unique_id.as_ref(),
            is_private.as_ref(),
            is_stacked.as_ref(),
            auto_start.as_ref(),
            tap_list.as_ref(),
        ],
    )
}
