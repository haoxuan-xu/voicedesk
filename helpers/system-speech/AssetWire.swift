import Foundation

struct AssetStatusRequest: Decodable, Sendable {
    let locales: [String]
    let workerParentCheckMs: UInt64

    private enum CodingKeys: String, CodingKey {
        case locales
        case workerParentCheckMs
    }

    init(from decoder: Decoder) throws {
        try rejectUnknownKeys(in: decoder, allowed: ["locales", "workerParentCheckMs"])
        let container = try decoder.container(keyedBy: CodingKeys.self)
        self.locales = try container.decode([String].self, forKey: .locales)
        self.workerParentCheckMs = try container.decode(UInt64.self, forKey: .workerParentCheckMs)
    }
}

struct InstallAssetRequest: Decodable, Sendable {
    let locale: String
    let workerParentCheckMs: UInt64
    let progressPollMs: UInt64
    let zeroProgressIndeterminateMs: UInt64

    private enum CodingKeys: String, CodingKey {
        case locale
        case workerParentCheckMs
        case progressPollMs
        case zeroProgressIndeterminateMs
    }

    init(from decoder: Decoder) throws {
        try rejectUnknownKeys(
            in: decoder,
            allowed: [
                "locale",
                "workerParentCheckMs",
                "progressPollMs",
                "zeroProgressIndeterminateMs",
            ]
        )
        let container = try decoder.container(keyedBy: CodingKeys.self)
        self.locale = try container.decode(String.self, forKey: .locale)
        self.workerParentCheckMs = try container.decode(UInt64.self, forKey: .workerParentCheckMs)
        self.progressPollMs = try container.decode(UInt64.self, forKey: .progressPollMs)
        self.zeroProgressIndeterminateMs = try container.decode(
            UInt64.self,
            forKey: .zeroProgressIndeterminateMs
        )
    }
}

struct ReleaseAssetRequest: Decodable, Sendable {
    let locale: String
    let workerParentCheckMs: UInt64

    private enum CodingKeys: String, CodingKey {
        case locale
        case workerParentCheckMs
    }

    init(from decoder: Decoder) throws {
        try rejectUnknownKeys(in: decoder, allowed: ["locale", "workerParentCheckMs"])
        let container = try decoder.container(keyedBy: CodingKeys.self)
        self.locale = try container.decode(String.self, forKey: .locale)
        self.workerParentCheckMs = try container.decode(UInt64.self, forKey: .workerParentCheckMs)
    }
}

enum AssetLocaleState: String, Encodable, Equatable, Sendable {
    case installed
    case downloadable
    case downloading
    case unsupported
}

struct LocaleAssetStatus: Encodable, Equatable, Sendable {
    let locale: String
    let resolvedLocale: String?
    let state: AssetLocaleState
    let reserved: Bool

    private enum CodingKeys: String, CodingKey {
        case locale
        case resolvedLocale
        case state
        case reserved
    }

    func encode(to encoder: Encoder) throws {
        var container = encoder.container(keyedBy: CodingKeys.self)
        try container.encode(locale, forKey: .locale)
        try container.encode(resolvedLocale, forKey: .resolvedLocale)
        try container.encode(state, forKey: .state)
        try container.encode(reserved, forKey: .reserved)
    }
}

struct AssetStatusReply: Encodable, Equatable, Sendable {
    let available: Bool
    let maxReservedLocales: Int
    let reservedLocales: [String]
    let locales: [LocaleAssetStatus]
}

struct AssetProgressReply: Encodable, Equatable, Sendable {
    let locale: String
    let completedUnits: UInt64
    let totalUnits: UInt64
    let percent: UInt8?
    let indeterminate: Bool

    private enum CodingKeys: String, CodingKey {
        case locale
        case completedUnits
        case totalUnits
        case percent
        case indeterminate
    }

    func encode(to encoder: Encoder) throws {
        var container = encoder.container(keyedBy: CodingKeys.self)
        try container.encode(locale, forKey: .locale)
        try container.encode(completedUnits, forKey: .completedUnits)
        try container.encode(totalUnits, forKey: .totalUnits)
        try container.encode(percent, forKey: .percent)
        try container.encode(indeterminate, forKey: .indeterminate)
    }
}

struct AssetInstalledReply: Encodable, Equatable, Sendable {
    let locale: String
    let resolvedLocale: String
    let reservedLocales: [String]
    let maxReservedLocales: Int
}

struct AssetReleasedReply: Encodable, Equatable, Sendable {
    let locale: String
    let released: Bool
    let reservedLocales: [String]
    let maxReservedLocales: Int
}
