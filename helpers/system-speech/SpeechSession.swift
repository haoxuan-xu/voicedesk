@preconcurrency import AVFAudio
import CoreMedia
import Foundation
import Speech

private let minimumMacOSMajorVersion = 26
private let sampleRateSetting = "sampleRateHz"
private let modelKindAsr = "asr"

struct PreparedLocale: @unchecked Sendable {
    let resolvedLocale: Locale
    let bestFormat: AVAudioFormat?
}

enum LocaleAvailability: Equatable, Sendable {
    case cached
    case installed(Locale)
    case missingAsset(Locale)
    case unsupported
}

final class SpeechSession {
    private struct LoadedState {
        let modelId: String
        let catalogSampleRateHz: UInt32?
        let localeMap: LocaleMapping
        var preparedByRawLocale: [String: PreparedLocale]
    }

    private let analyzerOptions = SpeechAnalyzer.Options(
        priority: .userInitiated,
        modelRetention: .processLifetime
    )
    private var state: LoadedState?

    func load(_ request: LoadRequest) async throws {
        state = nil

        let model = request.model
        guard model.kind == modelKindAsr else {
            throw WorkerError.validation("model \(model.id) is not a speech recognition model")
        }

        let catalogSampleRateHz = try parseSampleRateSetting(
            modelId: model.id,
            engineSettings: model.engineSettings
        )
        let localeMap = try LocaleMapping(
            modelId: model.id,
            engineSettings: model.engineSettings
        )

        try checkSystemAvailability()

        var preparedByRawLocale: [String: PreparedLocale] = [:]
        if let pinnedLocale = try localeMap.singleLocale(for: model.supportedLanguages) {
            preparedByRawLocale[pinnedLocale] = try await prepareLocale(pinnedLocale)
        }

        state = LoadedState(
            modelId: model.id,
            catalogSampleRateHz: catalogSampleRateHz,
            localeMap: localeMap,
            preparedByRawLocale: preparedByRawLocale
        )
    }

    func recognise(_ request: RecogniseRequest, samples: [Float]) async throws -> [String] {
        let (sampleRateHz, prepared) = try await resolveInvocation(
            requestedSampleRateHz: request.sampleRateHz,
            languagesSpec: request.languages
        )

        if samples.isEmpty {
            return []
        }

        return try await BatchTranscriber.transcribeSingle(
            samples: samples,
            sampleRateHz: sampleRateHz,
            prepared: prepared,
            analyzerOptions: analyzerOptions
        )
    }

    func startSession(
        _ request: StartSessionRequest,
        writer: ReplyWriter
    ) async throws -> ActiveSpeechStream {
        let (sampleRateHz, prepared) = try await resolveInvocation(
            requestedSampleRateHz: request.sampleRateHz,
            languagesSpec: request.languages
        )
        return try await ActiveSpeechStream.start(
            sampleRateHz: sampleRateHz,
            prepared: prepared,
            analyzerOptions: analyzerOptions,
            partialMinIntervalMs: request.partialMinIntervalMs,
            writer: writer
        )
    }

    private func resolveInvocation(
        requestedSampleRateHz: UInt32,
        languagesSpec: String
    ) async throws -> (UInt32, PreparedLocale) {
        guard var current = state else {
            throw WorkerError.asrEngine("no model is loaded in this worker")
        }

        let sampleRateHz: UInt32
        if requestedSampleRateHz > 0 {
            sampleRateHz = requestedSampleRateHz
        } else if let fallback = current.catalogSampleRateHz {
            sampleRateHz = fallback
        } else {
            throw WorkerError.validation("sample rate must be greater than zero")
        }

        let rawLocale = try current.localeMap.resolveFirst(languagesSpec: languagesSpec)
        if let cached = current.preparedByRawLocale[rawLocale] {
            return (sampleRateHz, cached)
        }

        let prepared = try await prepareLocale(rawLocale)
        current.preparedByRawLocale[rawLocale] = prepared
        state = current
        return (sampleRateHz, prepared)
    }

    private func inspectLocaleAvailability(_ rawLocale: String) async -> LocaleAvailability {
        let requested = Locale(identifier: rawLocale)
        guard let resolved = await SpeechTranscriber.supportedLocale(equivalentTo: requested) else {
            return .unsupported
        }
        let probe = SpeechTranscriber(locale: resolved, preset: .transcription)
        let installed = await isLocaleInstalled(resolved, module: probe)
        return installed ? .installed(resolved) : .missingAsset(resolved)
    }

