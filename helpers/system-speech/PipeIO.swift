import Darwin
import Foundation

enum PipeError: Error, CustomStringConvertible {
    case io(String)
    case invalidSamples(String)

    var description: String {
        switch self {
        case .io(let message), .invalidSamples(let message):
            return message
        }
    }
}

/// Shares one byte buffer across JSON request lines and the raw little-endian f32 audio
/// bytes that immediately follow each recognise or pushAudio line.
final class PipeReader: @unchecked Sendable {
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
                if end > cursor && buffer[end - 1] == 0x0D {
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
                    if end > cursor && buffer[end - 1] == 0x0D {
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

    /// Grows storage as bytes arrive so an oversized count fails at EOF instead of
    /// over-allocating up front.
    func readSamples(count: Int) throws -> [Float] {
        guard count >= 0 else {
            throw PipeError.invalidSamples("negative sample count")
        }
        let sampleSize = MemoryLayout<UInt32>.size
        let (wanted, overflow) = count.multipliedReportingOverflow(by: sampleSize)
        guard !overflow else {
            throw PipeError.invalidSamples("too many samples")
        }
        if wanted == 0 {
            return []
        }

        var raw: [UInt8] = []
        while raw.count < wanted {
            let available = buffer.count - cursor
            if available > 0 {
                let take = min(available, wanted - raw.count)
                raw.append(contentsOf: buffer[cursor..<(cursor + take)])
                cursor += take
                compactIfDrained()
                continue
            }
            let received = try fill()
            if received == 0 {
                throw PipeError.invalidSamples("the audio ended early")
            }
        }

        var samples: [Float] = []
        samples.reserveCapacity(count)
        var offset = 0
        while offset < wanted {
            let bits =
                UInt32(raw[offset])
                | (UInt32(raw[offset + 1]) << 8)
                | (UInt32(raw[offset + 2]) << 16)
                | (UInt32(raw[offset + 3]) << 24)
            samples.append(Float(bitPattern: bits))
            offset += sampleSize
        }
        return samples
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
            throw PipeError.io("message not received: \(String(cString: strerror(errno)))")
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
/// cannot corrupt reply lines. Serialises writes across concurrent streaming partial updates.
final class ReplyWriter: @unchecked Sendable {
    private let fd: Int32
    private let lock = NSLock()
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
        lock.lock()
        defer { lock.unlock() }
        let json = try encoder.encode(reply)
        var line = Data()
        line.reserveCapacity(replyMark.utf8.count + json.count + 1)
        line.append(contentsOf: replyMark.utf8)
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
                    throw PipeError.io("message not sent: \(String(cString: strerror(errno)))")
                }
            }
        }
    }
}
