import Darwin
import Dispatch
import Foundation

@main
struct SystemTranslateHelper {
    static func main() {
        closeInheritedFileDescriptors()
        Task {
            do {
                try await run()
                Darwin.exit(EXIT_SUCCESS)
            } catch {
                fputs("system-translate helper: \(error)\n", stderr)
                Darwin.exit(EXIT_FAILURE)
            }
        }
        dispatchMain()
    }

    private static func run() async throws {
        let writer = try ReplyWriter.open()
        let reader = PipeReader(fd: STDIN_FILENO)
        let service = SystemTranslationService()
        var handshaked = false

        while let line = try reader.readLine() {
            let request: WireRequest
            do {
                request = try WireRequest.decode(from: line)
            } catch {
                try writer.write(
                    .error(
                        HelperError.validation("invalid request: \(error)").wireError
                    )
                )
                continue
            }

            switch request {
            case .hello(let hello):
                if hello.protocolVersion != supportedProtocolVersion {
                    try writer.write(
                        .error(
                            HelperError.unsupported(
                                "unsupported protocol version \(hello.protocolVersion), expected \(supportedProtocolVersion)"
                            ).wireError
                        )
                    )
                    continue
                }
                handshaked = true
                try writer.write(.hello(protocolVersion: supportedProtocolVersion))

            case .checkAvailability:
                guard handshaked else {
                    try writer.write(
                        .error(
                            HelperError.validation("hello handshake is required before checkAvailability")
                                .wireError
                        )
                    )
                    continue
                }
                let availability = await service.checkAvailability()
                try writer.write(.availability(availability))

            case .checkLanguagePairs(let pairRequest):
                guard handshaked else {
                    try writer.write(
                        .error(
                            HelperError.validation("hello handshake is required before checkLanguagePairs")
                                .wireError
                        )
                    )
                    continue
                }
                do {
                    let items = try await service.checkLanguagePairs(pairRequest)
                    try writer.write(.languagePairs(items))
                } catch let error as PipeError {
                    throw error
                } catch let error as HelperError {
                    try writer.write(.error(error.wireError))
                } catch {
                    try writer.write(
                        .error(HelperError.llmEngine(error.localizedDescription).wireError)
                    )
                }

            case .translate(let translateRequest):
                guard handshaked else {
                    try writer.write(
                        .error(
                            HelperError.validation("hello handshake is required before translate")
                                .wireError
                        )
                    )
                    continue
                }
                do {
                    let result = try await service.translate(translateRequest)
                    try writer.write(.translated(result))
                } catch let error as PipeError {
                    throw error
                } catch let error as HelperError {
                    try writer.write(.error(error.wireError))
                } catch {
                    try writer.write(
                        .error(HelperError.llmEngine(error.localizedDescription).wireError)
                    )
                }
            }
        }
    }
}

/// Closes every inherited file descriptor above stderr before any runtime subsystem or framework
/// opens its own descriptors.
///
/// On macOS, creating a pipe and marking it close-on-exec are separate calls, so concurrent
/// subprocess spawns in the parent can leak a sibling's pipe write end into this process; if this
/// helper outlives that sibling, the parent blocks waiting for EOF forever. Collects open
/// descriptors and closes `/dev/fd` before closing them so the directory descriptor is not closed
/// mid-iteration and the descriptor table is not mutated while enumerated.
private func closeInheritedFileDescriptors() {
    let firstFd = STDERR_FILENO + 1
    if let dir = Darwin.opendir("/dev/fd") {
        let dirFd = Darwin.dirfd(dir)
        var fds: [Int32] = []
        while let entry = Darwin.readdir(dir) {
            let name = withUnsafePointer(to: entry.pointee.d_name) { ptr in
                ptr.withMemoryRebound(
                    to: CChar.self,
                    capacity: MemoryLayout.size(ofValue: entry.pointee.d_name)
                ) {
                    String(cString: $0)
                }
            }
            if let fd = Int32(name), fd >= firstFd, fd != dirFd {
                fds.append(fd)
            }
        }
        Darwin.closedir(dir)
        for fd in fds {
            Darwin.close(fd)
        }
        return
    }

    let openMax = Darwin.sysconf(_SC_OPEN_MAX)
    guard openMax > 0 else {
        return
    }
    let upper = Int32(clamping: openMax)
    if firstFd < upper {
        for fd in firstFd..<upper {
            Darwin.close(fd)
        }
    }
}
