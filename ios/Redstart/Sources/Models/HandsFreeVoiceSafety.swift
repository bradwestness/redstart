import Foundation
import RedstartCore

/// Pure security and intent-classification helpers for Hands-Free Mode voice permissions
/// and elicitations, matching Redstart Android's `HandsFreeVoiceSafety.kt`.
/// Prevents identifier-boundary bypasses, option kind inversions, and negated-phrase escalation.
enum HandsFreeVoiceSafety {
    private static let sensitiveSingleTokens: Set<String> = [
        "password", "passwords", "passphrase", "passphrases", "passwd",
        "secret", "secrets", "token", "tokens",
        "credential", "credentials", "otp", "totp", "2fa", "mfa",
        "pin", "pins", "ssn", "cvv", "oauth", "passkey", "passkeys",
        "bearer", "keychain", "apikey", "apikeys", "privatekey", "privatekeys",
        "sshkey", "sshkeys", "authcode", "authcodes", "pincode", "pincodes", "creditcard",
    ]

    private static let sensitiveCompoundBigrams: Set<String> = [
        "apikey", "apikeys", "privatekey", "privatekeys", "sshkey", "sshkeys",
        "authcode", "authcodes", "pincode", "pincodes", "creditcard", "creditcards",
        "oauth", "2fa", "passkey", "passkeys", "passphrase", "passphrases", "password", "passwords",
    ]

    private static let denyPhrases: Set<String> = [
        "deny", "no", "reject", "decline", "cancel", "stop", "abort", "never",
        "dont allow", "do not allow", "no thanks", "nope", "negative", "block",
    ]

    private static let explicitDenyWords: Set<String> = [
        "deny", "denied", "reject", "rejected", "decline", "declined",
        "cancel", "cancelled", "canceled", "abort", "block", "blocked",
        "refuse", "refused", "disallow",
    ]

    private static let negationOrDenyWords: Set<String> = explicitDenyWords.union([
        "stop", "never", "dont", "not", "no", "nope", "nah", "negative", "nevermind",
        "cant", "wont", "shouldnt", "wouldnt", "couldnt",
    ])

    private static let allowAlwaysPhrases: Set<String> = [
        "allow always", "always allow", "yes always", "yes allow always",
        "approve always", "always approve", "allow forever", "remember allow",
    ]

    private static let allowOncePhrases: Set<String> = [
        "allow", "allow once", "allow it", "allow this", "allow that", "allow please",
        "once", "yes", "yes please", "yes allow", "yes allow once", "yes approve",
        "yes go ahead", "yes proceed", "yes confirm", "yes do it", "yes ok", "yes okay",
        "approve", "approve once", "ok", "okay", "sure", "proceed", "go ahead",
        "confirm", "accept", "yep", "yeah", "do it",
    ]

    private static let persistentAllowTokens: Set<String> = [
        "always", "forever", "permanent", "permanently",
        "session", "remember", "all", "workspace", "project", "auto",
    ]

    private static let negativeOptionKinds: Set<String> = ["reject", "deny", "cancel", "decline", "block"]
    private static let positiveOptionTokens: Set<String> = ["allow", "approve", "proceed", "grant", "permit", "accept"]
    private static let positiveNamePrefixes = ["yes ", "allow ", "approve ", "accept ", "grant ", "proceed "]
    private static let negatorWords: Set<String> = ["no", "not", "dont", "never", "wont", "cant"]
    private static let dontAskAgainPhrases = [
        "dont ask again", "do not ask again", "dont ask me again",
        "do not ask me again", "never ask again",
    ]
    private static let explicitDenyNameExact: Set<String> = [
        "no", "deny", "reject", "cancel", "decline", "block", "abort",
        "refuse", "disallow", "no thanks", "no thank you", "dont allow", "do not allow",
    ]
    private static let explicitDenyNamePrefixes = [
        "deny ", "reject ", "cancel ", "decline ", "block ", "abort ", "refuse ",
        "dont allow", "do not allow", "never allow",
    ]
    private static let nonDenyNoPrefixes = [
        "no sandbox", "no confirmation", "no confirm", "no prompt", "no prompts",
        "no ask", "no asking", "no approval", "no limit", "no limits",
        "no restriction", "no check", "no review",
    ]
    private static let booleanFalsePhrases: Set<String> = [
        "no", "false", "nope", "nah", "negative",
        "no thanks", "no thank you", "no please",
        "dont", "do not", "no dont", "no do not",
    ]

    static func normalizeSpoken(_ raw: String) -> String {
        let stripped = raw
            .lowercased()
            .replacingOccurrences(of: "'", with: "")
            .replacingOccurrences(of: "\u{2019}", with: "")
        var out = ""
        out.reserveCapacity(stripped.count)
        var prevSpace = true
        for scalar in stripped.unicodeScalars {
            let isAsciiAlnum = (scalar.value >= 97 && scalar.value <= 122)
                || (scalar.value >= 48 && scalar.value <= 57)
            if isAsciiAlnum {
                out.unicodeScalars.append(scalar)
                prevSpace = false
            } else if !prevSpace {
                out.append(" ")
                prevSpace = true
            }
        }
        return out.trimmingCharacters(in: .whitespaces)
    }

