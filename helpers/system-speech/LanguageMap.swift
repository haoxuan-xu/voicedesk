import Foundation

struct LanguageTag: Equatable, Hashable {
    let primary: String
    let extlangs: [String]
    let script: String?
    let region: String?
    let variants: [String]

    var primaryKey: String {
        extlangs.first ?? primary
    }

    var normalized: String {
        var parts = [primary]
        parts.append(contentsOf: extlangs)
        if let script { parts.append(script) }
        if let region { parts.append(region) }
        parts.append(contentsOf: variants)
        return parts.joined(separator: "-")
    }

    /// Ordered from most specific to broadest so lookups respect script/region entries when
    /// configured and fall back to the primary language code only when no narrower entry fits.
    var lookupKeys: [String] {
        var keys: [String] = []
        func appendUnique(_ key: String) {
            if !keys.contains(key) {
                keys.append(key)
            }
        }

        appendUnique(normalized)

        let heads = primaryKey == primary ? [primary] : [primary, primaryKey]
        if let script, let region {
            for head in heads {
                appendUnique("\(head)-\(script)-\(region)")
            }
            for head in heads {
                appendUnique("\(head)-\(script)")
            }
            for head in heads {
                appendUnique("\(head)-\(region)")
            }
        } else if let script {
            for head in heads {
                appendUnique("\(head)-\(script)")
            }
        } else if let region {
            for head in heads {
                appendUnique("\(head)-\(region)")
            }
        }

        appendUnique(primaryKey)
        return keys
    }

    static func parse(_ raw: String) throws -> LanguageTag {
        let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        func invalid(_ reason: String) -> WorkerError {
            WorkerError.validation("'\(trimmed)' is not a language tag: \(reason)")
        }

        let subtags = trimmed.split(
            omittingEmptySubsequences: false,
            whereSeparator: { $0 == "-" || $0 == "_" }
        ).map(String.init)

        guard let first = subtags.first else {
            throw invalid("it must start with a language code of 2 to 8 letters")
        }
        let primary = first.lowercased()
        guard (2...8).contains(primary.count), isAsciiLetters(primary) else {
            throw invalid("it must start with a language code of 2 to 8 letters")
        }

        var extlangs: [String] = []
        var script: String?
        var region: String?
        var variants: [String] = []
        var inExtension = false

        for subtag in subtags.dropFirst() {
            guard !subtag.isEmpty, subtag.count <= 8, isAsciiAlphanumeric(subtag) else {
                throw invalid("'\(subtag)' is not a valid subtag")
            }
            if inExtension || subtag.count == 1 {
                inExtension = true
                variants.append(subtag.lowercased())
                continue
            }
            let isAlpha = isAsciiLetters(subtag)
            let isDigits = isAsciiDigits(subtag)
            let beforeRegion = region == nil && variants.isEmpty
            let beforeScript = script == nil && beforeRegion

            if subtag.count == 3 && isAlpha && beforeScript && extlangs.count < 3 {
                extlangs.append(subtag.lowercased())
            } else if subtag.count == 4 && isAlpha {
                guard beforeScript else {
                    throw invalid("the script '\(subtag)' must come before the region")
                }
                let lower = subtag.lowercased()
                script = lower.prefix(1).uppercased() + lower.dropFirst()
            } else if beforeRegion && ((subtag.count == 2 && isAlpha) || (subtag.count == 3 && isDigits)) {
                region = subtag.uppercased()
            } else {
                variants.append(subtag.lowercased())
            }
        }

        return LanguageTag(
            primary: primary,
            extlangs: extlangs,
            script: script,
            region: region,
            variants: variants
        )
    }

    private static func isAsciiLetters(_ value: String) -> Bool {
        !value.isEmpty && value.utf8.allSatisfy { ($0 >= 0x41 && $0 <= 0x5A) || ($0 >= 0x61 && $0 <= 0x7A) }
    }

    private static func isAsciiDigits(_ value: String) -> Bool {
        !value.isEmpty && value.utf8.allSatisfy { $0 >= 0x30 && $0 <= 0x39 }
    }

