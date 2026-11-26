import Foundation

func expect(_ condition: @autoclosure () -> Bool, _ message: String) {
    if !condition() {
        fputs("FAIL: \(message)\n", stderr)
        exit(1)
    }
}

@main
struct SystemSpeechTests {
    static func main() async throws {
        try testWireRoundtripAndStrictKeys()
        testStatusProgressAndErrorClassification()
        testInstallCancellationLifecycle()
        testZeroProgressBecomesIndeterminateAfterThreshold()
        try testLanguageMappingFirstOnly()
        try testPrimaryLocaleAvailabilityCheck()
        try testStreamingAudioConverterRoundtrip()
        print("Swift system-speech tests passed.")
    }
}
