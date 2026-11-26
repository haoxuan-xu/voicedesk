import Foundation
import FoundationModels

private let minimumMacOSMajorVersion = 26

/// Converts cumulative text snapshots into append-only UTF-8 deltas.
struct SnapshotDeltaTracker {
    private var previous = ""

    mutating func nextDelta(from cumulative: String) throws -> String? {
        let previousCount = previous.utf8.count
        if cumulative.utf8.count >= previousCount && cumulative.utf8.starts(with: previous.utf8) {
            if cumulative.utf8.count == previousCount {
                return nil
            }
            let splitIndex = cumulative.utf8.index(
                cumulative.utf8.startIndex,
                offsetBy: previousCount
            )
            let delta = String(decoding: cumulative.utf8[splitIndex...], as: UTF8.self)
            previous = cumulative
            return delta.isEmpty ? nil : delta
        }

        if cumulative.hasPrefix(previous) {
            let suffix = cumulative.dropFirst(previous.count)
            previous = cumulative
            return suffix.isEmpty ? nil : String(suffix)
        }

        throw HelperError.llmEngine(
            "system language model returned a non-monotonic response snapshot",
            retryable: true
        )
    }
}

final class SystemLlmSession {
    func checkAvailability() -> AvailabilityStatus {
        let minimum = OperatingSystemVersion(
            majorVersion: minimumMacOSMajorVersion,
            minorVersion: 0,
            patchVersion: 0
        )
        guard ProcessInfo.processInfo.isOperatingSystemAtLeast(minimum) else {
            return .unavailable(
                reason: .unsupportedOsVersion,
                detail: "the system language model requires macOS 26 or later"
            )
        }

        switch SystemLanguageModel.default.availability {
        case .available:
            return .available
        case .unavailable(.deviceNotEligible):
            return .unavailable(
                reason: .unsupportedHardware,
                detail: "this hardware does not support the system language model"
            )
        case .unavailable(.appleIntelligenceNotEnabled):
            return .unavailable(
                reason: .featureDisabled,
                detail: "the system language model feature is not enabled in system settings"
            )
        case .unavailable(.modelNotReady):
            return .unavailable(
                reason: .modelNotReady,
                detail: "the system language model assets are not ready yet"
            )
        case .unavailable(let unknown):
            return .unavailable(
                reason: .other,
                detail: "the system language model is unavailable (\(unknown))"
            )
        }
    }

    func complete(
        _ request: CompleteRequest,
        onChunk: (String) throws -> Void
    ) async throws -> WireTokenUsage? {
        let prepared = try prepareRequest(request)
        try ensureAvailable()

        let model = SystemLanguageModel.default
        let session = makeSession(model: model, priorMessages: prepared.priorMessages)

        do {
            if request.stream == false {
                let response = try await session.respond(
                    to: prepared.prompt,
                    options: prepared.options
                )
                if !response.content.isEmpty {
                    try onChunk(response.content)
                }
            } else {
                var tracker = SnapshotDeltaTracker()
                let stream = session.streamResponse(
                    to: prepared.prompt,
                    options: prepared.options
                )
                for try await snapshot in stream {
                    if let delta = try tracker.nextDelta(from: snapshot.content) {
                        try onChunk(delta)
                    }
                }
            }
        } catch let error as PipeError {
            throw error
        } catch let error as HelperError {
            throw error
        } catch {
            throw mapGenerationError(error)
        }

        return nil
    }

    private struct PreparedRequest {
        let priorMessages: [WireMessage]
        let prompt: String
        let options: GenerationOptions
    }

    private func prepareRequest(_ request: CompleteRequest) throws -> PreparedRequest {
        guard let last = request.messages.last else {
            throw HelperError.validation("messages must not be empty")
        }
        guard last.role == .user else {
            throw HelperError.validation("the last message must have role 'user'")
        }

        if let temperature = request.temperature {
            guard temperature.isFinite && temperature >= 0.0 else {
                throw HelperError.validation("temperature must be a finite non-negative number")
            }
        }

        var maximumResponseTokens: Int?
        if let maxTokens = request.maxTokens {
            guard maxTokens > 0 else {
                throw HelperError.validation("maxTokens must be greater than zero")
            }
            guard let exact = Int(exactly: maxTokens) else {
                throw HelperError.validation("maxTokens exceeds supported integer range")
            }
            maximumResponseTokens = exact
        }

        let options = GenerationOptions(
            temperature: request.temperature,
            maximumResponseTokens: maximumResponseTokens
        )
        return PreparedRequest(
            priorMessages: Array(request.messages.dropLast()),
            prompt: last.content,
            options: options
        )
    }

