//! macOS system audio capture backend backed by Core Audio Process Tap (macOS 14.2+).

use std::ffi::c_void;
use std::ptr::NonNull;
use std::slice;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use dictation_types::{AppError, AppResult, AudioDevice, DeviceId, InputLevel};
use objc2::rc::Retained;
use objc2_core_audio::{
    AudioDeviceCreateIOProcID, AudioDeviceDestroyIOProcID, AudioDeviceIOProcID, AudioDeviceStart,
    AudioDeviceStop, AudioHardwareCreateAggregateDevice, AudioHardwareDestroyAggregateDevice,
    AudioObjectAddPropertyListener, AudioObjectID, AudioObjectPropertyAddress,
    AudioObjectRemovePropertyListener, kAudioDevicePropertyDeviceIsAlive,
    kAudioDevicePropertyNominalSampleRate, kAudioHardwareNoError, kAudioObjectPropertyScopeGlobal,
    kAudioObjectUnknown, kAudioTapPropertyFormat,
};
use objc2_core_audio_types::{AudioBufferList, AudioTimeStamp};

use crate::CaptureTuning;
use crate::system_audio_hal::{
    DestroyProcessTapFn, OSStatus, build_aggregate_description, build_tap_description,
    default_output_sample_rate_hz, first_input_stream_format, get_property, property_address,
    tap_api, tap_format, tap_uid,
};
use crate::system_audio_pcm::{PcmFormat, deliver_buffer_list};
use crate::system_audio_tap::{
    OpenedSystemAudio, SYSTEM_AUDIO_DEVICE_ID, SYSTEM_AUDIO_DEVICE_NAME, SystemAudioBackend,
    SystemAudioDelivery, SystemAudioStream, TapTrouble,
};

const STEREO_CHANNELS: u16 = 2;

struct IoContext {
    delivery: Arc<SystemAudioDelivery>,
    format: PcmFormat,
}

unsafe extern "C-unwind" fn io_proc(
    _in_device: AudioObjectID,
    _in_now: NonNull<AudioTimeStamp>,
    in_input_data: NonNull<AudioBufferList>,
    _in_input_time: NonNull<AudioTimeStamp>,
    _out_output_data: NonNull<AudioBufferList>,
    _in_output_time: NonNull<AudioTimeStamp>,
    in_client_data: *mut c_void,
) -> OSStatus {
    if in_client_data.is_null() {
        return kAudioHardwareNoError;
    }
    // SAFETY: `in_client_data` stays valid until `AudioDeviceDestroyIOProcID` completes.
    let ctx = unsafe { &*in_client_data.cast::<IoContext>() };
    // SAFETY: Core Audio passes a valid `AudioBufferList` for the duration of the callback.
    let list = unsafe { in_input_data.as_ref() };
    deliver_buffer_list(list, ctx.format, &ctx.delivery);
    kAudioHardwareNoError
}

struct ListenerContext {
    delivery: Arc<SystemAudioDelivery>,
    aggregate_id: AudioObjectID,
    tap_id: AudioObjectID,
    initial_format: PcmFormat,
}

unsafe extern "C-unwind" fn property_listener(
    in_object_id: AudioObjectID,
    in_number_addresses: u32,
    in_addresses: NonNull<AudioObjectPropertyAddress>,
    in_client_data: *mut c_void,
) -> OSStatus {
    if in_client_data.is_null() || in_number_addresses == 0 {
        return kAudioHardwareNoError;
    }
    // SAFETY: `in_client_data` stays valid until all listeners are removed.
    let ctx = unsafe { &*in_client_data.cast::<ListenerContext>() };
    // SAFETY: Core Audio guarantees `in_number_addresses` contiguous property addresses.
    let addresses =
        unsafe { slice::from_raw_parts(in_addresses.as_ptr(), in_number_addresses as usize) };

    for address in addresses {
        if in_object_id == ctx.aggregate_id
            && address.mSelector == kAudioDevicePropertyDeviceIsAlive
        {
            if let Ok(alive) = get_property(ctx.aggregate_id, address, 1_u32)
                && alive == 0
            {
                ctx.delivery.report(
                    TapTrouble::Reopen,
                    "the system audio aggregate device is no longer alive",
                );
            }
        } else if in_object_id == ctx.aggregate_id
            && address.mSelector == kAudioDevicePropertyNominalSampleRate
        {
            if let Ok(rate) = get_property(ctx.aggregate_id, address, 0.0_f64)
                && rate.is_finite()
                && rate > 0.0
                && rate.round() as u32 != ctx.initial_format.sample_rate_hz
            {
                ctx.delivery
                    .report(TapTrouble::Reopen, "the system audio sample rate changed");
            }
        } else if in_object_id == ctx.tap_id
            && address.mSelector == kAudioTapPropertyFormat
            && let Ok(asbd) = tap_format(ctx.tap_id)
            && let Ok(parsed) = PcmFormat::from_asbd(&asbd)
            && parsed != ctx.initial_format
        {
            ctx.delivery
                .report(TapTrouble::Reopen, "the system audio tap format changed");
        }
    }
    kAudioHardwareNoError
}

