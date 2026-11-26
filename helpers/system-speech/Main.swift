import Darwin
import Dispatch
import Foundation

private final class RecogniseCancellation: @unchecked Sendable {
    private let lock = NSLock()
    private var cancelled = false
    private var task: Task<[String], Error>?

    var isCancelled: Bool {
        lock.lock()
        defer { lock.unlock() }
        return cancelled
    }

    func attach(_ newTask: Task<[String], Error>) {
        lock.lock()
        task = newTask
        let shouldCancel = cancelled
        lock.unlock()
        if shouldCancel {
            newTask.cancel()
        }
    }

    func cancel() {
        lock.lock()
        cancelled = true
        let running = task
        lock.unlock()
        running?.cancel()
    }
}

private enum IncomingRequest: Sendable {
    case load(LoadRequest)
    case recognise(RecogniseRequest, [Float], RecogniseCancellation)
    case startSession(StartSessionRequest)
    case pushAudio([Float])
    case finishSession
    case cancelSession
    case assetStatus(AssetStatusRequest)
    case installAsset(InstallAssetRequest)
    case cancelAssetInstall
    case releaseAsset(ReleaseAssetRequest)
}

@main
struct SystemSpeechWorker {
    static func main() {
        closeInheritedFileDescriptors()
        Task {
            do {
                try await run()
                Darwin.exit(EXIT_SUCCESS)
            } catch {
                fputs("system-speech worker: \(error)\n", stderr)
                Darwin.exit(EXIT_FAILURE)
            }
        }
        dispatchMain()
    }

    private static func run() async throws {
        let writer = try ReplyWriter.open()
        let reader = PipeReader(fd: STDIN_FILENO)
        let session = SpeechSession()
        let initialParent = getppid()
        var parentWatcherStarted = false
        var activeStream: ActiveSpeechStream?
        var activeInstall: ActiveAssetInstall?

        func ensureParentWatcher(_ everyMs: UInt64) {
            if !parentWatcherStarted {
                parentWatcherStarted = true
                watchParent(initialParent: initialParent, everyMs: everyMs)
            }
        }

        let requests = startRequestReader(reader)

        do {
            for try await incoming in requests {
                switch incoming {
                case .load(let loadRequest):
                    ensureParentWatcher(loadRequest.workerParentCheckMs)
                    if let current = activeStream {
                        _ = await current.cancel()
                        activeStream = nil
                    }
                    let reply: WireReply
                    do {
                        try await session.load(loadRequest)
                        reply = .loaded
                    } catch {
                        reply = .failed(wireError(from: error))
                    }
                    try writer.write(reply)

                case .recognise(let recogniseRequest, let samples, let cancellation):
                    let reply: WireReply
                    if activeStream != nil {
                        reply = .failed(
                            WorkerError.asrEngine(
                                "a streaming session is already active in this worker"
                            ).wireError
                        )
                    } else if cancellation.isCancelled {
                        reply = .failed(
                            WorkerError.cancelled("the recognition was stopped").wireError
                        )
                    } else {
                        let task = Task<[String], Error> {
                            try await session.recognise(
                                recogniseRequest,
                                samples: samples
                            )
                        }
                        cancellation.attach(task)
                        do {
                            let segments = try await task.value
                            reply = .textSegments(segments)
                        } catch is CancellationError {
                            reply = .failed(
                                WorkerError.cancelled("the recognition was stopped").wireError
                            )
                        } catch {
                            reply = .failed(wireError(from: error))
                        }
                    }
                    try writer.write(reply)

                case .startSession(let startRequest):
                    let reply: WireReply
                    if activeStream != nil {
                        reply = .failed(
                            WorkerError.asrEngine(
                                "a streaming session is already active in this worker"
                            ).wireError
                        )
                    } else {
                        do {
                            activeStream = try await session.startSession(
                                startRequest,
                                writer: writer
                            )
                            reply = .sessionStarted
                        } catch {
                            reply = .failed(wireError(from: error))
                        }
                    }
                    try writer.write(reply)

                case .pushAudio(let samples):
                    guard let current = activeStream else {
                        try writer.write(
                            .failed(
                                WorkerError.asrEngine(
                                    "no streaming session is active in this worker"
                                ).wireError
                            )
                        )
                        continue
                    }
                    do {
                        try current.push(samples: samples)
                    } catch {
                        let shouldReport = await current.cancel()
                        activeStream = nil
                        if shouldReport {
                            try writer.write(.failed(wireError(from: error)))
                        }
                    }

                case .finishSession:
                    guard let current = activeStream else {
                        try writer.write(
                            .failed(
                                WorkerError.asrEngine(
                                    "no streaming session is active in this worker"
                                ).wireError
                            )
                        )
                        continue
                    }
                    activeStream = nil
                    do {
                        if let segments = try await current.finish() {
                            try writer.write(.sessionFinished(segments))
                        }
                    } catch {
                        try writer.write(.failed(wireError(from: error)))
                    }

                case .cancelSession:
                    guard let current = activeStream else {
                        try writer.write(
                            .failed(
                                WorkerError.asrEngine(
                                    "no streaming session is active in this worker"
                                ).wireError
                            )
                        )
                        continue
                    }
                    activeStream = nil
                    if await current.cancel() {
                        try writer.write(.sessionCancelled)
                    }

                case .assetStatus(let statusRequest):
                    ensureParentWatcher(statusRequest.workerParentCheckMs)
                    let status = await AssetManager.queryStatus(locales: statusRequest.locales)
                    try writer.write(.assetStatus(status))

                case .installAsset(let installRequest):
                    ensureParentWatcher(installRequest.workerParentCheckMs)
                    if let current = activeInstall, current.isFinished {
                        activeInstall = nil
                    }
                    if activeInstall != nil {
                        try writer.write(
                            .failed(
                                WorkerError.alreadyExists(
                                    "an asset installation is already active in this worker"
                                ).wireError
                            )
                        )
                    } else {
                        activeInstall = AssetManager.startInstall(
                            locale: installRequest.locale,
                            progressPollMs: installRequest.progressPollMs,
                            zeroProgressIndeterminateMs: installRequest.zeroProgressIndeterminateMs,
                            writer: writer
                        )
                    }

                case .cancelAssetInstall:
                    guard let current = activeInstall else {
                        try writer.write(
                            .failed(
                                WorkerError.asrEngine(
                                    "no asset installation is active in this worker"
                                ).wireError
                            )
                        )
                        continue
                    }
                    activeInstall = nil
                    await current.cancel()

                case .releaseAsset(let releaseRequest):
                    ensureParentWatcher(releaseRequest.workerParentCheckMs)
                    let reply: WireReply
                    do {
                        let released = try await AssetManager.release(
                            locale: releaseRequest.locale
                        )
                        reply = .assetReleased(released)
                    } catch {
                        reply = .failed(wireError(from: error))
                    }
                    try writer.write(reply)
                }
            }
        } catch {
            if let current = activeStream {
                _ = await current.cancel()
                activeStream = nil
            }
            if let current = activeInstall {
                await current.cancel()
                activeInstall = nil
            }
            throw error
        }

        if let current = activeStream {
            _ = await current.cancel()
            activeStream = nil
        }
        if let current = activeInstall {
            await current.cancel()
            activeInstall = nil
        }
    }