    private func ensureAvailable() throws {
        switch checkAvailability() {
        case .available:
            return
        case .unavailable(let reason, let detail):
            let message = detail ?? "the system language model is unavailable"
            switch reason {
            case .unsupportedOsVersion, .unsupportedHardware, .featureDisabled:
                throw HelperError.unsupported(message)
            case .modelNotReady:
                throw HelperError.modelStore(message, retryable: true)
            case .other:
                throw HelperError.llmEngine(message, retryable: false)
            }
        }
    }

    private func makeSession(
        model: SystemLanguageModel,
        priorMessages: [WireMessage]
    ) -> LanguageModelSession {
        if priorMessages.isEmpty {
            return LanguageModelSession(model: model)
        }

        if priorMessages.allSatisfy({ $0.role == .system }) {
            let instructions = Instructions(priorMessages.map(\.content))
            return LanguageModelSession(model: model, instructions: instructions)
        }

        var entries: [Transcript.Entry] = []
        var pendingSystemSegments: [Transcript.Segment] = []

        func flushSystemSegments() {
            guard !pendingSystemSegments.isEmpty else { return }
            let instructions = Transcript.Instructions(
                segments: pendingSystemSegments,
                toolDefinitions: []
            )
            entries.append(.instructions(instructions))
            pendingSystemSegments.removeAll(keepingCapacity: true)
        }

        for message in priorMessages {
            switch message.role {
            case .system:
                pendingSystemSegments.append(.text(Transcript.TextSegment(content: message.content)))
            case .user:
                flushSystemSegments()
                let prompt = Transcript.Prompt(
                    segments: [.text(Transcript.TextSegment(content: message.content))]
                )
                entries.append(.prompt(prompt))
            case .assistant:
                flushSystemSegments()
                let response = Transcript.Response(
                    assetIDs: [],
                    segments: [.text(Transcript.TextSegment(content: message.content))]
                )
                entries.append(.response(response))
            }
        }
        flushSystemSegments()

        return LanguageModelSession(model: model, transcript: Transcript(entries: entries))
    }

    private func mapGenerationError(_ error: Error) -> HelperError {
        if error is CancellationError {
            return HelperError.cancelled("completion was cancelled")
        }

        if let generationError = error as? LanguageModelSession.GenerationError {
            switch generationError {
            case .exceededContextWindowSize(let context):
                return HelperError.llmEngine(
                    formatError("context window size exceeded", context),
                    retryable: false
                )
            case .assetsUnavailable(let context):
                return HelperError.modelStore(
                    formatError("system language model assets are unavailable", context),
                    retryable: true
                )
            case .guardrailViolation(let context):
                return HelperError.llmEngine(
                    formatError("request or response violated model guardrails", context),
                    retryable: false
                )
            case .unsupportedGuide(let context):
                return HelperError.unsupported(
                    formatError("unsupported generation guide", context)
                )
            case .unsupportedLanguageOrLocale(let context):
                return HelperError.unsupported(
                    formatError("unsupported language or locale", context)
                )
            case .decodingFailure(let context):
                return HelperError.llmEngine(
                    formatError("model output decoding failed", context),
                    retryable: false
                )
            case .rateLimited(let context):
                return HelperError.rateLimited(
                    formatError("system language model rate limited", context),
                    retryable: true
                )
            case .concurrentRequests(let context):
                return HelperError.llmEngine(
                    formatError("concurrent requests to system language model", context),
                    retryable: true
                )
            case .refusal(_, let context):
                return HelperError.llmEngine(
                    formatError("system language model refused the request", context),
                    retryable: false
                )
            @unknown default:
                return HelperError.llmEngine(error.localizedDescription, retryable: false)
            }
        }

        return HelperError.llmEngine(error.localizedDescription, retryable: false)
    }

    private func formatError(
        _ summary: String,
        _ context: LanguageModelSession.GenerationError.Context
    ) -> String {
        let detail = context.debugDescription.trimmingCharacters(in: .whitespacesAndNewlines)
        if detail.isEmpty {
            return summary
        }
        return "\(summary): \(detail)"
    }
}
