import Dispatch
import Foundation
import Speech

private let minimumAssetMacOSMajorVersion = 26

func classifyAssetLocaleState(
    inventoryStatus: AssetInventory.Status,
    installedOnDevice: Bool
) -> AssetLocaleState {
    switch inventoryStatus {
    case .unsupported:
        return .unsupported
    case .downloading:
        return .downloading
    case .installed:
        return .installed
    case .supported:
        return installedOnDevice ? .installed : .downloadable
    @unknown default:
        return .unsupported
    }
}

func isCancellationError(_ error: Error, progressCancelled: Bool) -> Bool {
    if progressCancelled || error is CancellationError {
        return true
    }
    let nsError = error as NSError
    if nsError.domain == NSCocoaErrorDomain && nsError.code == NSUserCancelledError {
        return true
    }
    if nsError.domain == NSURLErrorDomain && nsError.code == NSURLErrorCancelled {
        return true
    }
    return false
}

func classifyAssetError(_ error: Error) -> WorkerError {
    if let workerError = error as? WorkerError {
        return workerError
    }
    if let speechError = error as? SFSpeechError {
        switch speechError.code {
        case .tooManyAssetLocalesAllocated:
            return WorkerError.systemSpeechQuotaFull(
                "system speech reserved locale quota is full: \(speechError.localizedDescription)"
            )
        case .cannotAllocateUnsupportedLocale:
            return WorkerError.unsupportedLanguage(
                "system speech does not support this locale: \(speechError.localizedDescription)"
            )
        default:
            break
        }
    }
    let nsError = error as NSError
    if nsError.domain == SFSpeechErrorDomain {
        if nsError.code == SFSpeechError.Code.tooManyAssetLocalesAllocated.rawValue {
            return WorkerError.systemSpeechQuotaFull(
                "system speech reserved locale quota is full: \(nsError.localizedDescription)"
            )
        }
        if nsError.code == SFSpeechError.Code.cannotAllocateUnsupportedLocale.rawValue {
            return WorkerError.unsupportedLanguage(
                "system speech does not support this locale: \(nsError.localizedDescription)"
            )
        }
    }
    if nsError.domain == NSURLErrorDomain {
        return WorkerError.network("system speech asset download failed: \(nsError.localizedDescription)")
    }
    return WorkerError.modelStore(
        "system speech asset operation failed: \(nsError.localizedDescription)"
    )
}

enum AssetManager {
    private static func isSystemAvailable() -> Bool {
        let minimum = OperatingSystemVersion(
            majorVersion: minimumAssetMacOSMajorVersion,
            minorVersion: 0,
            patchVersion: 0
        )
        return ProcessInfo.processInfo.isOperatingSystemAtLeast(minimum)
            && SpeechTranscriber.isAvailable
    }

    static func queryStatus(locales: [String]) async -> AssetStatusReply {
        guard isSystemAvailable() else {
            return AssetStatusReply(
                available: false,
                maxReservedLocales: 0,
                reservedLocales: [],
                locales: locales.map {
                    LocaleAssetStatus(
                        locale: $0,
                        resolvedLocale: nil,
                        state: .unsupported,
                        reserved: false
                    )
                }
            )
        }

        let maxReserved = max(0, AssetInventory.maximumReservedLocales)
        let reserved = await AssetInventory.reservedLocales
        let installed = await SpeechTranscriber.installedLocales
        let reservedIds = sortedIdentifiers(reserved)

        var statuses: [LocaleAssetStatus] = []
        statuses.reserveCapacity(locales.count)
        for raw in locales {
            let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
            guard !trimmed.isEmpty,
                let resolved = await SpeechTranscriber.supportedLocale(
                    equivalentTo: Locale(identifier: trimmed)
                )
            else {
                statuses.append(
                    LocaleAssetStatus(
                        locale: raw,
                        resolvedLocale: nil,
                        state: .unsupported,
                        reserved: false
                    )
                )
                continue
            }

            let module = SpeechTranscriber(locale: resolved, preset: .transcription)
            let invStatus = await AssetInventory.status(forModules: [module])
            let onDevice = installed.contains { SpeechSession.sameLocale($0, resolved) }
            let isReserved = reserved.contains { SpeechSession.sameLocale($0, resolved) }
            let state = classifyAssetLocaleState(
                inventoryStatus: invStatus,
                installedOnDevice: onDevice
            )
            statuses.append(
                LocaleAssetStatus(
                    locale: raw,
                    resolvedLocale: resolved.identifier,
                    state: state,
                    reserved: isReserved
                )
            )
        }

        return AssetStatusReply(
            available: true,
            maxReservedLocales: maxReserved,
            reservedLocales: reservedIds,
            locales: statuses
        )
    }

