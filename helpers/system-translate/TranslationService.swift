import Foundation
import NaturalLanguage
import Translation

let minimumMacOSMajorVersion = 26

func isSupportedOsVersion(_ version: OperatingSystemVersion) -> Bool {
    version.majorVersion >= minimumMacOSMajorVersion
}

func isSameLanguageAndScript(_ source: Locale.Language, _ target: Locale.Language) -> Bool {
    guard let srcCode = source.languageCode, let dstCode = target.languageCode else {
        return false
    }
    return srcCode == dstCode && source.script == target.script
}

/// Expands candidate language tags with matching script/region variants reported by the system
/// so `NLLanguageRecognizer` accepts broad codes whose recognizer identifiers carry a script.
func buildLanguageConstraints(
    for candidates: [Locale.Language],
    supported: [Locale.Language]
) -> [NLLanguage] {
    var result: [NLLanguage] = []

    func appendKeys(for language: Locale.Language) {
        let minimal = NLLanguage(rawValue: language.minimalIdentifier)
        if !result.contains(minimal) {
            result.append(minimal)
        }
        if let code = language.languageCode?.identifier {
            if let script = language.script?.identifier {
                let codeScript = NLLanguage(rawValue: "\(code)-\(script)")
                if !result.contains(codeScript) {
                    result.append(codeScript)
                }
            }
            let bare = NLLanguage(rawValue: code)
            if !result.contains(bare) {
                result.append(bare)
            }
        }
    }

    for candidate in candidates {
        appendKeys(for: candidate)
        for sup in supported where sup.languageCode == candidate.languageCode {
            appendKeys(for: sup)
        }
    }
    return result
}

func expandSourceOptions(
    explicit: LanguageTag?,
    detected: Locale.Language?,
    candidates: [LanguageTag],
    supported: [Locale.Language]
) -> [Locale.Language] {
    var options: [Locale.Language] = []
    var seenKeys: Set<String> = []

    func appendUnique(_ language: Locale.Language) {
        let key = language.maximalIdentifier
        if seenKeys.insert(key).inserted {
            options.append(language)
        }
    }

    func appendWithBroadVariants(tag: LanguageTag, detectedHint: Locale.Language?) {
        let language = Locale.Language(identifier: tag.normalized)
        appendUnique(language)
        guard !tag.hasExplicitScriptOrRegion else {
            return
        }
        if let detectedHint, detectedHint.languageCode == language.languageCode {
            appendUnique(detectedHint)
        }
        for sup in supported where sup.languageCode == language.languageCode {
            appendUnique(sup)
        }
    }

    if let explicit {
        appendWithBroadVariants(tag: explicit, detectedHint: nil)
        return options
    }

    if candidates.count == 1, let only = candidates.first {
        appendWithBroadVariants(tag: only, detectedHint: nil)
        return options
    }

    guard let detected else {
        return []
    }

    let matchingCandidates = candidates.filter {
        Locale.Language(identifier: $0.normalized).languageCode == detected.languageCode
    }
    if matchingCandidates.isEmpty {
        appendUnique(detected)
        return options
    }

    if let exact = matchingCandidates.first(where: {
        isSameLanguageAndScript(Locale.Language(identifier: $0.normalized), detected)
    }) {
        appendWithBroadVariants(tag: exact, detectedHint: detected)
    }
    for candidate in matchingCandidates {
        appendWithBroadVariants(tag: candidate, detectedHint: detected)
    }
    return options
}

func classifyTranslationError(_ error: Error) -> HelperError {
    if error is CancellationError || TranslationError.alreadyCancelled ~= error {
        return HelperError.cancelled("translation was cancelled")
    }
    if TranslationError.notInstalled ~= error {
        return HelperError.languagePackMissing(
            "offline translation language pack is not installed: \(error.localizedDescription)"
        )
    }
    if TranslationError.unsupportedSourceLanguage ~= error
        || TranslationError.unsupportedTargetLanguage ~= error
        || TranslationError.unsupportedLanguagePairing ~= error
        || TranslationError.unableToIdentifyLanguage ~= error
    {
        return HelperError.unsupportedLanguage(
            "system translation does not support this language or language pair: \(error.localizedDescription)"
        )
    }
    if TranslationError.nothingToTranslate ~= error {
        return HelperError.validation("nothing to translate: \(error.localizedDescription)")
    }
    return HelperError.llmEngine(error.localizedDescription, retryable: false)
}

