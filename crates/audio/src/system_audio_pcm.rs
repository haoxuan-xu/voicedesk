//! Parses Core Audio linear PCM descriptors and streams `AudioBufferList` frames into a
//! [`SystemAudioDelivery`] without heap allocation on the audio thread.

use std::mem::size_of;
use std::ptr::addr_of;
use std::slice;

use dictation_types::{AppError, AppResult};
use objc2_core_audio_types::{
    AudioBuffer, AudioBufferList, AudioStreamBasicDescription, kAudioFormatFlagIsBigEndian,
    kAudioFormatFlagIsFloat, kAudioFormatFlagIsNonInterleaved, kAudioFormatFlagIsSignedInteger,
    kAudioFormatLinearPCM,
};

use crate::system_audio_tap::SystemAudioDelivery;

const BITS_F32: u32 = (size_of::<f32>() * (u8::BITS as usize)) as u32;
const BITS_F64: u32 = (size_of::<f64>() * (u8::BITS as usize)) as u32;
const BITS_I16: u32 = i16::BITS;
const BITS_I32: u32 = i32::BITS;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SampleEncoding {
    F32,
    F64,
    I16,
    I32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct PcmFormat {
    pub(crate) sample_rate_hz: u32,
    pub(crate) channels: u16,
    pub(crate) encoding: SampleEncoding,
    pub(crate) non_interleaved: bool,
}

impl PcmFormat {
    pub(crate) fn from_asbd(asbd: &AudioStreamBasicDescription) -> AppResult<Self> {
        if asbd.mFormatID != kAudioFormatLinearPCM {
            return Err(AppError::unsupported(format!(
                "system audio tap delivered non-PCM format 0x{:08x}",
                asbd.mFormatID
            )));
        }
        if asbd.mFormatFlags & kAudioFormatFlagIsBigEndian != 0 {
            return Err(AppError::unsupported(
                "system audio tap delivered big-endian samples, which cannot be read",
            ));
        }
        if !asbd.mSampleRate.is_finite() || asbd.mSampleRate <= 0.0 {
            return Err(AppError::audio(format!(
                "system audio tap reported an invalid sample rate ({})",
                asbd.mSampleRate
            )));
        }
        let channels = u16::try_from(asbd.mChannelsPerFrame)
            .ok()
            .filter(|&c| c > 0)
            .ok_or_else(|| {
                AppError::audio(format!(
                    "system audio tap reported an invalid channel count ({})",
                    asbd.mChannelsPerFrame
                ))
            })?;
        let is_float = asbd.mFormatFlags & kAudioFormatFlagIsFloat != 0;
        let is_signed_int = asbd.mFormatFlags & kAudioFormatFlagIsSignedInteger != 0;
        let encoding = match (is_float, is_signed_int, asbd.mBitsPerChannel) {
            (true, _, BITS_F32) => SampleEncoding::F32,
            (true, _, BITS_F64) => SampleEncoding::F64,
            (false, true, BITS_I16) => SampleEncoding::I16,
            (false, true, BITS_I32) => SampleEncoding::I32,
            _ => {
                return Err(AppError::unsupported(format!(
                    "system audio tap sample format (flags=0x{:x}, bits={}) cannot be read",
                    asbd.mFormatFlags, asbd.mBitsPerChannel
                )));
            }
        };
        Ok(Self {
            sample_rate_hz: asbd.mSampleRate.round() as u32,
            channels,
            encoding,
            non_interleaved: asbd.mFormatFlags & kAudioFormatFlagIsNonInterleaved != 0,
        })
    }

    fn bytes_per_sample(self) -> usize {
        match self.encoding {
            SampleEncoding::F32 => size_of::<f32>(),
            SampleEncoding::F64 => size_of::<f64>(),
            SampleEncoding::I16 => size_of::<i16>(),
            SampleEncoding::I32 => size_of::<i32>(),
        }
    }
}

#[inline]
unsafe fn read_sample(base: *const u8, index: usize, encoding: SampleEncoding) -> f32 {
    unsafe {
        match encoding {
            SampleEncoding::F32 => base.cast::<f32>().add(index).read_unaligned(),
            SampleEncoding::F64 => base.cast::<f64>().add(index).read_unaligned() as f32,
            SampleEncoding::I16 => {
                f32::from(base.cast::<i16>().add(index).read_unaligned()) / f32::from(i16::MAX)
            }
            SampleEncoding::I32 => {
                (f64::from(base.cast::<i32>().add(index).read_unaligned()) / f64::from(i32::MAX))
                    as f32
            }
        }
    }
}

pub(crate) fn deliver_buffer_list(
    list: &AudioBufferList,
    format: PcmFormat,
    delivery: &SystemAudioDelivery,
) {
    let buffer_count = list.mNumberBuffers as usize;
    if buffer_count == 0 {
        return;
    }
    // SAFETY: `AudioBufferList` stores `mNumberBuffers` contiguous `AudioBuffer` elements
    let buffers = unsafe {
        slice::from_raw_parts(addr_of!(list.mBuffers).cast::<AudioBuffer>(), buffer_count)
    };
    let sample_bytes = format.bytes_per_sample();

    if format.non_interleaved {
        let channels = usize::from(format.channels).min(buffers.len());
        if channels == 0 {
            return;
        }
        let mut frames = usize::MAX;
        for buf in &buffers[..channels] {
            if buf.mData.is_null() {
                return;
            }
            frames = frames.min((buf.mDataByteSize as usize) / sample_bytes);
        }
        if frames == 0 || frames == usize::MAX {
            return;
        }
        delivery.push((0..frames).flat_map(|frame| {
            (0..channels).map(move |ch| {
                // SAFETY: `frame < frames` keeps `frame * sample_bytes` within `mDataByteSize`.
                unsafe { read_sample(buffers[ch].mData.cast::<u8>(), frame, format.encoding) }
            })
        }));
    } else {
        for buf in buffers {
            if buf.mData.is_null() || buf.mDataByteSize == 0 {
                continue;
            }
            let samples = (buf.mDataByteSize as usize) / sample_bytes;
            if samples == 0 {
                continue;
            }
            let base = buf.mData.cast::<u8>();
            delivery.push((0..samples).map(|i| {
                // SAFETY: `i < samples` keeps `i * sample_bytes` within `mDataByteSize`.
                unsafe { read_sample(base, i, format.encoding) }
            }));
        }
    }
}