    static func release(locale rawLocale: String) async throws -> AssetReleasedReply {
        let trimmed = rawLocale.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else {
            throw WorkerError.validation("locale to release must not be empty")
        }
        guard isSystemAvailable() else {
            throw WorkerError.unsupported("system speech recognition is not available on this system")
        }

        let requested = Locale(identifier: trimmed)
        let currentReserved = await AssetInventory.reservedLocales
        let target =
            currentReserved.first { SpeechSession.sameLocale($0, requested) }
            ?? requested
        let released = await AssetInventory.release(reservedLocale: target)
        let remaining = await AssetInventory.reservedLocales
        return AssetReleasedReply(
            locale: rawLocale,
            released: released,
            reservedLocales: sortedIdentifiers(remaining),
            maxReservedLocales: max(0, AssetInventory.maximumReservedLocales)
        )
    }

    static func startInstall(
        locale rawLocale: String,
        progressPollMs: UInt64,
        zeroProgressIndeterminateMs: UInt64,
        writer: ReplyWriter
    ) -> ActiveAssetInstall {
        ActiveAssetInstall(
            rawLocale: rawLocale,
            progressPollMs: progressPollMs,
            zeroProgressIndeterminateMs: zeroProgressIndeterminateMs,
            writer: writer
        )
    }

    static func sortedIdentifiers(_ locales: [Locale]) -> [String] {
        Array(Set(locales.map(\.identifier))).sorted()
    }
}

/// Coordinates cancellation and single-terminal-reply delivery between the stdin request loop and
/// the background `AssetInstallationRequest.downloadAndInstall()` task.
final class InstallLifecycle: @unchecked Sendable {
    private let lock = NSLock()
    private var cancelled = false
    private var terminalSent = false
    private var activeProgress: Progress?
    private var lastProgress: AssetProgressReply?
    private var progressTracker: AssetProgressTracker

    init(zeroProgressIndeterminateMs: UInt64) {
        self.progressTracker = AssetProgressTracker(
            zeroProgressIndeterminateMs: zeroProgressIndeterminateMs
        )
    }

    var isFinished: Bool {
        lock.lock()
        defer { lock.unlock() }
        return terminalSent
    }

    var isCancelled: Bool {
        lock.lock()
        defer { lock.unlock() }
        return cancelled
    }

    /// Registers the active `Progress` handle; returns `false` if cancellation was already requested.
    func attach(progress: Progress) -> Bool {
        lock.lock()
        defer { lock.unlock() }
        if cancelled {
            progress.cancel()
            return false
        }
        activeProgress = progress
        return true
    }

    func requestCancel() {
        let progressToCancel: Progress?
        lock.lock()
        cancelled = true
        progressToCancel = activeProgress
        lock.unlock()
        progressToCancel?.cancel()
    }

    func emitTrackedProgress(
        locale: String,
        completedUnitCount: Int64,
        totalUnitCount: Int64,
        fractionCompleted: Double,
        isIndeterminate: Bool,
        nowNs: UInt64,
        writer: ReplyWriter
    ) {
        lock.lock()
        if terminalSent || cancelled {
            lock.unlock()
            return
        }
        let reply = progressTracker.snapshot(
            locale: locale,
            completedUnitCount: completedUnitCount,
            totalUnitCount: totalUnitCount,
            fractionCompleted: fractionCompleted,
            isIndeterminate: isIndeterminate,
            nowNs: nowNs
        )
        if lastProgress == reply {
            lock.unlock()
            return
        }
        lastProgress = reply
        lock.unlock()
        _ = try? writer.write(.assetProgress(reply))
    }

    /// Emits a terminal reply at most once; returns `true` when this call emitted it.
    @discardableResult
    func finishOnce(with reply: WireReply, writer: ReplyWriter) -> Bool {
        lock.lock()
        if terminalSent {
            lock.unlock()
            return false
        }
        terminalSent = true
        activeProgress = nil
        lock.unlock()
        _ = try? writer.write(reply)
        return true
    }
}

final class ActiveAssetInstall: @unchecked Sendable {
    private let lifecycle: InstallLifecycle
    private let writer: ReplyWriter
    private var task: Task<Void, Never>?

    init(
        rawLocale: String,
        progressPollMs: UInt64,
        zeroProgressIndeterminateMs: UInt64,
        writer: ReplyWriter
    ) {
        let lifecycle = InstallLifecycle(
            zeroProgressIndeterminateMs: zeroProgressIndeterminateMs
        )
        self.lifecycle = lifecycle
        self.writer = writer
        self.task = Task {
            await Self.run(
                rawLocale: rawLocale,
                progressPollMs: progressPollMs,
                lifecycle: lifecycle,
                writer: writer
            )
        }
    }

    var isFinished: Bool {
        lifecycle.isFinished
    }

    func cancel() async {
        lifecycle.requestCancel()
        task?.cancel()
        if let task {
            await task.value
        }
        lifecycle.finishOnce(with: .assetInstallCancelled, writer: writer)
    }

