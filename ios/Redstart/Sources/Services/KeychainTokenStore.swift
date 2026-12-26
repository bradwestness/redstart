import Foundation
import Security

/// Abstraction for secure per-host token storage (backed by iOS Keychain in production and an
/// in-memory map in unit tests).
protocol TokenStoring: Sendable {
    func token(forHostId hostId: String) -> String?
    func saveToken(_ token: String?, forHostId hostId: String)
    func deleteToken(forHostId hostId: String)
}

final class KeychainTokenStore: TokenStoring, @unchecked Sendable {
    private let service: String

    init(service: String = "cc.westness.redstart.host-tokens") {
        self.service = service
    }

    func token(forHostId hostId: String) -> String? {
        let query: [CFString: Any] = [
            kSecClass: kSecClassGenericPassword,
            kSecAttrService: service,
            kSecAttrAccount: hostId,
            kSecReturnData: true,
            kSecMatchLimit: kSecMatchLimitOne,
        ]
        var result: AnyObject?
        let status = SecItemCopyMatching(query as CFDictionary, &result)
        guard status == errSecSuccess, let data = result as? Data else {
            return nil
        }
        return String(data: data, encoding: .utf8)
    }

    func saveToken(_ token: String?, forHostId hostId: String) {
        let trimmed = token?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        guard !trimmed.isEmpty else {
            deleteToken(forHostId: hostId)
            return
        }
        let data = Data(trimmed.utf8)
        let query: [CFString: Any] = [
            kSecClass: kSecClassGenericPassword,
            kSecAttrService: service,
            kSecAttrAccount: hostId,
        ]
        let attributes: [CFString: Any] = [
            kSecValueData: data,
            kSecAttrAccessible: kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly,
        ]
        let updateStatus = SecItemUpdate(query as CFDictionary, attributes as CFDictionary)
        if updateStatus == errSecItemNotFound {
            var addQuery = query
            addQuery[kSecValueData] = data
            addQuery[kSecAttrAccessible] = kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly
            _ = SecItemAdd(addQuery as CFDictionary, nil)
        }
    }

    func deleteToken(forHostId hostId: String) {
        let query: [CFString: Any] = [
            kSecClass: kSecClassGenericPassword,
            kSecAttrService: service,
            kSecAttrAccount: hostId,
        ]
        _ = SecItemDelete(query as CFDictionary)
    }
}
