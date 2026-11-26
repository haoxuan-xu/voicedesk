import Foundation
import NaturalLanguage
import Translation

private func require(_ condition: @autoclosure () -> Bool, _ message: String) {
    if !condition() {
        fputs("FAIL: \(message)\n", stderr)
        exit(1)
    }
}

private func testOsVersionCheck() {
    require(
        !isSupportedOsVersion(OperatingSystemVersion(majorVersion: 15, minorVersion: 5, patchVersion: 0)),
        "macOS 15 must be rejected"
    )
    require(
        !isSupportedOsVersion(OperatingSystemVersion(majorVersion: 25, minorVersion: 9, patchVersion: 9)),
        "macOS 25 must be rejected"
    )
    require(
        isSupportedOsVersion(OperatingSystemVersion(majorVersion: 26, minorVersion: 0, patchVersion: 0)),
        "macOS 26.0 must be accepted"
    )
    require(
        isSupportedOsVersion(OperatingSystemVersion(majorVersion: 27, minorVersion: 1, patchVersion: 0)),
        "macOS 27.1 must be accepted"
    )
}

private func testLanguageTagParsing() throws {
    let zhHant = try LanguageTag.parse("  ZH_hant_tw  ")
    require(zhHant.normalized == "zh-Hant-TW", "expected normalized zh-Hant-TW, got \(zhHant.normalized)")
    require(zhHant.hasExplicitScriptOrRegion, "zh-Hant-TW has explicit script and region")

    let bare = try LanguageTag.parse("ko")
    require(bare.normalized == "ko", "expected normalized ko")
    require(!bare.hasExplicitScriptOrRegion, "bare ko has no explicit script or region")

    for bad in ["", "   ", "a", "123", "en--US", "en-US-Latn", "zh-Hans-!"] {
        var failed = false
        do {
            _ = try LanguageTag.parse(bad)
        } catch let error as HelperError {
            failed = error.kind == "validation"
        }
        require(failed, "expected validation error for bad language tag '\(bad)'")
    }
}

private func testSameLanguageAndScript() {
    require(
        isSameLanguageAndScript(Locale.Language(identifier: "en"), Locale.Language(identifier: "en-US")),
        "en and en-US share language and script"
    )
    require(
        isSameLanguageAndScript(Locale.Language(identifier: "zh"), Locale.Language(identifier: "zh-Hans")),
        "zh and zh-Hans share language and script"
    )
    require(
        !isSameLanguageAndScript(Locale.Language(identifier: "zh-Hans"), Locale.Language(identifier: "zh-Hant")),
        "zh-Hans and zh-Hant differ in script"
    )
    require(
        !isSameLanguageAndScript(Locale.Language(identifier: "de"), Locale.Language(identifier: "fr")),
        "de and fr differ in language"
    )
}

private func testLanguageConstraintExpansion() {
    let supported = [
        Locale.Language(identifier: "zh-Hans-CN"),
        Locale.Language(identifier: "zh-Hant-TW"),
        Locale.Language(identifier: "en-Latn-US"),
        Locale.Language(identifier: "ja-Jpan-JP"),
    ]
    let constraints = buildLanguageConstraints(
        for: [Locale.Language(identifier: "zh"), Locale.Language(identifier: "en")],
        supported: supported
    )
    let rawValues = constraints.map(\.rawValue)
    require(rawValues.contains("zh-Hans"), "broad zh must expand to zh-Hans constraint: \(rawValues)")
    require(rawValues.contains("zh-Hant"), "broad zh must expand to zh-Hant constraint: \(rawValues)")
    require(rawValues.contains("en"), "en must be included in constraints: \(rawValues)")
    require(!rawValues.contains("ja"), "unrelated language ja must not be included: \(rawValues)")
}

private func testSourceOptionExpansion() throws {
    let supported = [
        Locale.Language(identifier: "zh-Hans-CN"),
        Locale.Language(identifier: "zh-Hant-TW"),
        Locale.Language(identifier: "en-Latn-US"),
    ]

    let explicitHant = expandSourceOptions(
        explicit: try LanguageTag.parse("zh-Hant"),
        detected: nil,
        candidates: [],
        supported: supported
    )
    require(explicitHant.count == 1, "explicit script tag should not expand to sibling scripts")
    require(explicitHant[0].script?.identifier == "Hant", "expected Hant script")

    let broadZh = expandSourceOptions(
        explicit: nil,
        detected: Locale.Language(identifier: "zh-Hant"),
        candidates: [try LanguageTag.parse("zh"), try LanguageTag.parse("en")],
        supported: supported
    )
    let scripts = broadZh.compactMap { $0.script?.identifier }
    require(scripts.contains("Hans") && scripts.contains("Hant"), "broad zh should consider both scripts: \(scripts)")
}

