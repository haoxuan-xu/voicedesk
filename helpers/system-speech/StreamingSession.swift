@preconcurrency import AVFAudio
import CoreMedia
import Darwin
import Dispatch
import Foundation
import Speech

let nanosecondsPerMillisecond: UInt64 = 1_000_000

/// Throttles volatile partial updates with leading delivery and a trailing flush so rapid updates
/// do not flood the wire while the last tentative phrase is never dropped. Finalised segments
/// bypass throttling and are delivered immediately.
actor PartialThrottler {
    private let minIntervalNs: UInt64
    private let writer: ReplyWriter
    private var closed = false
    private var lastSentNs: UInt64?
    private var lastEmitted: PartialReply?
    private var latestSnapshot: PartialReply?
    private var flushTask: Task<Void, Never>?
    private var writeError: Error?

    init(minIntervalMs: UInt64, writer: ReplyWriter) {
        self.minIntervalNs = minIntervalMs.multipliedReportingOverflow(by: nanosecondsPerMillisecond).overflow
            ? UInt64.max
            : minIntervalMs * nanosecondsPerMillisecond
        self.writer = writer
    }

    func emitFinal(stableSegments: [String]) {
        guard !closed, writeError == nil else { return }
        let snapshot = PartialReply(stableSegments: stableSegments, pending: "")
        latestSnapshot = snapshot
        flushTask?.cancel()
        flushTask = nil
        sendNow(snapshot)
    }

    func emitVolatile(stableSegments: [String], pending: String) {
        guard !closed, writeError == nil else { return }
        let snapshot = PartialReply(stableSegments: stableSegments, pending: pending)
        latestSnapshot = snapshot
        if snapshot == lastEmitted {
            flushTask?.cancel()
            flushTask = nil
            return
        }

        let now = DispatchTime.now().uptimeNanoseconds
        if minIntervalNs == 0 {
            flushTask?.cancel()
            flushTask = nil
            sendNow(snapshot)
            return
        }

        if let lastSent = lastSentNs {
            let elapsed = now >= lastSent ? now - lastSent : 0
            if elapsed >= minIntervalNs {
                flushTask?.cancel()
                flushTask = nil
                sendNow(snapshot)
            } else if flushTask == nil {
                let delay = minIntervalNs - elapsed
                flushTask = Task {
                    try? await Task.sleep(nanoseconds: delay)
                    self.flushTrailing()
                }
            }
        } else {
            sendNow(snapshot)
        }
    }

    func close() throws {
        closed = true
        flushTask?.cancel()
        flushTask = nil
        if let writeError {
            throw writeError
        }
    }

    private func flushTrailing() {
        flushTask = nil
        guard !closed, writeError == nil, let snapshot = latestSnapshot else { return }
        sendNow(snapshot)
    }

    private func sendNow(_ snapshot: PartialReply) {
        guard snapshot != lastEmitted else { return }
        do {
            try writer.write(.partial(snapshot))
            lastEmitted = snapshot
            lastSentNs = DispatchTime.now().uptimeNanoseconds
        } catch {
            writeError = error
        }
    }
}

/// Synchronises terminal-state flags between the streaming request loop and the async results task.
final class StreamLifecycle: @unchecked Sendable {
    private let lock = NSLock()
    private var ending = false
    private var asyncFailureSent = false

    func beginEnding() -> Bool {
        lock.lock()
        defer { lock.unlock() }
        ending = true
        return asyncFailureSent
    }

    /// Returns `true` only once if the session is not already finishing or cancelled.
    func claimAsyncFailure() -> Bool {
        lock.lock()
        defer { lock.unlock() }
        if ending || asyncFailureSent {
            return false
        }
        asyncFailureSent = true
        return true
    }

    var hasSentAsyncFailure: Bool {
        lock.lock()
        defer { lock.unlock() }
        return asyncFailureSent
    }
}

/// One live streaming recognition session backed by `SpeechAnalyzer` and a single
/// `SpeechTranscriber` module for the selected locale.
final class ActiveSpeechStream {
    private let sourceFormat: AVAudioFormat
    private let targetFormat: AVAudioFormat
    private let converter: AVAudioConverter?
    private let continuation: AsyncStream<AnalyzerInput>.Continuation
    private let analyzer: SpeechAnalyzer
    private let collector: Task<[String], Error>
    private let throttler: PartialThrottler
    private let lifecycle: StreamLifecycle
    private var hasPushedAudio = false
    private var ended = false

    private init(
        sourceFormat: AVAudioFormat,
        targetFormat: AVAudioFormat,
        converter: AVAudioConverter?,
        continuation: AsyncStream<AnalyzerInput>.Continuation,
        analyzer: SpeechAnalyzer,
        collector: Task<[String], Error>,
        throttler: PartialThrottler,
        lifecycle: StreamLifecycle
    ) {
        self.sourceFormat = sourceFormat
        self.targetFormat = targetFormat
        self.converter = converter
        self.continuation = continuation
        self.analyzer = analyzer
        self.collector = collector
        self.throttler = throttler
        self.lifecycle = lifecycle
    }

