import Foundation

private func expect(_ condition: @autoclosure () throws -> Bool, _ message: String) rethrows {
    if !(try condition()) {
        fputs("FAIL: \(message)\n", stderr)
        exit(1)
    }
}

private func testMonotonicSnapshotsAndUnicodeNormalization() throws {
    var tracker = SnapshotDeltaTracker()
    try expect(tracker.nextDelta(from: "") == nil, "empty initial snapshot emits nil")
    try expect(tracker.nextDelta(from: "Hello") == "Hello", "first snapshot emits full delta")
    try expect(tracker.nextDelta(from: "Hello") == nil, "duplicate snapshot emits nil")
    try expect(tracker.nextDelta(from: "Hello, 世界") == ", 世界", "UTF-8 multibyte delta")
    try expect(tracker.nextDelta(from: "Hello, 世界😀") == "😀", "4-byte emoji scalar delta")

    var normTracker = SnapshotDeltaTracker()
    let nfdPrefix = "cafe\u{0301}"
    let nfcExtended = "caf\u{00E9} latte"
    try expect(normTracker.nextDelta(from: nfdPrefix) == nfdPrefix, "initial NFD snapshot")
    try expect(
        normTracker.nextDelta(from: nfcExtended) == " latte",
        "canonically equivalent NFC prefix produces only the appended suffix"
    )
}

private func testNonMonotonicRewrittenPrefixThrowsHelperError() {
    var tracker = SnapshotDeltaTracker()
    do {
        try expect(tracker.nextDelta(from: "Hello, world") == "Hello, world", "initial chunk")
    } catch {
        expect(false, "initial chunk must not throw: \(error)")
    }

    var threwRetryableLlmError = false
    do {
        let delta = try tracker.nextDelta(from: "Hello! world and more")
        expect(false, "rewritten prefix must fail instead of returning \(String(describing: delta))")
    } catch let error as HelperError {
        threwRetryableLlmError = error.kind == "llmEngine" && error.retryable == true
    } catch {
        expect(false, "unexpected error type: \(error)")
    }
    expect(
        threwRetryableLlmError,
        "non-monotonic rewritten prefix must throw retryable HelperError.llmEngine"
    )
}

private func testNonMonotonicShortenedSnapshotThrowsHelperError() {
    var tracker = SnapshotDeltaTracker()
    do {
        try expect(tracker.nextDelta(from: "你好世界") == "你好世界", "initial CJK chunk")
    } catch {
        expect(false, "initial CJK chunk must not throw: \(error)")
    }

    var threwRetryableLlmError = false
    do {
        let delta = try tracker.nextDelta(from: "你好")
        expect(false, "shortened snapshot must fail instead of returning \(String(describing: delta))")
    } catch let error as HelperError {
        threwRetryableLlmError = error.kind == "llmEngine" && error.retryable == true
    } catch {
        expect(false, "unexpected error type: \(error)")
    }
    expect(
        threwRetryableLlmError,
        "non-monotonic shortened snapshot must throw retryable HelperError.llmEngine"
    )
}

@main
struct SnapshotDeltaTrackerTests {
    static func main() throws {
        try testMonotonicSnapshotsAndUnicodeNormalization()
        testNonMonotonicRewrittenPrefixThrowsHelperError()
        testNonMonotonicShortenedSnapshotThrowsHelperError()
        print("Swift system-llm tests passed.")
    }
}