    private static func run(
        rawLocale: String,
        progressPollMs: UInt64,
        lifecycle: InstallLifecycle,
        writer: ReplyWriter
    ) async {
        let trimmed = rawLocale.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else {
            lifecycle.finishOnce(
                with: .failed(WorkerError.validation("locale to install must not be empty").wireError),
                writer: writer
            )
            return
        }

        let minimum = OperatingSystemVersion(
            majorVersion: minimumAssetMacOSMajorVersion,
            minorVersion: 0,
            patchVersion: 0
        )
        guard ProcessInfo.processInfo.isOperatingSystemAtLeast(minimum),
            SpeechTranscriber.isAvailable
        else {
            lifecycle.finishOnce(
                with: .failed(
                    WorkerError.unsupported(
                        "system speech recognition is not available on this system"
                    ).wireError
                ),
                writer: writer
            )
            return
        }

        guard let resolved = await SpeechTranscriber.supportedLocale(
            equivalentTo: Locale(identifier: trimmed)
        ) else {
            lifecycle.finishOnce(
                with: .failed(
                    WorkerError.unsupportedLanguage(
                        "system speech recognition does not support locale '\(rawLocale)'"
                    ).wireError
                ),
                writer: writer
            )
            return
        }

        if lifecycle.isCancelled || Task.isCancelled {
            lifecycle.finishOnce(with: .assetInstallCancelled, writer: writer)
            return
        }

        let module = SpeechTranscriber(locale: resolved, preset: .transcription)
        let request: AssetInstallationRequest?
        do {
            request = try await AssetInventory.assetInstallationRequest(supporting: [module])
        } catch {
            if isCancellationError(error, progressCancelled: lifecycle.isCancelled) {
                lifecycle.finishOnce(with: .assetInstallCancelled, writer: writer)
            } else {
                lifecycle.finishOnce(with: .failed(classifyAssetError(error).wireError), writer: writer)
            }
            return
        }

        if lifecycle.isCancelled || Task.isCancelled {
            request?.progress.cancel()
            lifecycle.finishOnce(with: .assetInstallCancelled, writer: writer)
            return
        }

        guard let request else {
            let reserved = await AssetInventory.reservedLocales
            lifecycle.finishOnce(
                with: .assetInstalled(
                    AssetInstalledReply(
                        locale: rawLocale,
                        resolvedLocale: resolved.identifier,
                        reservedLocales: AssetManager.sortedIdentifiers(reserved),
                        maxReservedLocales: max(0, AssetInventory.maximumReservedLocales)
                    )
                ),
                writer: writer
            )
            return
        }

        let progress = request.progress
        guard lifecycle.attach(progress: progress) else {
            lifecycle.finishOnce(with: .assetInstallCancelled, writer: writer)
            return
        }

        let emitProgress: @Sendable () -> Void = {
            lifecycle.emitTrackedProgress(
                locale: rawLocale,
                completedUnitCount: progress.completedUnitCount,
                totalUnitCount: progress.totalUnitCount,
                fractionCompleted: progress.fractionCompleted,
                isIndeterminate: progress.isIndeterminate,
                nowNs: DispatchTime.now().uptimeNanoseconds,
                writer: writer
            )
        }

        emitProgress()
        let fractionObserver = progress.observe(\.fractionCompleted, options: [.new]) { _, _ in
            emitProgress()
        }
        let completedObserver = progress.observe(\.completedUnitCount, options: [.new]) { _, _ in
            emitProgress()
        }
        let pollMs = max(progressPollMs, 1)
        let pollIntervalNs = pollMs.multipliedReportingOverflow(by: nanosecondsPerMillisecond).overflow
            ? UInt64.max
            : pollMs * nanosecondsPerMillisecond
        let pollTask = Task {
            while !Task.isCancelled {
                try? await Task.sleep(nanoseconds: pollIntervalNs)
                if Task.isCancelled { break }
                emitProgress()
            }
        }

        do {
            try await request.downloadAndInstall()
            pollTask.cancel()
            await pollTask.value
            fractionObserver.invalidate()
            completedObserver.invalidate()

            if lifecycle.isCancelled || progress.isCancelled || Task.isCancelled {
                lifecycle.finishOnce(with: .assetInstallCancelled, writer: writer)
                return
            }

            let reserved = await AssetInventory.reservedLocales
            lifecycle.finishOnce(
                with: .assetInstalled(
                    AssetInstalledReply(
                        locale: rawLocale,
                        resolvedLocale: resolved.identifier,
                        reservedLocales: AssetManager.sortedIdentifiers(reserved),
                        maxReservedLocales: max(0, AssetInventory.maximumReservedLocales)
                    )
                ),
                writer: writer
            )
        } catch {
            pollTask.cancel()
            await pollTask.value
            fractionObserver.invalidate()
            completedObserver.invalidate()

            if isCancellationError(
                error,
                progressCancelled: lifecycle.isCancelled || progress.isCancelled
            ) {
                lifecycle.finishOnce(with: .assetInstallCancelled, writer: writer)
            } else {
                lifecycle.finishOnce(with: .failed(classifyAssetError(error).wireError), writer: writer)
            }
        }
    }
}
