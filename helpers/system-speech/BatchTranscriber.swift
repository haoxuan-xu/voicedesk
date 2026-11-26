@preconcurrency import AVFAudio
import CoreMedia
import Foundation
import Speech

/// Batch transcription runner for one resolved locale.
enum BatchTranscriber {
    static func transcribeSingle(
        samples: [Float],
        sampleRateHz: UInt32,
        prepared: PreparedLocale,
        analyzerOptions: SpeechAnalyzer.Options
    ) async throws -> [String] {
        let sourceFormat = try AudioConversion.makeSourceFormat(sampleRateHz: sampleRateHz)
        let sourceBuffer = try AudioConversion.makeSourceBuffer(
            samples: samples,
            sourceFormat: sourceFormat
        )
        let transcriber = SpeechTranscriber(locale: prepared.resolvedLocale, preset: .transcription)
        let targetFormat =
            await SpeechAnalyzer.bestAvailableAudioFormat(
                compatibleWith: [transcriber],
                considering: sourceBuffer.format
            ) ?? prepared.bestFormat ?? sourceBuffer.format

        let convertedBuffers = try AudioConversion.convertBuffer(sourceBuffer, to: targetFormat)
        let inputs = convertedBuffers.map { AnalyzerInput(buffer: $0) }
        let inputStream = AsyncStream<AnalyzerInput> { continuation in
            for input in inputs {
                continuation.yield(input)
            }
            continuation.finish()
        }

        let analyzer = SpeechAnalyzer(modules: [transcriber], options: analyzerOptions)
        let collector = Task<[String], Error> {
            var pieces: [String] = []
            for try await result in transcriber.results where result.isFinal {
                let piece = String(result.text.characters)
                    .trimmingCharacters(in: .whitespacesAndNewlines)
                if !piece.isEmpty {
                    pieces.append(piece)
                }
            }
            return pieces
        }

        do {
            try await withTaskCancellationHandler {
                let lastSampleTime = try await analyzer.analyzeSequence(inputStream)
                if let lastSampleTime {
                    try await analyzer.finalizeAndFinish(through: lastSampleTime)
                } else {
                    await analyzer.cancelAndFinishNow()
                }
            } onCancel: {
                collector.cancel()
                Task {
                    await analyzer.cancelAndFinishNow()
                }
            }
        } catch is CancellationError {
            await analyzer.cancelAndFinishNow()
            collector.cancel()
            throw WorkerError.cancelled("the recognition was stopped")
        } catch {
            await analyzer.cancelAndFinishNow()
            collector.cancel()
            if Task.isCancelled {
                throw WorkerError.cancelled("the recognition was stopped")
            }
            throw WorkerError.asrEngine(
                "system speech recognition failed: \(error.localizedDescription)"
            )
        }

        if Task.isCancelled {
            collector.cancel()
            throw WorkerError.cancelled("the recognition was stopped")
        }

        do {
            return try await collector.value
        } catch is CancellationError {
            throw WorkerError.cancelled("the recognition was stopped")
        } catch {
            if Task.isCancelled {
                throw WorkerError.cancelled("the recognition was stopped")
            }
            throw WorkerError.asrEngine(
                "system speech recognition failed: \(error.localizedDescription)"
            )
        }
    }
}
