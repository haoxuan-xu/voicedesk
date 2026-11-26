import Foundation

struct LanguageTag: Equatable, Hashable {
    let primary: String
    let extlangs: [String]
    let script: String?
    let region: String?
    let variants: [String]

    var hasExplicitScriptOrRegion: Bool {
        script != nil || region != nil
    }

    var normalized: String {
        var parts = [primary]
        parts.append(contentsOf: extlangs)
        if let script { parts.append(script) }
        if let region { parts.append(region) }
        parts.append(contentsOf: variants)
        return parts.joined(separator: "-")
    }

    static func parse(_ raw: String) throws -> LanguageTag {
        let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        func invalid(_ reason: String) -> HelperError {
            HelperError.validation("'\(trimmed)' is not a valid language tag: \(reason)")
        }

        let subtags = trimmed.split(
            omittingEmptySubsequences: false,
            whereSeparator: { $0 == "-" || $0 == "_" }
        ).map(String.init)

        guard let first = subtags.first else {
            throw invalid("language code must start with 2 to 8 ASCII letters")
        }
        let primary = first.lowercased()
        guard (2...8).contains(primary.count), isAsciiLetters(primary) else {
            throw invalid("language code must start with 2 to 8 ASCII letters")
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
                    throw invalid("script '\(subtag)' must come before region")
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
        !value.isEmpty && value.utf8.allSatisfy {
            ($0 >= 0x41 && $0 <= 0x5A) || ($0 >= 0x61 && $0 <= 0x7A)
        }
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
