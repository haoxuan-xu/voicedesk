import Darwin
import Foundation

let supportedProtocolVersion: UInt32 = 1
let replyPrefix = "llm-local-reply "

struct HelperError: Error {
    let kind: String
    let message: String
    let retryable: Bool?

    init(kind: String, message: String, retryable: Bool? = nil) {
        self.kind = kind
        self.message = message
        self.retryable = retryable
    }

    var wireError: WireError {
        WireError(kind: kind, message: message, retryable: retryable)
    }

    static func validation(_ message: String) -> HelperError {
        HelperError(kind: "validation", message: message, retryable: false)
    }

    static func unsupported(_ message: String) -> HelperError {
        HelperError(kind: "unsupported", message: message, retryable: false)
    }

    static func modelStore(_ message: String, retryable: Bool = true) -> HelperError {
        HelperError(kind: "modelStore", message: message, retryable: retryable)
    }

    static func rateLimited(_ message: String, retryable: Bool = true) -> HelperError {
        HelperError(kind: "rateLimited", message: message, retryable: retryable)
    }

    static func cancelled(_ message: String) -> HelperError {
        HelperError(kind: "cancelled", message: message, retryable: false)
    }

    static func llmEngine(_ message: String, retryable: Bool = false) -> HelperError {
        HelperError(kind: "llmEngine", message: message, retryable: retryable)
    }
}

enum UnavailableReason: String, Encodable {
    case unsupportedOsVersion
    case featureDisabled
    case unsupportedHardware
    case modelNotReady
    case other
}

enum AvailabilityStatus {
    case available
    case unavailable(reason: UnavailableReason, detail: String?)
}

struct WireTokenUsage: Encodable {
    let promptTokens: UInt32
    let completionTokens: UInt32
    let totalTokens: UInt32?
}

struct WireError: Encodable {
    let kind: String
    let message: String
    let retryable: Bool?
}

enum WireReply: Encodable {
    case hello(protocolVersion: UInt32)
    case availability(AvailabilityStatus)
    case chunk(delta: String)
    case done(usage: WireTokenUsage?)
    case error(WireError)

    private enum CodingKeys: String, CodingKey {
        case type
        case protocolVersion
        case available
        case reason
        case detail
        case delta
        case usage
        case kind
        case message
        case retryable
    }

    func encode(to encoder: Encoder) throws {
        var container = encoder.container(keyedBy: CodingKeys.self)
        switch self {
        case .hello(let version):
            try container.encode("hello", forKey: .type)
            try container.encode(version, forKey: .protocolVersion)
        case .availability(.available):
            try container.encode("availability", forKey: .type)
            try container.encode(true, forKey: .available)
        case .availability(.unavailable(let reason, let detail)):
            try container.encode("availability", forKey: .type)
            try container.encode(false, forKey: .available)
            try container.encode(reason, forKey: .reason)
            try container.encodeIfPresent(detail, forKey: .detail)
        case .chunk(let delta):
            try container.encode("chunk", forKey: .type)
            try container.encode(delta, forKey: .delta)
        case .done(let usage):
            try container.encode("done", forKey: .type)
            try container.encodeIfPresent(usage, forKey: .usage)
        case .error(let wireError):
            try container.encode("error", forKey: .type)
            try container.encode(wireError.kind, forKey: .kind)
            try container.encode(wireError.message, forKey: .message)
            try container.encodeIfPresent(wireError.retryable, forKey: .retryable)
        }
    }
}

enum WireRole: String, Decodable {
    case system
    case user
    case assistant
}

struct WireMessage: Decodable {
    let role: WireRole
    let content: String

    private enum CodingKeys: String, CodingKey {
        case role
        case content
    }

    init(from decoder: Decoder) throws {
        try rejectUnknownKeys(in: decoder, allowed: ["role", "content"])
        let container = try decoder.container(keyedBy: CodingKeys.self)
        self.role = try container.decode(WireRole.self, forKey: .role)
        self.content = try container.decode(String.self, forKey: .content)
    }
}

struct HelloRequest {
    let protocolVersion: UInt32
}

struct CompleteRequest {
    let modelId: String?
    let messages: [WireMessage]
    let temperature: Double?
    let maxTokens: UInt32?
    let stream: Bool?
}

enum WireRequest: Decodable {
    case hello(HelloRequest)
    case checkAvailability
    case complete(CompleteRequest)

    private enum CodingKeys: String, CodingKey {
        case type
        case protocolVersion
        case modelId
        case messages
        case temperature
        case maxTokens
        case stream
    }

    init(from decoder: Decoder) throws {
        let container = try decoder.container(keyedBy: CodingKeys.self)
        let type = try container.decode(String.self, forKey: .type)
        switch type {
        case "hello":
            let version = try container.decode(UInt32.self, forKey: .protocolVersion)
            if version == supportedProtocolVersion {
                try rejectUnknownKeys(in: decoder, allowed: ["type", "protocolVersion"])
            }
            self = .hello(HelloRequest(protocolVersion: version))
        case "checkAvailability":
            try rejectUnknownKeys(in: decoder, allowed: ["type"])
            self = .checkAvailability
        case "complete":
            try rejectUnknownKeys(
                in: decoder,
                allowed: ["type", "modelId", "messages", "temperature", "maxTokens", "stream"]
            )
            let modelId = try container.decodeIfPresent(String.self, forKey: .modelId)
            let messages = try container.decode([WireMessage].self, forKey: .messages)
            let temperature = try container.decodeIfPresent(Double.self, forKey: .temperature)
            let maxTokens = try container.decodeIfPresent(UInt32.self, forKey: .maxTokens)
            let stream = try container.decodeIfPresent(Bool.self, forKey: .stream)
            self = .complete(
                CompleteRequest(
                    modelId: modelId,
                    messages: messages,
                    temperature: temperature,
                    maxTokens: maxTokens,
                    stream: stream
                )
            )
        default:
            throw DecodingError.dataCorruptedError(
                forKey: .type,
                in: container,
                debugDescription: "unknown request type '\(type)'"
            )
        }
    }