final class SystemTranslationService {
    private let availability = LanguageAvailability()
    private var cachedSupportedLanguages: [Locale.Language]?
    private var sessions: [String: TranslationSession] = [:]

    func checkAvailability() async -> AvailabilityStatus {
        guard isSupportedOsVersion(ProcessInfo.processInfo.operatingSystemVersion) else {
            return .unavailable(
                reason: .unsupportedOsVersion,
                detail: "system translation requires macOS 26 or later"
            )
        }
        let supported = await loadSupportedLanguages()
        if supported.isEmpty {
            return .unavailable(
                reason: .other,
                detail: "system translation reported no supported languages"
            )
        }
        let identifiers = Set(supported.map(\.minimalIdentifier)).sorted()
        return .available(supportedLanguages: identifiers)
    }

    func checkLanguagePairs(
        _ request: CheckLanguagePairsRequest
    ) async throws -> [LanguagePairStatusItem] {
        guard !request.sourceLanguages.isEmpty else {
            throw HelperError.validation("sourceLanguages must not be empty")
        }
        let targetTag = try LanguageTag.parse(request.targetLanguage)
        var sourceTags: [LanguageTag] = []
        for raw in request.sourceLanguages {
            let tag = try LanguageTag.parse(raw)
            if !sourceTags.contains(tag) {
                sourceTags.append(tag)
            }
        }
        guard isSupportedOsVersion(ProcessInfo.processInfo.operatingSystemVersion) else {
            throw HelperError.unsupportedOsVersion("system translation requires macOS 26 or later")
        }

        let supported = await loadSupportedLanguages()
        let target = Locale.Language(identifier: targetTag.normalized)
        let targetSupported = supported.contains { $0.languageCode == target.languageCode }

        var items: [LanguagePairStatusItem] = []
        items.reserveCapacity(sourceTags.count)
        for sourceTag in sourceTags {
            if !targetSupported {
                items.append(
                    LanguagePairStatusItem(
                        sourceLanguage: sourceTag.normalized,
                        targetLanguage: targetTag.normalized,
                        status: .unsupported
                    )
                )
                continue
            }

            let options = expandSourceOptions(
                explicit: sourceTag,
                detected: nil,
                candidates: [],
                supported: supported
            )
            let pairStatus = await evaluateSourceOptions(options, target: target)
            items.append(
                LanguagePairStatusItem(
                    sourceLanguage: sourceTag.normalized,
                    targetLanguage: targetTag.normalized,
                    status: pairStatus
                )
            )
        }
        return items
    }

    private func evaluateSourceOptions(
        _ options: [Locale.Language],
        target: Locale.Language
    ) async -> LanguagePairStatus {
        guard let primarySource = options.first else {
            return .unsupported
        }
        var hasSupported = false
        for candidateSource in options {
            let status = await availability.status(from: candidateSource, to: target)
            switch status {
            case .installed:
                return .installed
            case .supported:
                hasSupported = true
            case .unsupported:
                continue
            @unknown default:
                continue
            }
        }
        if hasSupported {
            return .notInstalled
        }
        if isSameLanguageAndScript(primarySource, target) {
            return .sameLanguage
        }
        return .unsupported
    }