    /// Reads blocking stdin frames on a dedicated OS thread so blocking reads never starve the
    /// Swift cooperative thread pool while `SpeechAnalyzer` emits streaming results.
    private static func startRequestReader(
        _ reader: PipeReader
    ) -> AsyncThrowingStream<IncomingRequest, Error> {
        AsyncThrowingStream { continuation in
            Thread.detachNewThread {
                var activeRecogniseCancel: RecogniseCancellation?
                do {
                    while let line = try reader.readLine() {
                        let request = try WireRequest.decode(from: line)
                        switch request {
                        case .load(let req):
                            activeRecogniseCancel = nil
                            continuation.yield(.load(req))
                        case .recognise(let req):
                            let samples = try reader.readSamples(count: req.samples)
                            let cancellation = RecogniseCancellation()
                            activeRecogniseCancel = cancellation
                            continuation.yield(.recognise(req, samples, cancellation))
                        case .cancelRecognise:
                            activeRecogniseCancel?.cancel()
                            activeRecogniseCancel = nil
                        case .startSession(let req):
                            activeRecogniseCancel = nil
                            continuation.yield(.startSession(req))
                        case .pushAudio(let req):
                            let samples = try reader.readSamples(count: req.samples)
                            continuation.yield(.pushAudio(samples))
                        case .finishSession:
                            continuation.yield(.finishSession)
                        case .cancelSession:
                            continuation.yield(.cancelSession)
                        case .assetStatus(let req):
                            continuation.yield(.assetStatus(req))
                        case .installAsset(let req):
                            continuation.yield(.installAsset(req))
                        case .cancelAssetInstall:
                            continuation.yield(.cancelAssetInstall)
                        case .releaseAsset(let req):
                            continuation.yield(.releaseAsset(req))
                        }
                    }
                    continuation.finish()
                } catch {
                    continuation.finish(throwing: error)
                }
            }
        }
    }

    private static func wireError(from error: Error) -> WireError {
        if let workerError = error as? WorkerError {
            return workerError.wireError
        }
        return WireError(
            kind: "asr-engine",
            message: error.localizedDescription,
            retryable: false
        )
    }

    /// Exits when the parent process dies so a crashed main program cannot leave an orphaned
    /// helper behind while a recognition or load is in flight.
    private static func watchParent(initialParent: pid_t, everyMs: UInt64) {
        let intervalSecs = Double(max(everyMs, 1)) / 1000.0
        Thread.detachNewThread {
            while getppid() == initialParent {
                Thread.sleep(forTimeInterval: intervalSecs)
            }
            Darwin._exit(EXIT_FAILURE)
        }
    }
}

/// Closes every inherited file descriptor above stderr before any runtime subsystem or framework
/// opens its own descriptors.
///
/// On macOS, creating a pipe and marking it close-on-exec are separate calls, so concurrent
/// subprocess spawns in the parent can leak a sibling's pipe write end into this process; if this
/// helper outlives that sibling, the parent blocks waiting for EOF forever. Collects open
/// descriptors and closes `/dev/fd` before closing them so the directory descriptor is not closed
/// mid-iteration and the descriptor table is not mutated while enumerated.
private func closeInheritedFileDescriptors() {
    let firstFd = STDERR_FILENO + 1
    if let dir = Darwin.opendir("/dev/fd") {
        let dirFd = Darwin.dirfd(dir)
        var fds: [Int32] = []
        while let entry = Darwin.readdir(dir) {
            let name = withUnsafePointer(to: entry.pointee.d_name) { ptr in
                ptr.withMemoryRebound(
                    to: CChar.self,
                    capacity: MemoryLayout.size(ofValue: entry.pointee.d_name)
                ) {
                    String(cString: $0)
                }
            }
            if let fd = Int32(name), fd >= firstFd, fd != dirFd {
                fds.append(fd)
            }
        }
        Darwin.closedir(dir)
        for fd in fds {
            Darwin.close(fd)
        }
        return
    }

    let openMax = Darwin.sysconf(_SC_OPEN_MAX)
    guard openMax > 0 else {
        return
    }
    let upper = Int32(clamping: openMax)
    if firstFd < upper {
        for fd in firstFd..<upper {
            Darwin.close(fd)
        }
    }
}