    /// Requires the selected locale to be supported by the OS and installed on device.
    /// Returns the resolved locale to preheat, or `nil` when already cached.
    static func requireInstalledLocale(
        rawLocale: String,
        availability: LocaleAvailability
    ) throws -> Locale? {
        switch availability {
        case .cached:
            return nil
        case .installed(let resolved):
            return resolved
        case .missingAsset(let resolved):
            throw Self.missingAssetError(for: resolved)
        case .unsupported:
            throw WorkerError.unsupportedLanguage(
                "system speech recognition does not support locale '\(rawLocale)'"
            )
        }
    }

    private func checkSystemAvailability() throws {
        let minimum = OperatingSystemVersion(
            majorVersion: minimumMacOSMajorVersion,
            minorVersion: 0,
            patchVersion: 0
        )
        guard ProcessInfo.processInfo.isOperatingSystemAtLeast(minimum) else {
            throw WorkerError.unsupported("system speech recognition requires macOS 26 or later")
        }
        guard SpeechTranscriber.isAvailable else {
            throw WorkerError.unsupported("system speech recognition is not available on this system")
        }
    }

    private func prepareLocale(_ rawLocale: String) async throws -> PreparedLocale {
        let availability = await inspectLocaleAvailability(rawLocale)
        guard let resolved = try Self.requireInstalledLocale(
            rawLocale: rawLocale,
            availability: availability
        ) else {
            throw WorkerError.asrEngine("locale '\(rawLocale)' was unexpectedly marked cached")
        }
        return try await preheatResolvedLocale(resolved)
    }

    private func preheatResolvedLocale(_ resolved: Locale) async throws -> PreparedLocale {
        let probe = SpeechTranscriber(locale: resolved, preset: .transcription)
        let bestFormat = await SpeechAnalyzer.bestAvailableAudioFormat(compatibleWith: [probe])
        let preheatAnalyzer = SpeechAnalyzer(modules: [probe], options: analyzerOptions)
        do {
            try await preheatAnalyzer.prepareToAnalyze(in: bestFormat)
        } catch {
            await preheatAnalyzer.cancelAndFinishNow()
            throw WorkerError.asrEngine(
                "failed to prepare system speech model for '\(resolved.identifier)': \(error.localizedDescription)"
            )
        }
        await preheatAnalyzer.cancelAndFinishNow()
        return PreparedLocale(resolvedLocale: resolved, bestFormat: bestFormat)
    }

    /// AssetInventory.status reports `.supported` rather than `.installed` for preinstalled or
    /// sibling-language assets that have not yet been reserved by this binary, so installedLocales
    /// is checked as well without triggering any download or reservation.
    private func isLocaleInstalled(_ resolved: Locale, module: SpeechTranscriber) async -> Bool {
        if await AssetInventory.status(forModules: [module]) == .installed {
            return true
        }
        let installedLocales = await SpeechTranscriber.installedLocales
        return installedLocales.contains { Self.sameLocale($0, resolved) }
    }

    private func parseSampleRateSetting(
        modelId: String,
        engineSettings: [(String, String)]
    ) throws -> UInt32? {
        guard let (_, rawValue) = engineSettings.first(where: { $0.0 == sampleRateSetting }) else {
            return nil
        }
        let trimmed = rawValue.trimmingCharacters(in: .whitespacesAndNewlines)
        guard let rate = UInt32(trimmed), rate > 0 else {
            throw WorkerError.validation(
                "model \(modelId): engine setting '\(sampleRateSetting)' is not a usable sample rate: '\(rawValue)'"
            )
        }
        return rate
    }

    static func missingAssetError(for locale: Locale) -> WorkerError {
        WorkerError.systemSpeechAssetMissing(
            "system speech asset for locale '\(locale.identifier)' is not installed"
        )
    }

    static func sameLocale(_ lhs: Locale, _ rhs: Locale) -> Bool {
        if lhs == rhs {
            return true
        }
        if lhs.identifier(.bcp47) == rhs.identifier(.bcp47) {
            return true
        }
        return lhs.identifier(.icu) == rhs.identifier(.icu)
    }
}
