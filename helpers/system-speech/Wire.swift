import Foundation

let replyMark = "engine-worker-reply "

struct WorkerError: Error, Sendable {
    let kind: String
    let message: String
    let retryable: Bool

    init(kind: String, message: String, retryable: Bool = false) {
        self.kind = kind
        self.message = message
        self.retryable = retryable
    }

    var wireError: WireError {
        WireError(kind: kind, message: message, retryable: retryable)
    }

    static func validation(_ message: String) -> WorkerError {
        WorkerError(kind: "validation", message: message)
    }

    static func unsupported(_ message: String) -> WorkerError {
        WorkerError(kind: "unsupported", message: message)
    }

    static func unsupportedLanguage(_ message: String) -> WorkerError {
        WorkerError(kind: "unsupported-language", message: message)
    }

    static func unsupportedLanguageCombination(_ message: String) -> WorkerError {
        WorkerError(kind: "unsupported-language-combination", message: message)
    }

    static func unsupportedLanguageVariants(_ message: String) -> WorkerError {
        WorkerError(kind: "unsupported-language-variants", message: message)
    }

    static func modelStore(_ message: String) -> WorkerError {
        WorkerError(kind: "model-store", message: message)
    }

    static func systemSpeechAssetMissing(_ message: String) -> WorkerError {
        WorkerError(kind: "system-speech-asset-missing", message: message)
    }

    static func systemSpeechQuotaFull(_ message: String) -> WorkerError {
        WorkerError(kind: "system-speech-quota-full", message: message)
    }

    static func network(_ message: String) -> WorkerError {
        WorkerError(kind: "network", message: message, retryable: true)
    }

    static func alreadyExists(_ message: String) -> WorkerError {
        WorkerError(kind: "already-exists", message: message)
    }

    static func asrEngine(_ message: String) -> WorkerError {
        WorkerError(kind: "asr-engine", message: message)
    }

    static func cancelled(_ message: String) -> WorkerError {
        WorkerError(kind: "cancelled", message: message)
    }
}

struct WireError: Encodable, Sendable {
    let kind: String
    let message: String
    let retryable: Bool
}

struct PartialReply: Encodable, Equatable, Sendable {
    let stableSegments: [String]
    let pending: String
}

enum WireReply: Encodable, Sendable {
    case loaded
    case textSegments([String])
    case sessionStarted
    case partial(PartialReply)
    case sessionFinished([String])
    case sessionCancelled
    case assetStatus(AssetStatusReply)
    case assetProgress(AssetProgressReply)
    case assetInstalled(AssetInstalledReply)
    case assetInstallCancelled
    case assetReleased(AssetReleasedReply)
    case failed(WireError)

    private enum CodingKeys: String, CodingKey {
        case textSegments
        case partial
        case sessionFinished
        case assetStatus
        case assetProgress
        case assetInstalled
        case assetReleased
        case failed
    }

    func encode(to encoder: Encoder) throws {
        switch self {
        case .loaded:
            var container = encoder.singleValueContainer()
            try container.encode("loaded")
        case .textSegments(let segments):
            var container = encoder.container(keyedBy: CodingKeys.self)
            try container.encode(segments, forKey: .textSegments)
        case .sessionStarted:
            var container = encoder.singleValueContainer()
            try container.encode("sessionStarted")
        case .partial(let value):
            var container = encoder.container(keyedBy: CodingKeys.self)
            try container.encode(value, forKey: .partial)
        case .sessionFinished(let segments):
            var container = encoder.container(keyedBy: CodingKeys.self)
            try container.encode(segments, forKey: .sessionFinished)
        case .sessionCancelled:
            var container = encoder.singleValueContainer()
            try container.encode("sessionCancelled")
        case .assetStatus(let value):
            var container = encoder.container(keyedBy: CodingKeys.self)
            try container.encode(value, forKey: .assetStatus)
        case .assetProgress(let value):
            var container = encoder.container(keyedBy: CodingKeys.self)
            try container.encode(value, forKey: .assetProgress)
        case .assetInstalled(let value):
            var container = encoder.container(keyedBy: CodingKeys.self)
            try container.encode(value, forKey: .assetInstalled)
        case .assetInstallCancelled:
            var container = encoder.singleValueContainer()
            try container.encode("assetInstallCancelled")
        case .assetReleased(let value):
            var container = encoder.container(keyedBy: CodingKeys.self)
            try container.encode(value, forKey: .assetReleased)
        case .failed(let error):
            var container = encoder.container(keyedBy: CodingKeys.self)
            try container.encode(error, forKey: .failed)
        }
    }
}