    static func tokenizeIdentifiers(_ text: String) -> [String] {
        guard !text.isEmpty else { return [] }
        let chars = Array(text)
        var tokens: [String] = []
        var current = ""

        func flush() {
            if !current.isEmpty {
                tokens.append(current.lowercased())
                current.removeAll(keepingCapacity: true)
            }
        }

        for i in chars.indices {
            let ch = chars[i]
            guard ch.isASCII, ch.isLetter || ch.isNumber else {
                flush()
                continue
            }
            if !current.isEmpty {
                let prev = chars[i - 1]
                let next: Character? = (i + 1 < chars.count) ? chars[i + 1] : nil
                let lowerOrDigitToUpper = (prev.isLowercase || prev.isNumber) && ch.isUppercase
                let acronymToWord = prev.isUppercase && ch.isUppercase && (next?.isLowercase == true)
                let letterToDigit = prev.isLetter && ch.isNumber
                if lowerOrDigitToUpper || acronymToWord || letterToDigit {
                    flush()
                }
            }
            current.append(ch)
        }
        flush()
        return tokens
    }

    static func containsSensitiveText(_ text: String) -> Bool {
        let trimmed = text.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return false }
        let tokens = tokenizeIdentifiers(trimmed)
        if tokens.contains(where: { sensitiveSingleTokens.contains($0) }) {
            return true
        }
        guard tokens.count >= 2 else { return false }
        for i in 0..<(tokens.count - 1) {
            if sensitiveCompoundBigrams.contains(tokens[i] + tokens[i + 1]) {
                return true
            }
        }
        return false
    }

    static func isPersistentAllowOption(_ opt: PermissionOption) -> Bool {
        let tokens = tokenizeIdentifiers(opt.optionId)
            + tokenizeIdentifiers(opt.kind ?? "")
            + tokenizeIdentifiers(opt.name)
        return tokens.contains(where: { persistentAllowTokens.contains($0) })
    }

    static func isPositiveAllowOption(_ opt: PermissionOption) -> Bool {
        let kindTokens = tokenizeIdentifiers(opt.kind ?? "")
        if kindTokens.contains(where: { explicitDenyWords.contains($0) }) { return false }
        if kindTokens.contains(where: { positiveOptionTokens.contains($0) }) { return true }

        let idTokens = tokenizeIdentifiers(opt.optionId)
        let hasDenyId = idTokens.contains(where: { explicitDenyWords.contains($0) }) || hasNegatedPositiveToken(idTokens)
        if !hasDenyId && idTokens.contains(where: { positiveOptionTokens.contains($0) }) { return true }

        let normName = normalizeSpoken(opt.name)
        let nameWords = normName.isEmpty ? [] : normName.split(separator: " ").map(String.init)
        if nameWords.contains(where: { explicitDenyWords.contains($0) }) || hasNegatedPositiveToken(nameWords) {
            return false
        }
        if normName.hasPrefix("no ") { return false }
        return normName == "yes"
            || positiveNamePrefixes.contains(where: { normName.hasPrefix($0) })
            || dontAskAgainPhrases.contains(where: { normName.contains($0) })
    }

    static func isExplicitDenyOption(_ opt: PermissionOption) -> Bool {
        let kindTokens = tokenizeIdentifiers(opt.kind ?? "")
        if kindTokens.contains(where: { negativeOptionKinds.contains($0) }) { return true }
        if kindTokens.contains(where: { positiveOptionTokens.contains($0) }) || isPositiveAllowOption(opt) {
            return false
        }
        let idTokens = tokenizeIdentifiers(opt.optionId)
        if isExplicitDenyOptionId(idTokens) { return true }
        return isExplicitDenyLabel(normalizeSpoken(opt.name))
    }

    static func isNegativePermissionOption(kind: String, name: String, optionId: String = "") -> Bool {
        let lowKind = kind.lowercased()
        if negativeOptionKinds.contains(where: { lowKind.contains($0) }) { return true }
        let idTokens = tokenizeIdentifiers(optionId)
        if idTokens.contains(where: { negativeOptionKinds.contains($0) || negationOrDenyWords.contains($0) }) {
            return true
        }
        let normName = normalizeSpoken(name)
        guard !normName.isEmpty else { return false }
        let words = normName.split(separator: " ").map(String.init)
        return normName.contains("do not") || words.contains(where: { negationOrDenyWords.contains($0) })
    }

    static func findAllowOnceOption(_ options: [PermissionOption]) -> PermissionOption? {
        if let exact = options.first(where: { opt in
            (opt.kind?.lowercased() == "allow_once")
                && !isNegativePermissionOption(kind: opt.kind ?? "", name: opt.name, optionId: opt.optionId)
                && !isPersistentAllowOption(opt)
        }) {
            return exact
        }
        return options.first(where: { opt in
            let kind = (opt.kind ?? "").lowercased()
            let normName = normalizeSpoken(opt.name)
            let nameWords = normName.split(separator: " ").map(String.init)
            return !isNegativePermissionOption(kind: kind, name: opt.name, optionId: opt.optionId)
                && !isPersistentAllowOption(opt)
                && (kind.contains("allow") || nameWords.contains("allow") || nameWords.contains("approve") || normName == "yes")
        })
    }

    static func findAllowAlwaysOption(_ options: [PermissionOption]) -> PermissionOption? {
        if let exact = options.first(where: { opt in
            (opt.kind?.lowercased() == "allow_always")
                && !isNegativePermissionOption(kind: opt.kind ?? "", name: opt.name, optionId: opt.optionId)
        }) {
            return exact
        }
        return options.first(where: { opt in
            let kind = (opt.kind ?? "").lowercased()
            let nameWords = normalizeSpoken(opt.name).split(separator: " ").map(String.init)
            guard !isNegativePermissionOption(kind: kind, name: opt.name, optionId: opt.optionId) else {
                return false
            }
            let kindMatch = kind.contains("allow") && kind.contains("always")
            let nameMatch = kind.isEmpty
                && nameWords.contains("always")
                && (nameWords.contains("allow") || nameWords.contains("approve"))
            return kindMatch || nameMatch
        })
    }

    static func findDenyOption(_ options: [PermissionOption]) -> PermissionOption? {
        if let exact = options.first(where: { opt in
            let kind = (opt.kind ?? "").lowercased()
            return kind == "reject_once" || kind == "reject" || kind == "deny" || kind == "cancel"
        }) {
            return exact
        }
        if let nonPersistent = options.first(where: { opt in
            let kind = (opt.kind ?? "").lowercased()
            return !isPersistentAllowOption(opt)
                && !kind.contains("always")
                && !tokenizeIdentifiers(opt.optionId).contains("always")
                && isExplicitDenyOption(opt)
        }) {
            return nonPersistent
        }
        return options.first(where: { isExplicitDenyOption($0) })
    }

    static func hasNegationOrDenyToken(_ norm: String) -> Bool {
        if norm.contains("do not") || norm.contains("never mind") { return true }
        return norm.split(separator: " ").map(String.init).contains(where: { negationOrDenyWords.contains($0) })
    }

    static func isDenyUtterance(_ norm: String) -> Bool {
        if denyPhrases.contains(norm) { return true }
        let denyPrefixes = [
            "dont allow", "do not allow", "no ", "deny ", "reject ", "decline ", "cancel ", "never ",
        ]
        if denyPrefixes.contains(where: { norm.hasPrefix($0) }) { return true }
        let words = norm.split(separator: " ").map(String.init)
        if words.contains(where: { explicitDenyWords.contains($0) }) { return true }
        return words.contains("never") && (words.contains("allow") || words.contains("approve"))
    }

    static func isBooleanFalseUtterance(_ norm: String) -> Bool {
        booleanFalsePhrases.contains(norm)
    }

    static func isBooleanTrueUtterance(_ norm: String) -> Bool {
        norm == "true" || isAllowOnceUtterance(norm)
    }

    static func isAllowAlwaysUtterance(_ norm: String) -> Bool {
        !hasNegationOrDenyToken(norm) && allowAlwaysPhrases.contains(norm)
    }

    static func isAllowOnceUtterance(_ norm: String) -> Bool {
        !hasNegationOrDenyToken(norm) && allowOncePhrases.contains(norm)
    }

    private static func hasNegatedPositiveToken(_ tokens: [String]) -> Bool {
        guard tokens.count >= 2 else { return false }
        for i in 0..<(tokens.count - 1) {
            if negatorWords.contains(tokens[i]) && positiveOptionTokens.contains(tokens[i + 1]) {
                return true
            }
        }
        return false
    }

    private static func isExplicitDenyOptionId(_ idTokens: [String]) -> Bool {
        (idTokens.contains(where: { explicitDenyWords.contains($0) })
            && !idTokens.contains(where: { positiveOptionTokens.contains($0) }))
            || hasNegatedPositiveToken(idTokens)
            || idTokens == ["no"]
    }

    private static func isExplicitDenyLabel(_ normName: String) -> Bool {
        guard !normName.isEmpty else { return false }
        if explicitDenyNameExact.contains(normName) { return true }
        if nonDenyNoPrefixes.contains(where: { normName.hasPrefix($0) }) { return false }
        if explicitDenyNamePrefixes.contains(where: { normName.hasPrefix($0) }) { return true }
        return normName.hasPrefix("no ")
    }
}