    private static func isAsciiAlphanumeric(_ value: String) -> Bool {
        !value.isEmpty && value.utf8.allSatisfy {
            ($0 >= 0x30 && $0 <= 0x39)
                || ($0 >= 0x41 && $0 <= 0x5A)
                || ($0 >= 0x61 && $0 <= 0x7A)
        }
    }
}

struct LocaleMapping {
    static let settingPrefix = "locale."

    private let entries: [String: String]
    private let orderedLocales: [String]

    init(modelId: String, engineSettings: [(String, String)]) throws {
        var entries: [String: String] = [:]
        var orderedLocales: [String] = []

        for (key, value) in engineSettings {
            guard key.hasPrefix(Self.settingPrefix) else { continue }
            let code = String(key.dropFirst(Self.settingPrefix.count))
            let tag: LanguageTag
            do {
                tag = try LanguageTag.parse(code)
            } catch let error as WorkerError {
                throw WorkerError.validation(
                    "model \(modelId): engine setting '\(key)' does not name a language: \(error.message)"
                )
            }
            let localeId = value.trimmingCharacters(in: .whitespacesAndNewlines)
            guard !localeId.isEmpty else {
                throw WorkerError.validation(
                    "model \(modelId): engine setting '\(key)' has an empty locale"
                )
            }
            let normalized = tag.normalized
            guard entries[normalized] == nil else {
                throw WorkerError.validation(
                    "model \(modelId): duplicate locale mapping for '\(normalized)'"
                )
            }
            entries[normalized] = localeId
            if !orderedLocales.contains(localeId) {
                orderedLocales.append(localeId)
            }
        }

        guard !entries.isEmpty else {
            throw WorkerError.validation(
                "model \(modelId): missing '\(Self.settingPrefix)<language>' engine settings"
            )
        }

        self.entries = entries
        self.orderedLocales = orderedLocales
    }

    /// Returns the single target locale when the catalog entry pins recognition to one locale,
    /// or `nil` when the entry covers multiple distinct locales chosen per recognise request.
    func singleLocale(for supportedLanguages: [String]) throws -> String? {
        var parsed: [LanguageTag] = []
        for raw in supportedLanguages {
            let tag = try LanguageTag.parse(raw)
            if !parsed.contains(tag) {
                parsed.append(tag)
            }
        }

        if parsed.count == 1, let only = parsed.first {
            guard let mapped = lookup(only) else {
                throw WorkerError.unsupportedLanguage(
                    "language '\(only.normalized)' has no '\(Self.settingPrefix)' mapping in engine settings"
                )
            }
            return mapped
        }

        if orderedLocales.count == 1 {
            return orderedLocales.first
        }
        return nil
    }

    /// Resolves the first language tag in `languagesSpec` to its configured system locale.
    /// Later languages in the preference list are ignored after syntax validation.
    func resolveFirst(languagesSpec: String) throws -> String {
        let tags = try Self.parseLanguageList(languagesSpec)
        let first = tags[0]
        guard let localeId = lookup(first) else {
            throw WorkerError.unsupportedLanguage(
                "language '\(first.normalized)' has no '\(Self.settingPrefix)' mapping in engine settings"
            )
        }
        return localeId
    }

    private func lookup(_ tag: LanguageTag) -> String? {
        for key in tag.lookupKeys {
            if let localeId = entries[key] {
                return localeId
            }
        }
        return nil
    }

    private static func parseLanguageList(_ spec: String) throws -> [LanguageTag] {
        let trimmed = spec.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else {
            throw WorkerError.validation("at least one language must be given")
        }
        let parts = trimmed.split(
            omittingEmptySubsequences: false,
            whereSeparator: { $0 == "+" || $0 == "/" || $0 == "," }
        )
        var unique: [LanguageTag] = []
        for part in parts {
            let tag = try LanguageTag.parse(String(part))
            if !unique.contains(tag) {
                unique.append(tag)
            }
        }
        guard !unique.isEmpty else {
            throw WorkerError.validation("at least one language must be given")
        }
        return unique
    }
}