enum WireRequest: Decodable, Sendable {
    case load(LoadRequest)
    case recognise(RecogniseRequest)
    case cancelRecognise
    case startSession(StartSessionRequest)
    case pushAudio(PushAudioRequest)
    case finishSession
    case cancelSession
    case assetStatus(AssetStatusRequest)
    case installAsset(InstallAssetRequest)
    case cancelAssetInstall
    case releaseAsset(ReleaseAssetRequest)

    private enum CodingKeys: String, CodingKey {
        case load
        case recognise
        case startSession
        case pushAudio
        case assetStatus
        case installAsset
        case releaseAsset
    }

    init(from decoder: Decoder) throws {
        if let single = try? decoder.singleValueContainer(),
            let tag = try? single.decode(String.self)
        {
            switch tag {
            case "cancelRecognise":
                self = .cancelRecognise
                return
            case "finishSession":
                self = .finishSession
                return
            case "cancelSession":
                self = .cancelSession
                return
            case "cancelAssetInstall":
                self = .cancelAssetInstall
                return
            default:
                throw DecodingError.dataCorrupted(
                    DecodingError.Context(
                        codingPath: decoder.codingPath,
                        debugDescription: "unknown unit request '\(tag)'"
                    )
                )
            }
        }

        try rejectUnknownKeys(
            in: decoder,
            allowed: [
                "load",
                "recognise",
                "startSession",
                "pushAudio",
                "assetStatus",
                "installAsset",
                "releaseAsset",
            ]
        )
        let container = try decoder.container(keyedBy: CodingKeys.self)
        let presentKeys = container.allKeys
        guard presentKeys.count == 1, let only = presentKeys.first else {
            throw DecodingError.dataCorrupted(
                DecodingError.Context(
                    codingPath: decoder.codingPath,
                    debugDescription:
                        "request must contain exactly one top-level command key"
                )
            )
        }
        switch only {
        case .load:
            self = .load(try container.decode(LoadRequest.self, forKey: .load))
        case .recognise:
            self = .recognise(try container.decode(RecogniseRequest.self, forKey: .recognise))
        case .startSession:
            self = .startSession(
                try container.decode(StartSessionRequest.self, forKey: .startSession)
            )
        case .pushAudio:
            self = .pushAudio(try container.decode(PushAudioRequest.self, forKey: .pushAudio))
        case .assetStatus:
            self = .assetStatus(
                try container.decode(AssetStatusRequest.self, forKey: .assetStatus)
            )
        case .installAsset:
            self = .installAsset(
                try container.decode(InstallAssetRequest.self, forKey: .installAsset)
            )
        case .releaseAsset:
            self = .releaseAsset(
                try container.decode(ReleaseAssetRequest.self, forKey: .releaseAsset)
            )
        }
    }

    static func decode(from line: Data) throws -> WireRequest {
        try JSONDecoder().decode(WireRequest.self, from: line)
    }
}

struct LoadRequest: Decodable, Sendable {
    let model: WireModel
    let dir: String
    let threadShare: Float
    let executionProvider: String
    let loadTimeoutMs: UInt64
    let workerParentCheckMs: UInt64

    private enum CodingKeys: String, CodingKey {
        case model
        case dir
        case threadShare
        case executionProvider
        case loadTimeoutMs
        case workerParentCheckMs
    }

    init(from decoder: Decoder) throws {
        try rejectUnknownKeys(
            in: decoder,
            allowed: [
                "model",
                "dir",
                "threadShare",
                "executionProvider",
                "loadTimeoutMs",
                "workerParentCheckMs",
            ]
        )
        let container = try decoder.container(keyedBy: CodingKeys.self)
        self.model = try container.decode(WireModel.self, forKey: .model)
        self.dir = try container.decode(String.self, forKey: .dir)
        self.threadShare = try container.decode(Float.self, forKey: .threadShare)
        self.executionProvider = try container.decode(String.self, forKey: .executionProvider)
        self.loadTimeoutMs = try container.decode(UInt64.self, forKey: .loadTimeoutMs)
        self.workerParentCheckMs = try container.decode(UInt64.self, forKey: .workerParentCheckMs)
    }
}

struct WireModel: Decodable, Sendable {
    let id: String
    let name: String
    let kind: String
    let engine: String
    let group: String?
    let files: [WireFile]
    let providedBySystem: Bool
    let namedPaths: [(String, String)]
    let engineSettings: [(String, String)]
    let supportedPlatforms: [String]
    let supportedLanguages: [String]

    private enum CodingKeys: String, CodingKey {
        case id
        case name
        case kind
        case engine
        case group
        case files
        case providedBySystem
        case namedPaths
        case engineSettings
        case supportedPlatforms
        case supportedLanguages
    }