    static func start(
        sampleRateHz: UInt32,
        prepared: PreparedLocale,
        analyzerOptions: SpeechAnalyzer.Options,
        partialMinIntervalMs: UInt64,
        writer: ReplyWriter
    ) async throws -> ActiveSpeechStream {
        let sourceFormat = try AudioConversion.makeSourceFormat(sampleRateHz: sampleRateHz)

        let transcriber = SpeechTranscriber(
            locale: prepared.resolvedLocale,
            preset: .progressiveTranscription
        )
        let targetFormat =
            await SpeechAnalyzer.bestAvailableAudioFormat(
                compatibleWith: [transcriber],
                considering: sourceFormat
            ) ?? prepared.bestFormat ?? sourceFormat

        let converter: AVAudioConverter?
        if sourceFormat == targetFormat {
            converter = nil
        } else {
            guard let built = AVAudioConverter(from: sourceFormat, to: targetFormat) else {
                throw WorkerError.asrEngine("failed to create audio format converter")
            }
            converter = built
        }

        var continuationBox: AsyncStream<AnalyzerInput>.Continuation!
        let inputStream = AsyncStream<AnalyzerInput> { continuation in
            continuationBox = continuation
        }

        let analyzer = SpeechAnalyzer(modules: [transcriber], options: analyzerOptions)
        do {
            try await analyzer.prepareToAnalyze(in: targetFormat)
        } catch {
            continuationBox.finish()
            await analyzer.cancelAndFinishNow()
            throw WorkerError.asrEngine(
                "failed to prepare system speech session: \(error.localizedDescription)"
            )
        }

        let throttler = PartialThrottler(minIntervalMs: partialMinIntervalMs, writer: writer)
        let lifecycle = StreamLifecycle()

        let collector = Task<[String], Error> {
            var finalPieces: [String] = []
            do {
                for try await result in transcriber.results {
                    let piece = String(result.text.characters)
                        .trimmingCharacters(in: .whitespacesAndNewlines)
                    if result.isFinal {
                        if !piece.isEmpty {
                            finalPieces.append(piece)
                        }
                        await throttler.emitFinal(stableSegments: finalPieces)
                    } else {
                        await throttler.emitVolatile(stableSegments: finalPieces, pending: piece)
                    }
                }
                return finalPieces
            } catch {
                if !Task.isCancelled && lifecycle.claimAsyncFailure() {
                    _ = try? await throttler.close()
                    let wireError = WireError(
                        kind: "asr-engine",
                        message: "system speech recognition failed: \(error.localizedDescription)",
                        retryable: false
                    )
                    _ = try? writer.write(.failed(wireError))
                }
                throw error
            }
        }

        do {
            try await analyzer.start(inputSequence: inputStream)
        } catch {
            _ = lifecycle.beginEnding()
            continuationBox.finish()
            await analyzer.cancelAndFinishNow()
            collector.cancel()
            _ = try? await collector.value
            _ = try? await throttler.close()
            throw WorkerError.asrEngine(
                "failed to start system speech session: \(error.localizedDescription)"
            )
        }

        return ActiveSpeechStream(
            sourceFormat: sourceFormat,
            targetFormat: targetFormat,
            converter: converter,
            continuation: continuationBox,
            analyzer: analyzer,
            collector: collector,
            throttler: throttler,
            lifecycle: lifecycle
        )
    }

    var hasSentAsyncFailure: Bool {
        lifecycle.hasSentAsyncFailure
    }

    func push(samples: [Float]) throws {
        guard !ended, !samples.isEmpty else { return }
        if lifecycle.hasSentAsyncFailure {
            return
        }

        let sourceBuffer = try AudioConversion.makeSourceBuffer(
            samples: samples,
            sourceFormat: sourceFormat
        )
        if let converter {
            let converted = try AudioConversion.convertChunk(
                converter,
                sourceBuffer: sourceBuffer,
                sourceFormat: sourceFormat,
                targetFormat: targetFormat
            )
            for buffer in converted {
                continuation.yield(AnalyzerInput(buffer: buffer))
            }
        } else {
            continuation.yield(AnalyzerInput(buffer: sourceBuffer))
        }
        hasPushedAudio = true
    }

    /// Returns `nil` when an asynchronous failure reply was already written during streaming.
    func finish() async throws -> [String]? {
        if ended {
            return []
        }
        ended = true
        let alreadyFailed = lifecycle.beginEnding()

        if hasPushedAudio, let converter, !alreadyFailed {
            let tail = try AudioConversion.drainConverter(converter, targetFormat: targetFormat)
            for buffer in tail {
                continuation.yield(AnalyzerInput(buffer: buffer))
            }
        }
        continuation.finish()

        if alreadyFailed {
            await analyzer.cancelAndFinishNow()
            collector.cancel()
            _ = try? await collector.value
            _ = try? await throttler.close()
            return nil
        }

        if !hasPushedAudio {
            await analyzer.cancelAndFinishNow()
            collector.cancel()
            _ = try? await collector.value
            try await throttler.close()
            return []
        }

        do {
            try await analyzer.finalizeAndFinishThroughEndOfInput()
        } catch {
            await analyzer.cancelAndFinishNow()
            collector.cancel()
            _ = try? await collector.value
            _ = try? await throttler.close()
            throw WorkerError.asrEngine(
                "system speech recognition failed: \(error.localizedDescription)"
            )
        }

        let pieces: [String]
        do {
            pieces = try await collector.value
        } catch {
            _ = try? await throttler.close()
            throw WorkerError.asrEngine(
                "system speech recognition failed: \(error.localizedDescription)"
            )
        }

        try await throttler.close()
        return pieces
    }

    /// Returns `true` if a `sessionCancelled` reply should be sent, or `false` if an async failure
    /// reply was already emitted.
    func cancel() async -> Bool {
        if ended {
            return false
        }
        ended = true
        let alreadyFailed = lifecycle.beginEnding()
        continuation.finish()
        await analyzer.cancelAndFinishNow()
        collector.cancel()
        _ = try? await collector.value
        _ = try? await throttler.close()
        return !alreadyFailed
    }
}
