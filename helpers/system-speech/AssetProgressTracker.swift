import Foundation

func makeAssetProgressReply(
    locale: String,
    completedUnitCount: Int64,
    totalUnitCount: Int64,
    fractionCompleted: Double,
    isIndeterminate: Bool
) -> AssetProgressReply {
    let completed = completedUnitCount > 0 ? UInt64(completedUnitCount) : 0
    let total = totalUnitCount > 0 ? UInt64(totalUnitCount) : 0
    let indeterminate = isIndeterminate || total == 0
    let percent: UInt8?
    if indeterminate {
        percent = nil
    } else {
        let clamped = fractionCompleted.isFinite ? min(max(fractionCompleted, 0.0), 1.0) : 0.0
        percent = UInt8(clamping: Int((clamped * 100.0).rounded()))
    }
    return AssetProgressReply(
        locale: locale,
        completedUnits: completed,
        totalUnits: total,
        percent: percent,
        indeterminate: indeterminate
    )
}

/// Promotes sustained zero determinate progress to `indeterminate = true` after the configured
/// threshold so OS installs that stay at `0/100` do not freeze the UI on a fake `0%`.
struct AssetProgressTracker {
    private let zeroThresholdNs: UInt64
    private var firstZeroAtNs: UInt64?
    private var seenPositiveProgress = false

    init(zeroProgressIndeterminateMs: UInt64) {
        self.zeroThresholdNs = zeroProgressIndeterminateMs
            .multipliedReportingOverflow(by: nanosecondsPerMillisecond)
            .overflow
            ? UInt64.max
            : zeroProgressIndeterminateMs * nanosecondsPerMillisecond
    }

    mutating func snapshot(
        locale: String,
        completedUnitCount: Int64,
        totalUnitCount: Int64,
        fractionCompleted: Double,
        isIndeterminate: Bool,
        nowNs: UInt64
    ) -> AssetProgressReply {
        let completed = completedUnitCount > 0 ? UInt64(completedUnitCount) : 0
        let total = totalUnitCount > 0 ? UInt64(totalUnitCount) : 0
        let clampedFraction = fractionCompleted.isFinite ? min(max(fractionCompleted, 0.0), 1.0) : 0.0
        if completed > 0 || clampedFraction > 0.0 {
            seenPositiveProgress = true
        }

        let rawIndeterminate = isIndeterminate || total == 0
        let indeterminate: Bool
        if rawIndeterminate {
            if !seenPositiveProgress && firstZeroAtNs == nil {
                firstZeroAtNs = nowNs
            }
            indeterminate = true
        } else if !seenPositiveProgress {
            let start = firstZeroAtNs ?? nowNs
            if firstZeroAtNs == nil {
                firstZeroAtNs = start
            }
            let elapsed = nowNs >= start ? nowNs - start : 0
            indeterminate = elapsed >= zeroThresholdNs
        } else {
            indeterminate = false
        }

        let percent: UInt8? = indeterminate
            ? nil
            : UInt8(clamping: Int((clampedFraction * 100.0).rounded()))

        return AssetProgressReply(
            locale: locale,
            completedUnits: completed,
            totalUnits: total,
            percent: percent,
            indeterminate: indeterminate
        )
    }
}