    init(from decoder: Decoder) throws {
        try rejectUnknownKeys(
            in: decoder,
            allowed: [
                "id",
                "name",
                "kind",
                "engine",
                "group",
                "files",
                "providedBySystem",
                "namedPaths",
                "engineSettings",
                "supportedPlatforms",
                "supportedLanguages",
            ]
        )
        let container = try decoder.container(keyedBy: CodingKeys.self)
        self.id = try container.decode(String.self, forKey: .id)
        self.name = try container.decode(String.self, forKey: .name)
        self.kind = try container.decode(String.self, forKey: .kind)
        self.engine = try container.decode(String.self, forKey: .engine)
        self.group = try container.decodeIfPresent(String.self, forKey: .group)
        self.files = try container.decode([WireFile].self, forKey: .files)
        self.providedBySystem = try container.decode(Bool.self, forKey: .providedBySystem)
        self.namedPaths = try decodePairs(
            from: container,
            forKey: .namedPaths
        )
        self.engineSettings = try decodePairs(
            from: container,
            forKey: .engineSettings
        )
        self.supportedPlatforms = try container.decode([String].self, forKey: .supportedPlatforms)
        self.supportedLanguages = try container.decode([String].self, forKey: .supportedLanguages)
    }
}

struct WireFile: Decodable, Sendable {
    let path: String
    let sizeBytes: UInt64
    let sha256: String
    let downloadUrls: [String]
    let unpack: String?

    private enum CodingKeys: String, CodingKey {
        case path
        case sizeBytes
        case sha256
        case downloadUrls
        case unpack
    }

    init(from decoder: Decoder) throws {
        try rejectUnknownKeys(
            in: decoder,
            allowed: ["path", "sizeBytes", "sha256", "downloadUrls", "unpack"]
        )
        let container = try decoder.container(keyedBy: CodingKeys.self)
        self.path = try container.decode(String.self, forKey: .path)
        self.sizeBytes = try container.decode(UInt64.self, forKey: .sizeBytes)
        self.sha256 = try container.decode(String.self, forKey: .sha256)
        self.downloadUrls = try container.decode([String].self, forKey: .downloadUrls)
        self.unpack = try container.decodeIfPresent(String.self, forKey: .unpack)
    }
}

struct RecogniseRequest: Decodable, Sendable {
    let sampleRateHz: UInt32
    let samples: Int
    let languages: String
    let hotwords: [String]

    private enum CodingKeys: String, CodingKey {
        case sampleRateHz
        case samples
        case languages
        case hotwords
    }

    init(from decoder: Decoder) throws {
        try rejectUnknownKeys(
            in: decoder,
            allowed: ["sampleRateHz", "samples", "languages", "hotwords"]
        )
        let container = try decoder.container(keyedBy: CodingKeys.self)
        self.sampleRateHz = try container.decode(UInt32.self, forKey: .sampleRateHz)
        self.samples = try container.decode(Int.self, forKey: .samples)
        self.languages = try container.decode(String.self, forKey: .languages)
        self.hotwords = try container.decode([String].self, forKey: .hotwords)
    }
}

struct StartSessionRequest: Decodable, Sendable {
    let sampleRateHz: UInt32
    let languages: String
    let hotwords: [String]
    let partialMinIntervalMs: UInt64

    private enum CodingKeys: String, CodingKey {
        case sampleRateHz
        case languages
        case hotwords
        case partialMinIntervalMs
    }

    init(from decoder: Decoder) throws {
        try rejectUnknownKeys(
            in: decoder,
            allowed: ["sampleRateHz", "languages", "hotwords", "partialMinIntervalMs"]
        )
        let container = try decoder.container(keyedBy: CodingKeys.self)
        self.sampleRateHz = try container.decode(UInt32.self, forKey: .sampleRateHz)
        self.languages = try container.decode(String.self, forKey: .languages)
        self.hotwords = try container.decode([String].self, forKey: .hotwords)
        self.partialMinIntervalMs = try container.decode(UInt64.self, forKey: .partialMinIntervalMs)
    }
}

struct PushAudioRequest: Decodable, Sendable {
    let samples: Int

    private enum CodingKeys: String, CodingKey {
        case samples
    }

    init(from decoder: Decoder) throws {
        try rejectUnknownKeys(in: decoder, allowed: ["samples"])
        let container = try decoder.container(keyedBy: CodingKeys.self)
        self.samples = try container.decode(Int.self, forKey: .samples)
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

func rejectUnknownKeys(in decoder: Decoder, allowed: Set<String>) throws {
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

private func decodePairs<K: CodingKey>(
    from container: KeyedDecodingContainer<K>,
    forKey key: K
) throws -> [(String, String)] {
    let raw = try container.decode([[String]].self, forKey: key)
    return try raw.map { entry in
        guard entry.count == 2 else {
            throw DecodingError.dataCorruptedError(
                forKey: key,
                in: container,
                debugDescription: "expected a 2-element string pair"
            )
        }
        return (entry[0], entry[1])
    }
}