private func testWireDecodeAndErrorClassification() throws {
    let hello = try WireRequest.decode(from: Data(#"{"type":"hello","protocolVersion":1}"#.utf8))
    require(hello == .hello(HelloRequest(protocolVersion: 1)), "hello v1 should decode")

    let futureHello = try WireRequest.decode(
        from: Data(#"{"type":"hello","protocolVersion":2,"futureField":true}"#.utf8)
    )
    require(
        futureHello == .hello(HelloRequest(protocolVersion: 2)),
        "mismatched protocolVersion with extra fields must decode for version check"
    )

    var rejectedExtraOnV1 = false
    do {
        _ = try WireRequest.decode(from: Data(#"{"type":"hello","protocolVersion":1,"extra":true}"#.utf8))
    } catch {
        rejectedExtraOnV1 = true
    }
    require(rejectedExtraOnV1, "hello v1 with unknown field must fail decoding")

    let pairs = try WireRequest.decode(
        from: Data(
            #"{"type":"checkLanguagePairs","sourceLanguages":["zh","en"],"targetLanguage":"ja"}"#.utf8
        )
    )
    require(
        pairs == .checkLanguagePairs(
            CheckLanguagePairsRequest(
                sourceLanguages: ["zh", "en"],
                targetLanguage: "ja"
            )
        ),
        "checkLanguagePairs request must decode all fields"
    )

    var rejectedUnknownPairs = false
    do {
        _ = try WireRequest.decode(
            from: Data(
                #"{"type":"checkLanguagePairs","sourceLanguages":["zh"],"targetLanguage":"en","extra":1}"#.utf8
            )
        )
    } catch {
        rejectedUnknownPairs = true
    }
    require(rejectedUnknownPairs, "checkLanguagePairs with unknown field must fail decoding")

    let translate = try WireRequest.decode(
        from: Data(
            #"{"type":"translate","text":"bonjour","sourceLanguage":"fr","sourceLanguageCandidates":["fr","de"],"targetLanguage":"de"}"#.utf8
        )
    )
    require(
        translate == .translate(
            TranslateRequest(
                text: "bonjour",
                sourceLanguage: "fr",
                sourceLanguageCandidates: ["fr", "de"],
                targetLanguage: "de"
            )
        ),
        "translate request must decode all fields"
    )

    var rejectedUnknownTranslate = false
    do {
        _ = try WireRequest.decode(
            from: Data(#"{"type":"translate","text":"hi","targetLanguage":"fr","extra":1}"#.utf8)
        )
    } catch {
        rejectedUnknownTranslate = true
    }
    require(rejectedUnknownTranslate, "translate with unknown field must fail decoding")

    require(
        classifyTranslationError(TranslationError.notInstalled).kind == "systemTranslationLanguagePackMissing",
        "notInstalled must map to systemTranslationLanguagePackMissing"
    )
    require(
        classifyTranslationError(TranslationError.unsupportedSourceLanguage).kind == "systemTranslationUnsupportedLanguage",
        "unsupportedSourceLanguage must map to systemTranslationUnsupportedLanguage"
    )
    require(
        classifyTranslationError(TranslationError.unsupportedTargetLanguage).kind == "systemTranslationUnsupportedLanguage",
        "unsupportedTargetLanguage must map to systemTranslationUnsupportedLanguage"
    )
    require(
        classifyTranslationError(TranslationError.unsupportedLanguagePairing).kind == "systemTranslationUnsupportedLanguage",
        "unsupportedLanguagePairing must map to systemTranslationUnsupportedLanguage"
    )
    require(
        classifyTranslationError(TranslationError.unableToIdentifyLanguage).kind == "systemTranslationUnsupportedLanguage",
        "unableToIdentifyLanguage must map to systemTranslationUnsupportedLanguage"
    )
    require(
        classifyTranslationError(TranslationError.alreadyCancelled).kind == "cancelled",
        "alreadyCancelled must map to cancelled"
    )
    require(
        classifyTranslationError(CancellationError()).kind == "cancelled",
        "CancellationError must map to cancelled"
    )
    require(
        classifyTranslationError(TranslationError.nothingToTranslate).kind == "validation",
        "nothingToTranslate must map to validation"
    )
}

@main
struct TranslationServiceTests {
    static func main() {
        do {
            testOsVersionCheck()
            try testLanguageTagParsing()
            testSameLanguageAndScript()
            testLanguageConstraintExpansion()
            try testSourceOptionExpansion()
            try testWireDecodeAndErrorClassification()
            print("Swift system-translate tests passed.")
        } catch {
            fputs("FAIL: unexpected error: \(error)\n", stderr)
            exit(1)
        }
    }
}
