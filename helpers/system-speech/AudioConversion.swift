@preconcurrency import AVFAudio
import Darwin
import Foundation

enum AudioConversion {
    static func makeSourceFormat(sampleRateHz: UInt32) throws -> AVAudioFormat {
        guard let sourceFormat = AVAudioFormat(
            commonFormat: .pcmFormatFloat32,
            sampleRate: Double(sampleRateHz),
            channels: 1,
            interleaved: false
        ) else {
            throw WorkerError.validation("unsupported input sample rate \(sampleRateHz) Hz")
        }
        return sourceFormat
    }

    static func makeSourceBuffer(
        samples: [Float],
        sourceFormat: AVAudioFormat
    ) throws -> AVAudioPCMBuffer {
        let frameCount = AVAudioFrameCount(samples.count)
        guard let sourceBuffer = AVAudioPCMBuffer(
            pcmFormat: sourceFormat,
            frameCapacity: frameCount
        ) else {
            throw WorkerError.asrEngine("failed to allocate audio buffer")
        }
        sourceBuffer.frameLength = frameCount
        guard let channelData = sourceBuffer.floatChannelData else {
            throw WorkerError.asrEngine("audio buffer has no float channel data")
        }
        samples.withUnsafeBufferPointer { source in
            guard let base = source.baseAddress else { return }
            channelData[0].update(from: base, count: samples.count)
        }
        return sourceBuffer
    }

    static func convertBuffer(
        _ sourceBuffer: AVAudioPCMBuffer,
        to targetFormat: AVAudioFormat
    ) throws -> [AVAudioPCMBuffer] {
        if sourceBuffer.format == targetFormat {
            return [sourceBuffer]
        }
        guard let converter = AVAudioConverter(from: sourceBuffer.format, to: targetFormat) else {
            throw WorkerError.asrEngine("failed to create audio format converter")
        }

        let ratio = targetFormat.sampleRate / sourceBuffer.format.sampleRate
        let chunkCapacity = max(AVAudioFrameCount(ceil(Double(sourceBuffer.frameLength) * ratio)), 1)
        var outputs: [AVAudioPCMBuffer] = []
        var supplied = false

        while true {
            guard let output = AVAudioPCMBuffer(
                pcmFormat: targetFormat,
                frameCapacity: chunkCapacity
            ) else {
                throw WorkerError.asrEngine("failed to allocate converted audio buffer")
            }
            var conversionError: NSError?
            let status = converter.convert(to: output, error: &conversionError) { _, outStatus in
                if supplied {
                    outStatus.pointee = .endOfStream
                    return nil
                }
                supplied = true
                outStatus.pointee = .haveData
                return sourceBuffer
            }
            if status == .error {
                let detail = conversionError?.localizedDescription ?? "unknown conversion error"
                throw WorkerError.asrEngine("audio format conversion failed: \(detail)")
            }
            if output.frameLength > 0 {
                outputs.append(output)
            }
            if status == .endOfStream || output.frameLength == 0 {
                break
            }
        }

        return outputs
    }

    static func convertChunk(
        _ converter: AVAudioConverter,
        sourceBuffer: AVAudioPCMBuffer,
        sourceFormat: AVAudioFormat,
        targetFormat: AVAudioFormat
    ) throws -> [AVAudioPCMBuffer] {
        let ratio = targetFormat.sampleRate / sourceFormat.sampleRate
        let capacity = max(AVAudioFrameCount(ceil(Double(sourceBuffer.frameLength) * ratio)), 1)
        var outputs: [AVAudioPCMBuffer] = []
        var supplied = false

        while true {
            guard let output = AVAudioPCMBuffer(
                pcmFormat: targetFormat,
                frameCapacity: capacity
            ) else {
                throw WorkerError.asrEngine("failed to allocate converted audio buffer")
            }
            var conversionError: NSError?
            let status = converter.convert(to: output, error: &conversionError) { _, outStatus in
                if supplied {
                    outStatus.pointee = .noDataNow
                    return nil
                }
                supplied = true
                outStatus.pointee = .haveData
                return sourceBuffer
            }
            if status == .error {
                let detail = conversionError?.localizedDescription ?? "unknown conversion error"
                throw WorkerError.asrEngine("audio format conversion failed: \(detail)")
            }
            if output.frameLength > 0 {
                outputs.append(output)
            }
            if status != .haveData || output.frameLength == 0 {
                break
            }
        }
        return outputs
    }

    static func drainConverter(
        _ converter: AVAudioConverter,
        targetFormat: AVAudioFormat
    ) throws -> [AVAudioPCMBuffer] {
        let bytesPerFrame = max(Int(targetFormat.streamDescription.pointee.mBytesPerFrame), 1)
        let capacity = AVAudioFrameCount(max(Int(getpagesize()) / bytesPerFrame, 1))
        var outputs: [AVAudioPCMBuffer] = []
        while true {
            guard let output = AVAudioPCMBuffer(
                pcmFormat: targetFormat,
                frameCapacity: capacity
            ) else {
                throw WorkerError.asrEngine("failed to allocate converted audio buffer")
            }
            var conversionError: NSError?
            let status = converter.convert(to: output, error: &conversionError) { _, outStatus in
                outStatus.pointee = .endOfStream
                return nil
            }
            if status == .error {
                let detail = conversionError?.localizedDescription ?? "unknown conversion error"
                throw WorkerError.asrEngine("audio format conversion failed: \(detail)")
            }
            if output.frameLength > 0 {
                outputs.append(output)
            }
            if status == .endOfStream || output.frameLength == 0 {
                break
            }
        }
        return outputs
    }
}