    static func decode(from line: Data) throws -> WireRequest {
        try JSONDecoder().decode(WireRequest.self, from: line)
    }
}

private struct AnyCodingKey: CodingKey {
    let stringValue: String
    let intValue: Int?

    init?(stringValue: String) {
        self.stringValue = stringValue
        self.intValue = nil
    }

    init?(intValue: Int) {
        self.stringValue = String(intValue)
        self.intValue = intValue
    }
}

private func rejectUnknownKeys(in decoder: Decoder, allowed: Set<String>) throws {
    let container = try decoder.container(keyedBy: AnyCodingKey.self)
    for key in container.allKeys where !allowed.contains(key.stringValue) {
        throw DecodingError.dataCorrupted(
            DecodingError.Context(
                codingPath: decoder.codingPath + [key],
                debugDescription: "unknown field '\(key.stringValue)'"
            )
        )
    }
}

enum PipeError: Error, CustomStringConvertible {
    case io(String)

    var description: String {
        switch self {
        case .io(let message):
            return message
        }
    }
}

final class PipeReader {
    private let fd: Int32
    private var buffer: [UInt8] = []
    private var cursor = 0
    private var scratch: [UInt8]

    init(fd: Int32) {
        self.fd = fd
        let pageSize = max(Int(getpagesize()), 1)
        self.scratch = [UInt8](repeating: 0, count: pageSize)
    }

    func readLine() throws -> Data? {
        while true {
            if let newline = buffer[cursor...].firstIndex(of: 0x0A) {
                var end = newline
                while end > cursor && buffer[end - 1] == 0x0D {
                    end -= 1
                }
                let line = Data(buffer[cursor..<end])
                cursor = newline + 1
                compactIfDrained()
                return line
            }
            let received = try fill()
            if received == 0 {
                if cursor < buffer.count {
                    var end = buffer.count
                    while end > cursor && buffer[end - 1] == 0x0D {
                        end -= 1
                    }
                    let line = Data(buffer[cursor..<end])
                    buffer.removeAll(keepingCapacity: true)
                    cursor = 0
                    return line
                }
                return nil
            }
        }
    }

    private func fill() throws -> Int {
        compactPrefixIfNeeded()
        while true {
            let count = scratch.withUnsafeMutableBytes { rawBuffer in
                Darwin.read(fd, rawBuffer.baseAddress, rawBuffer.count)
            }
            if count > 0 {
                buffer.append(contentsOf: scratch[0..<count])
                return count
            }
            if count == 0 {
                return 0
            }
            if errno == EINTR {
                continue
            }
            throw PipeError.io("request not received: \(String(cString: strerror(errno)))")
        }
    }

    private func compactIfDrained() {
        if cursor >= buffer.count {
            buffer.removeAll(keepingCapacity: true)
            cursor = 0
        }
    }

    private func compactPrefixIfNeeded() {
        if cursor > 0 {
            buffer.removeFirst(cursor)
            cursor = 0
        }
    }
}

/// Duplicates stdout for protocol replies and redirects stdout to stderr so framework output
/// cannot interleave with reply lines.
final class ReplyWriter {
    private let fd: Int32
    private let encoder: JSONEncoder

    private init(fd: Int32) {
        self.fd = fd
        let encoder = JSONEncoder()
        encoder.outputFormatting = [.withoutEscapingSlashes]
        self.encoder = encoder
    }

    deinit {
        Darwin.close(fd)
    }

    static func open() throws -> ReplyWriter {
        fflush(stdout)
        let replyFd = Darwin.dup(STDOUT_FILENO)
        guard replyFd >= 0 else {
            throw PipeError.io("reply stream not duplicated: \(String(cString: strerror(errno)))")
        }
        if Darwin.dup2(STDERR_FILENO, STDOUT_FILENO) < 0 {
            let code = errno
            Darwin.close(replyFd)
            throw PipeError.io("stdout not redirected: \(String(cString: strerror(code)))")
        }
        return ReplyWriter(fd: replyFd)
    }

    func write(_ reply: WireReply) throws {
        let json = try encoder.encode(reply)
        var line = Data()
        line.reserveCapacity(replyPrefix.utf8.count + json.count + 1)
        line.append(contentsOf: replyPrefix.utf8)
        line.append(json)
        line.append(0x0A)
        try writeAll(line)
    }

    private func writeAll(_ data: Data) throws {
        try data.withUnsafeBytes { rawBuffer in
            guard let base = rawBuffer.baseAddress else { return }
            var written = 0
            while written < rawBuffer.count {
                let result = Darwin.write(fd, base.advanced(by: written), rawBuffer.count - written)
                if result > 0 {
                    written += result
                } else if result < 0 && errno == EINTR {
                    continue
                } else {
                    throw PipeError.io("reply not sent: \(String(cString: strerror(errno)))")
                }
            }
        }
    }
}