    func translate(_ request: TranslateRequest) async throws -> TranslatedResult {
        let prepared = try prepareRequest(request)
        guard isSupportedOsVersion(ProcessInfo.processInfo.operatingSystemVersion) else {
            throw HelperError.unsupportedOsVersion("system translation requires macOS 26 or later")
        }

        let supported = await loadSupportedLanguages()
        let target = Locale.Language(identifier: prepared.targetTag.normalized)
        let targetSupported = supported.contains { $0.languageCode == target.languageCode }
        guard targetSupported else {
            throw HelperError.unsupportedLanguage(
                "system translation does not support target language '\(prepared.targetTag.normalized)'"
            )
        }

        let detected = detectSourceLanguageIfNeeded(
            text: prepared.text,
            explicit: prepared.explicitSourceTag,
            candidates: prepared.candidateTags,
            supported: supported
        )
        let sourceOptions = expandSourceOptions(
            explicit: prepared.explicitSourceTag,
            detected: detected,
            candidates: prepared.candidateTags,
            supported: supported
        )
        guard let primarySource = sourceOptions.first else {
            throw HelperError.unsupportedLanguage(
                "could not determine source language for system translation"
            )
        }

        var firstNotInstalled: Locale.Language?
        for candidateSource in sourceOptions {
            let status = await availability.status(from: candidateSource, to: target)
            switch status {
            case .installed:
                return try await runTranslation(
                    text: prepared.text,
                    source: candidateSource,
                    target: target,
                    targetTag: prepared.targetTag.normalized
                )
            case .supported:
                if firstNotInstalled == nil {
                    firstNotInstalled = candidateSource
                }
            case .unsupported:
                continue
            @unknown default:
                continue
            }
        }

        if let missingSource = firstNotInstalled {
            throw HelperError.languagePackMissing(
                "offline translation language pack is not installed for '\(missingSource.minimalIdentifier)' to '\(prepared.targetTag.normalized)'"
            )
        }

        if isSameLanguageAndScript(primarySource, target) {
            return TranslatedResult(
                text: prepared.text,
                sourceLanguage: primarySource.minimalIdentifier,
                targetLanguage: prepared.targetTag.normalized
            )
        }

        throw HelperError.unsupportedLanguage(
            "system translation does not support translating '\(primarySource.minimalIdentifier)' to '\(prepared.targetTag.normalized)'"
        )
    }

    private struct PreparedRequest {
        let text: String
        let explicitSourceTag: LanguageTag?
        let candidateTags: [LanguageTag]
        let targetTag: LanguageTag
    }

    private func prepareRequest(_ request: TranslateRequest) throws -> PreparedRequest {
        guard !request.text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else {
            throw HelperError.validation("text must not be empty")
        }
        let targetTag = try LanguageTag.parse(request.targetLanguage)
        let explicitSourceTag: LanguageTag?
        if let rawSource = request.sourceLanguage {
            explicitSourceTag = try LanguageTag.parse(rawSource)
        } else {
            explicitSourceTag = nil
        }

        var candidateTags: [LanguageTag] = []
        if let rawCandidates = request.sourceLanguageCandidates {
            for raw in rawCandidates {
                let tag = try LanguageTag.parse(raw)
                if !candidateTags.contains(tag) {
                    candidateTags.append(tag)
                }
            }
        }

        return PreparedRequest(
            text: request.text,
            explicitSourceTag: explicitSourceTag,
            candidateTags: candidateTags,
            targetTag: targetTag
        )
    }

    private func loadSupportedLanguages() async -> [Locale.Language] {
        if let cachedSupportedLanguages {
            return cachedSupportedLanguages
        }
        let supported = await availability.supportedLanguages
        if !supported.isEmpty {
            cachedSupportedLanguages = supported
        }
        return supported
    }

    private func detectSourceLanguageIfNeeded(
        text: String,
        explicit: LanguageTag?,
        candidates: [LanguageTag],
        supported: [Locale.Language]
    ) -> Locale.Language? {
        if explicit != nil || candidates.count == 1 {
            return nil
        }

        if !candidates.isEmpty {
            let candidateLanguages = candidates.map { Locale.Language(identifier: $0.normalized) }
            let constraints = buildLanguageConstraints(for: candidateLanguages, supported: supported)
            if !constraints.isEmpty {
                let constrained = NLLanguageRecognizer()
                constrained.languageConstraints = constraints
                constrained.processString(text)
                if let dominant = constrained.dominantLanguage, dominant != .undetermined {
                    return Locale.Language(identifier: dominant.rawValue)
                }
            }
        }

        let unconstrained = NLLanguageRecognizer()
        unconstrained.processString(text)
        if let dominant = unconstrained.dominantLanguage, dominant != .undetermined {
            return Locale.Language(identifier: dominant.rawValue)
        }
        return nil
    }

    private func runTranslation(
        text: String,
        source: Locale.Language,
        target: Locale.Language,
        targetTag: String
    ) async throws -> TranslatedResult {
        let key = "\(source.maximalIdentifier)->\(target.maximalIdentifier)"
        let session = sessions[key] ?? {
            let created = TranslationSession(installedSource: source, target: target)
            sessions[key] = created
            return created
        }()

        do {
            let response = try await session.translate(text)
            return TranslatedResult(
                text: response.targetText,
                sourceLanguage: response.sourceLanguage.minimalIdentifier,
                targetLanguage: targetTag
            )
        } catch {
            sessions.removeValue(forKey: key)
            throw classifyTranslationError(error)
        }
    }
}
