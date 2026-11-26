import Foundation
import Speech

func testWireRoundtripAndStrictKeys() throws {
    let validStatus = Data(
        #"{"assetStatus":{"locales":["en_US","ja_JP"],"workerParentCheckMs":1000}}"#.utf8
    )
    switch try WireRequest.decode(from: validStatus) {
    case .assetStatus(let req):
        expect(req.locales == ["en_US", "ja_JP"], "assetStatus locales")
        expect(req.workerParentCheckMs == 1000, "assetStatus parent check")
    default:
        expect(false, "expected assetStatus")
    }

    let validInstall = Data(
        #"{"installAsset":{"locale":"ja_JP","workerParentCheckMs":500,"progressPollMs":250,"zeroProgressIndeterminateMs":2000}}"#.utf8
    )
    switch try WireRequest.decode(from: validInstall) {
    case .installAsset(let req):
        expect(req.locale == "ja_JP", "installAsset locale")
        expect(req.workerParentCheckMs == 500, "installAsset parent check")
        expect(req.progressPollMs == 250, "installAsset progress poll")
        expect(req.zeroProgressIndeterminateMs == 2000, "installAsset zero progress threshold")
    default:
        expect(false, "expected installAsset")
    }

    let validCancelRecognise = Data(#""cancelRecognise""#.utf8)
    switch try WireRequest.decode(from: validCancelRecognise) {
    case .cancelRecognise:
        break
    default:
        expect(false, "expected cancelRecognise")
    }

    let validCancel = Data(#""cancelAssetInstall""#.utf8)
    switch try WireRequest.decode(from: validCancel) {
    case .cancelAssetInstall:
        break
    default:
        expect(false, "expected cancelAssetInstall")
    }

    let validRelease = Data(
        #"{"releaseAsset":{"locale":"zh_TW","workerParentCheckMs":500}}"#.utf8
    )
    switch try WireRequest.decode(from: validRelease) {
    case .releaseAsset(let req):
        expect(req.locale == "zh_TW", "releaseAsset locale")
    default:
        expect(false, "expected releaseAsset")
    }

    for malformed in [
        #"{"assetStatus":{"locales":[],"workerParentCheckMs":1,"extra":true}}"#,
        #"{"installAsset":{"locale":"ja_JP","workerParentCheckMs":1,"progressPollMs":250,"zeroProgressIndeterminateMs":2000,"extra":1}}"#,
        #"{"installAsset":{"locale":"ja_JP","workerParentCheckMs":1,"progressPollMs":250}}"#,
        #"{"installAsset":{"locale":"ja_JP","workerParentCheckMs":1}}"#,
        #"{"releaseAsset":{"locale":"ja_JP","workerParentCheckMs":1,"extra":1}}"#,
        #""unknownUnit""#,
    ] {
        var threw = false
        do {
            _ = try WireRequest.decode(from: Data(malformed.utf8))
        } catch {
            threw = true
        }
        expect(threw, "must reject unknown key in \(malformed)")
    }

    let encoder = JSONEncoder()
    encoder.outputFormatting = [.withoutEscapingSlashes]
    let statusReply = WireReply.assetStatus(
        AssetStatusReply(
            available: true,
            maxReservedLocales: 5,
            reservedLocales: ["en_US"],
            locales: [
                LocaleAssetStatus(
                    locale: "xx_ZZ",
                    resolvedLocale: nil,
                    state: .unsupported,
                    reserved: false
                )
            ]
        )
    )
    let encodedStatus = try encoder.encode(statusReply)
    let statusObj = try JSONSerialization.jsonObject(with: encodedStatus) as? [String: Any]
    let body = statusObj?["assetStatus"] as? [String: Any]
    let locales = body?["locales"] as? [[String: Any]]
    expect(locales?.first?["resolvedLocale"] is NSNull, "nil resolvedLocale must encode as JSON null")

    let indeterminateProgress = WireReply.assetProgress(
        makeAssetProgressReply(
            locale: "ja_JP",
            completedUnitCount: 0,
            totalUnitCount: 0,
            fractionCompleted: 0.0,
            isIndeterminate: true
        )
    )
    let encodedProgress = try encoder.encode(indeterminateProgress)
    let progressObj = try JSONSerialization.jsonObject(with: encodedProgress) as? [String: Any]
    let progressBody = progressObj?["assetProgress"] as? [String: Any]
    expect(progressBody?["percent"] is NSNull, "indeterminate percent must encode as JSON null")
    expect((progressBody?["indeterminate"] as? Bool) == true, "indeterminate flag must be true")

    let encodedSegments = try encoder.encode(WireReply.textSegments(["First", "Second"]))
    let segmentsObj = try JSONSerialization.jsonObject(with: encodedSegments) as? [String: Any]
    let segments = segmentsObj?["textSegments"] as? [String]
    expect(segments == ["First", "Second"], "textSegments reply must encode segments array")

    let validLoad = Data(
        #"{"load":{"model":{"id":"system-speech","name":"System","kind":"asr","engine":"system-speech","group":null,"files":[],"providedBySystem":true,"namedPaths":[],"engineSettings":[["sampleRateHz","16000"],["locale.en","en_US"]],"supportedPlatforms":["macos-arm64"],"supportedLanguages":["en"]},"dir":"","threadShare":0.5,"executionProvider":"system","loadTimeoutMs":10000,"workerParentCheckMs":1000}}"#.utf8
    )
    switch try WireRequest.decode(from: validLoad) {
    case .load(let req):
        expect(req.model.id == "system-speech", "load model id")
        expect(req.loadTimeoutMs == 10000, "loadTimeoutMs")
        expect(req.workerParentCheckMs == 1000, "workerParentCheckMs")
    default:
        expect(false, "expected load request")
    }

    let loadWithUnknownField = Data(
        #"{"load":{"model":{"id":"s","name":"S","kind":"asr","engine":"system-speech","group":null,"files":[],"providedBySystem":true,"namedPaths":[],"engineSettings":[],"supportedPlatforms":[],"supportedLanguages":[]},"dir":"","threadShare":0.5,"executionProvider":"system","loadTimeoutMs":1000,"workerParentCheckMs":1000,"systemSpeechDetection":{}}}"#.utf8
    )
    var threwOnUnknown = false
    do {
        _ = try WireRequest.decode(from: loadWithUnknownField)
    } catch {
        threwOnUnknown = true
    }
    expect(threwOnUnknown, "must reject unknown fields on load request")
}

func testStatusProgressAndErrorClassification() {
    expect(
        classifyAssetLocaleState(inventoryStatus: .unsupported, installedOnDevice: false) == .unsupported,
        "unsupported stays unsupported"
    )
    expect(
        classifyAssetLocaleState(inventoryStatus: .downloading, installedOnDevice: false) == .downloading,
        "downloading stays downloading"
    )
    expect(
        classifyAssetLocaleState(inventoryStatus: .installed, installedOnDevice: false) == .installed,
        "installed stays installed"
    )
    expect(
        classifyAssetLocaleState(inventoryStatus: .supported, installedOnDevice: true) == .installed,
        "preinstalled unreserved locale is installed"
    )
    expect(
        classifyAssetLocaleState(inventoryStatus: .supported, installedOnDevice: false) == .downloadable,
        "uninstalled supported locale is downloadable"
    )

    let determinate = makeAssetProgressReply(
        locale: "ja_JP",
        completedUnitCount: 3,
        totalUnitCount: 4,
        fractionCompleted: 0.75,
        isIndeterminate: false
    )
    expect(!determinate.indeterminate, "determinate progress flag")
    expect(determinate.percent == 75, "determinate percent")
    expect(determinate.completedUnits == 3 && determinate.totalUnits == 4, "determinate units")

    let zeroTotal = makeAssetProgressReply(
        locale: "ja_JP",
        completedUnitCount: 0,
        totalUnitCount: 0,
        fractionCompleted: 0.0,
        isIndeterminate: false
    )
    expect(zeroTotal.indeterminate && zeroTotal.percent == nil, "0/0 progress is indeterminate")

    let quotaError = NSError(
        domain: SFSpeechErrorDomain,
        code: SFSpeechError.Code.tooManyAssetLocalesAllocated.rawValue,
        userInfo: [NSLocalizedDescriptionKey: "Too many allocated locales, 5 maximum."]
    )
    expect(
        classifyAssetError(quotaError).kind == "system-speech-quota-full",
        "tooManyAssetLocalesAllocated must map to system-speech-quota-full"
    )

    let unsupportedLocaleError = NSError(
        domain: SFSpeechErrorDomain,
        code: SFSpeechError.Code.cannotAllocateUnsupportedLocale.rawValue,
        userInfo: nil
    )
    expect(
        classifyAssetError(unsupportedLocaleError).kind == "unsupported-language",
        "cannotAllocateUnsupportedLocale must map to unsupported-language"
    )

    let networkError = NSError(domain: NSURLErrorDomain, code: NSURLErrorNotConnectedToInternet)
    let mappedNet = classifyAssetError(networkError)
    expect(mappedNet.kind == "network" && mappedNet.retryable, "network error maps to retryable network")

    let missingAsset = SpeechSession.missingAssetError(for: Locale(identifier: "ja_JP"))
    expect(
        missingAsset.kind == "system-speech-asset-missing" && !missingAsset.retryable,
        "missing locale asset must emit system-speech-asset-missing directly"
    )

    let userCancelled = NSError(domain: NSCocoaErrorDomain, code: NSUserCancelledError)
    expect(isCancellationError(CancellationError(), progressCancelled: false), "CancellationError")
    expect(isCancellationError(userCancelled, progressCancelled: false), "NSUserCancelledError")
    expect(isCancellationError(networkError, progressCancelled: true), "progressCancelled flag")
}

func testInstallCancellationLifecycle() {
    let lifecycle = InstallLifecycle(zeroProgressIndeterminateMs: 2_000)
    let progress = Progress(totalUnitCount: 100)
    expect(lifecycle.attach(progress: progress), "attach before cancel succeeds")
    expect(!progress.isCancelled, "progress not cancelled yet")

    lifecycle.requestCancel()
    expect(lifecycle.isCancelled, "lifecycle marks cancelled")
    expect(progress.isCancelled, "requestCancel cancels attached Foundation.Progress")

    let lateProgress = Progress(totalUnitCount: 100)
    expect(!lifecycle.attach(progress: lateProgress), "attach after cancel returns false")
    expect(lateProgress.isCancelled, "late attached progress is immediately cancelled")
}

func testZeroProgressBecomesIndeterminateAfterThreshold() {
    let ms: UInt64 = nanosecondsPerMillisecond
    var tracker = AssetProgressTracker(zeroProgressIndeterminateMs: 2_000)

    let atStart = tracker.snapshot(
        locale: "ja_JP",
        completedUnitCount: 0,
        totalUnitCount: 100,
        fractionCompleted: 0.0,
        isIndeterminate: false,
        nowNs: 1_000 * ms
    )
    expect(!atStart.indeterminate && atStart.percent == 0, "initial 0/100 stays determinate 0% before threshold")

    let beforeThreshold = tracker.snapshot(
        locale: "ja_JP",
        completedUnitCount: 0,
        totalUnitCount: 100,
        fractionCompleted: 0.0,
        isIndeterminate: false,
        nowNs: 2_999 * ms
    )
    expect(
        !beforeThreshold.indeterminate && beforeThreshold.percent == 0,
        "0/100 just before threshold still stays determinate 0%"
    )

    let atThreshold = tracker.snapshot(
        locale: "ja_JP",
        completedUnitCount: 0,
        totalUnitCount: 100,
        fractionCompleted: 0.0,
        isIndeterminate: false,
        nowNs: 3_000 * ms
    )
    expect(
        atThreshold.indeterminate && atThreshold.percent == nil,
        "0/100 sustained for threshold must switch to indeterminate with nil percent"
    )

    let recovered = tracker.snapshot(
        locale: "ja_JP",
        completedUnitCount: 35,
        totalUnitCount: 100,
        fractionCompleted: 0.35,
        isIndeterminate: false,
        nowNs: 4_500 * ms
    )
    expect(
        !recovered.indeterminate && recovered.percent == 35,
        "positive progress after indeterminate zero stall restores determinate percentage"
    )

    var zeroTotalFirst = AssetProgressTracker(zeroProgressIndeterminateMs: 2_000)
    let initialUnknown = zeroTotalFirst.snapshot(
        locale: "ja_JP",
        completedUnitCount: 0,
        totalUnitCount: 0,
        fractionCompleted: 0.0,
        isIndeterminate: false,
        nowNs: 100 * ms
    )
    expect(initialUnknown.indeterminate && initialUnknown.percent == nil, "0/0 starts indeterminate")

    let laterFakeZero = zeroTotalFirst.snapshot(
        locale: "ja_JP",
        completedUnitCount: 0,
        totalUnitCount: 100,
        fractionCompleted: 0.0,
        isIndeterminate: false,
        nowNs: 2_200 * ms
    )
    expect(
        laterFakeZero.indeterminate && laterFakeZero.percent == nil,
        "0/100 after sustained zero total remains indeterminate rather than flashing fake 0%"
    )
}
