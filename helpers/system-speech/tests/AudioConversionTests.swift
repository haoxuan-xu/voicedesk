@preconcurrency import AVFAudio
import Foundation

func testStreamingAudioConverterRoundtrip() throws {
    let sourceFormat = AVAudioFormat(
        commonFormat: .pcmFormatFloat32,
        sampleRate: 16_000,
        channels: 1,
        interleaved: false
    )!
    for targetRate in [24_000.0, 44_100.0, 48_000.0] {
        let targetFormat = AVAudioFormat(
            commonFormat: .pcmFormatFloat32,
            sampleRate: targetRate,
            channels: 1,
            interleaved: false
        )!
        let ratio = targetRate / sourceFormat.sampleRate
        for chunkFrames: AVAudioFrameCount in [1, 7, 160, 4_000] {
            let converter = AVAudioConverter(from: sourceFormat, to: targetFormat)!
            let chunks = 20
            var totalOut: AVAudioFrameCount = 0
            for _ in 0..<chunks {
                let sourceBuffer = AVAudioPCMBuffer(
                    pcmFormat: sourceFormat,
                    frameCapacity: chunkFrames
                )!
                sourceBuffer.frameLength = chunkFrames
                let buffers = try AudioConversion.convertChunk(
                    converter,
                    sourceBuffer: sourceBuffer,
                    sourceFormat: sourceFormat,
                    targetFormat: targetFormat
                )
                for buffer in buffers {
                    totalOut += buffer.frameLength
                }
            }
            let tail = try AudioConversion.drainConverter(converter, targetFormat: targetFormat)
            for buffer in tail {
                totalOut += buffer.frameLength
            }
            let expected = AVAudioFrameCount(Double(chunkFrames) * Double(chunks) * ratio)
            expect(
                totalOut == expected,
                "16000->\(Int(targetRate)) chunk=\(chunkFrames) got \(totalOut), expected \(expected)"
            )
        }
    }
}
