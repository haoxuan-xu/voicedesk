import Foundation

func testLanguageMappingFirstOnly() throws {
    let mapping = try LocaleMapping(
        modelId: "system-speech",
        engineSettings: [
            ("locale.zh-CN", "zh_CN"),
            ("locale.zh-Hans", "zh_CN"),
            ("locale.zh-TW", "zh_TW"),
            ("locale.de-DE", "de_DE"),
            ("locale.de-AT", "de_AT"),
            ("locale.en-US", "en_US"),
            ("locale.en-GB", "en_GB"),
            ("locale.ja-JP", "ja_JP"),
            ("locale.fr-FR", "fr_FR"),
        ]
    )

    let aliasFirst = try mapping.resolveFirst(languagesSpec: "zh-CN+zh-Hans")
    expect(aliasFirst == "zh_CN", "alias pair resolves first locale")

    let zhEn = try mapping.resolveFirst(languagesSpec: "zh-CN+en-US")
    expect(zhEn == "zh_CN", "two distinct languages use the first listed language")

    let enZh = try mapping.resolveFirst(languagesSpec: "en-US+zh-CN")
    expect(enZh == "en_US", "reversed language list uses the first listed language")

    let zhVariants = try mapping.resolveFirst(languagesSpec: "zh-CN+zh-TW")
    expect(zhVariants == "zh_CN", "regional variants use the first listed variant")

    let mappedThenUnmapped = try mapping.resolveFirst(languagesSpec: "zh-CN+sw")
    expect(
        mappedThenUnmapped == "zh_CN",
        "later unmapped language does not block the mapped first language"
    )

    let sixLocales = try mapping.resolveFirst(languagesSpec: "de-DE+de-AT+en-US+en-GB+ja-JP+fr-FR")
    expect(sixLocales == "de_DE", "arbitrary length language list uses the first listed language")

    for invalid in ["sw", "sw+zh-CN"] {
        do {
            _ = try mapping.resolveFirst(languagesSpec: invalid)
            expect(false, "\(invalid) must fail when first language is unmapped")
        } catch let error as WorkerError {
            expect(
                error.kind == "unsupported-language",
                "expected unsupported-language for \(invalid), got \(error.kind)"
            )
        }
    }

    for malformed in ["", "   ", "zh-CN+123"] {
        do {
            _ = try mapping.resolveFirst(languagesSpec: malformed)
            expect(false, "\(malformed) must fail validation")
        } catch let error as WorkerError {
            expect(
                error.kind == "validation",
                "expected validation for '\(malformed)', got \(error.kind)"
            )
        }
    }
}

func testPrimaryLocaleAvailabilityCheck() throws {
    let zh = Locale(identifier: "zh_CN")
    let ja = Locale(identifier: "ja_JP")

    let cached = try SpeechSession.requireInstalledLocale(rawLocale: "zh_CN", availability: .cached)
    expect(cached == nil, "cached locale needs no preheat")

    let installed = try SpeechSession.requireInstalledLocale(
        rawLocale: "zh_CN",
        availability: .installed(zh)
    )
    expect(installed == zh, "installed uncached locale returns resolved locale to preheat")

    do {
        _ = try SpeechSession.requireInstalledLocale(rawLocale: "ja_JP", availability: .missingAsset(ja))
        expect(false, "missing first locale must fail")
    } catch let error as WorkerError {
        expect(
            error.kind == "system-speech-asset-missing",
            "expected system-speech-asset-missing when first locale asset is absent, got \(error.kind)"
        )
    }

    do {
        _ = try SpeechSession.requireInstalledLocale(rawLocale: "xx_ZZ", availability: .unsupported)
        expect(false, "unsupported locale must fail")
    } catch let error as WorkerError {
        expect(
            error.kind == "unsupported-language",
            "expected unsupported-language, got \(error.kind)"
        )
    }
}