/// Cleans up a Core Audio object if setup returns early before ownership moves to the stream.
struct ObjectGuard {
    id: AudioObjectID,
    destroy: unsafe extern "C-unwind" fn(AudioObjectID) -> OSStatus,
    armed: bool,
}

impl ObjectGuard {
    fn disarm(mut self) -> AudioObjectID {
        self.armed = false;
        self.id
    }
}

impl Drop for ObjectGuard {
    fn drop(&mut self) {
        if self.armed {
            unsafe {
                (self.destroy)(self.id);
            }
        }
    }
}

struct RegisteredListener {
    object_id: AudioObjectID,
    address: AudioObjectPropertyAddress,
}

struct MacosSystemAudioStream {
    api_destroy: DestroyProcessTapFn,
    tap_id: AudioObjectID,
    aggregate_id: AudioObjectID,
    io_proc_id: AudioDeviceIOProcID,
    io_ctx_raw: *const IoContext,
    listeners: Vec<RegisteredListener>,
    listener_ctx_raw: *const ListenerContext,
    running: AtomicBool,
}

// SAFETY: Core Audio HAL IDs, function pointers and Arc-backed raw context pointers can move
unsafe impl Send for MacosSystemAudioStream {}

impl SystemAudioStream for MacosSystemAudioStream {
    fn pause(&self) {
        if self.running.swap(false, Ordering::AcqRel) {
            unsafe {
                AudioDeviceStop(self.aggregate_id, self.io_proc_id);
            }
        }
    }
}

impl Drop for MacosSystemAudioStream {
    fn drop(&mut self) {
        self.pause();
        for listener in &self.listeners {
            unsafe {
                AudioObjectRemovePropertyListener(
                    listener.object_id,
                    NonNull::from(&listener.address),
                    Some(property_listener),
                    self.listener_ctx_raw.cast_mut().cast(),
                );
            }
        }
        unsafe {
            // SAFETY: all listeners using `listener_ctx_raw` have been removed.
            drop(Arc::from_raw(self.listener_ctx_raw));
            AudioDeviceDestroyIOProcID(self.aggregate_id, self.io_proc_id);
            // SAFETY: `AudioDeviceDestroyIOProcID` ensures no IOProc callback is still running.
            drop(Arc::from_raw(self.io_ctx_raw));
            AudioHardwareDestroyAggregateDevice(self.aggregate_id);
            (self.api_destroy)(self.tap_id);
        }
    }
}

pub(crate) struct MacosSystemAudioBackend;

impl SystemAudioBackend for MacosSystemAudioBackend {
    fn describe_device(&self) -> AppResult<AudioDevice> {
        tap_api()?;
        Ok(AudioDevice {
            id: DeviceId::new(SYSTEM_AUDIO_DEVICE_ID),
            name: SYSTEM_AUDIO_DEVICE_NAME.to_owned(),
            is_default: true,
            is_bluetooth: false,
            is_built_in: false,
            sample_rate_hz: default_output_sample_rate_hz(),
            channels: STEREO_CHANNELS,
        })
    }

    fn open(&self, tuning: &CaptureTuning, level: InputLevel) -> AppResult<OpenedSystemAudio> {
        let api = tap_api()?;
        let description = build_tap_description();

        let mut tap_id = kAudioObjectUnknown;
        let status = unsafe { (api.create)(Retained::as_ptr(&description), &mut tap_id) };
        if status != kAudioHardwareNoError || tap_id == kAudioObjectUnknown {
            return Err(AppError::audio(format!(
                "failed to create system audio process tap (OSStatus {status})"
            )));
        }
        let tap = ObjectGuard {
            id: tap_id,
            destroy: api.destroy,
            armed: true,
        };

        let uid = tap_uid(tap.id)?;
        let agg_desc = build_aggregate_description(&uid);
        let mut agg_id = kAudioObjectUnknown;
        let status = unsafe {
            AudioHardwareCreateAggregateDevice(agg_desc.as_opaque(), NonNull::from(&mut agg_id))
        };
        if status != kAudioHardwareNoError || agg_id == kAudioObjectUnknown {
            return Err(AppError::audio(format!(
                "failed to create aggregate device for system audio tap (OSStatus {status})"
            )));
        }
        let aggregate = ObjectGuard {
            id: agg_id,
            destroy: AudioHardwareDestroyAggregateDevice,
            armed: true,
        };

        let asbd =
            first_input_stream_format(aggregate.id).map_or_else(|| tap_format(tap.id), Ok)?;
        let format = PcmFormat::from_asbd(&asbd)?;
        let delivery =
            SystemAudioDelivery::new(format.sample_rate_hz, format.channels, tuning, level)?;

        let io_ctx_raw = Arc::into_raw(Arc::new(IoContext {
            delivery: Arc::clone(&delivery),
            format,
        }));
        let mut io_proc_id: AudioDeviceIOProcID = None;
        let status = unsafe {
            AudioDeviceCreateIOProcID(
                aggregate.id,
                Some(io_proc),
                io_ctx_raw.cast_mut().cast(),
                NonNull::from(&mut io_proc_id),
            )
        };
        if status != kAudioHardwareNoError || io_proc_id.is_none() {
            unsafe {
                drop(Arc::from_raw(io_ctx_raw));
            }
            return Err(AppError::audio(format!(
                "failed to register system audio IO callback (OSStatus {status})"
            )));
        }

        let listener_ctx_raw = Arc::into_raw(Arc::new(ListenerContext {
            delivery: Arc::clone(&delivery),
            aggregate_id: aggregate.id,
            tap_id: tap.id,
            initial_format: format,
        }));
        let mut stream = MacosSystemAudioStream {
            api_destroy: api.destroy,
            tap_id: tap.disarm(),
            aggregate_id: aggregate.disarm(),
            io_proc_id,
            io_ctx_raw,
            listeners: Vec::new(),
            listener_ctx_raw,
            running: AtomicBool::new(false),
        };

        let watched = [
            (
                stream.aggregate_id,
                property_address(
                    kAudioDevicePropertyDeviceIsAlive,
                    kAudioObjectPropertyScopeGlobal,
                ),
            ),
            (
                stream.aggregate_id,
                property_address(
                    kAudioDevicePropertyNominalSampleRate,
                    kAudioObjectPropertyScopeGlobal,
                ),
            ),
            (
                stream.tap_id,
                property_address(kAudioTapPropertyFormat, kAudioObjectPropertyScopeGlobal),
            ),
        ];
        for (object_id, address) in watched {
            let status = unsafe {
                AudioObjectAddPropertyListener(
                    object_id,
                    NonNull::from(&address),
                    Some(property_listener),
                    stream.listener_ctx_raw.cast_mut().cast(),
                )
            };
            if status == kAudioHardwareNoError {
                stream
                    .listeners
                    .push(RegisteredListener { object_id, address });
            }
        }

        let status = unsafe { AudioDeviceStart(stream.aggregate_id, stream.io_proc_id) };
        if status != kAudioHardwareNoError {
            return Err(AppError::audio(format!(
                "failed to start system audio capture (OSStatus {status})"
            )));
        }
        stream.running.store(true, Ordering::Release);

        Ok(OpenedSystemAudio {
            stream: Box::new(stream),
            delivery,
            sample_rate_hz: format.sample_rate_hz,
            channels: format.channels,
        })
    }
}
