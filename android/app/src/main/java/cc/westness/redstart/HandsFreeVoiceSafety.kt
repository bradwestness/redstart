package cc.westness.redstart

import uniffi.redstart_core.PermissionOption

private val IDENTIFIER_SEPARATOR_RE = Regex("[^A-Za-z0-9]+")
private val CAMEL_OR_DIGIT_SPLIT_RE = Regex("(?<=[a-z0-9])(?=[A-Z])|(?<=[A-Z])(?=[A-Z][a-z])|(?<=[A-Za-z])(?=[0-9])")
private val NON_ALNUM_SPACE_RE = Regex("[^a-z0-9\\s]+")
private val MULTI_SPACE_RE = Regex("\\s+")

private val SENSITIVE_SINGLE_TOKENS = setOf(
    "password", "passwords", "passphrase", "passphrases", "passwd",
    "secret", "secrets", "token", "tokens",
    "credential", "credentials", "otp", "totp", "2fa", "mfa",
    "pin", "pins", "ssn", "cvv", "oauth", "passkey", "passkeys",
    "bearer", "keychain", "apikey", "apikeys", "privatekey", "privatekeys",
    "sshkey", "sshkeys", "authcode", "authcodes", "pincode", "pincodes", "creditcard",
)

private val SENSITIVE_COMPOUND_BIGRAMS = setOf(
    "apikey", "apikeys", "privatekey", "privatekeys", "sshkey", "sshkeys",
    "authcode", "authcodes", "pincode", "pincodes", "creditcard", "creditcards",
    "oauth", "2fa", "passkey", "passkeys", "passphrase", "passphrases", "password", "passwords",
)

private val DENY_PHRASES = setOf(
    "deny", "no", "reject", "decline", "cancel", "stop", "abort", "never",
    "dont allow", "do not allow", "no thanks", "nope", "negative", "block",
)

private val EXPLICIT_DENY_WORDS = setOf(
    "deny", "denied", "reject", "rejected", "decline", "declined",
    "cancel", "cancelled", "canceled", "abort", "block", "blocked",
    "refuse", "refused", "disallow",
)

private val NEGATION_OR_DENY_WORDS = EXPLICIT_DENY_WORDS + setOf(
    "stop", "never", "dont", "not", "no", "nope", "nah", "negative", "nevermind",
    "cant", "wont", "shouldnt", "wouldnt", "couldnt",
)

private val ALLOW_ALWAYS_PHRASES = setOf(
    "allow always", "always allow", "yes always", "yes allow always",
    "approve always", "always approve", "allow forever", "remember allow",
)

private val ALLOW_ONCE_PHRASES = setOf(
    "allow", "allow once", "allow it", "allow this", "allow that", "allow please",
    "once", "yes", "yes please", "yes allow", "yes allow once", "yes approve",
    "yes go ahead", "yes proceed", "yes confirm", "yes do it", "yes ok", "yes okay",
    "approve", "approve once", "ok", "okay", "sure", "proceed", "go ahead",
    "confirm", "accept", "yep", "yeah", "do it",
)

private val PERSISTENT_ALLOW_TOKENS = setOf(
    "always", "forever", "permanent", "permanently",
    "session", "remember", "all", "workspace", "project", "auto",
)

private val NEGATIVE_OPTION_KINDS = setOf("reject", "deny", "cancel", "decline", "block")

private val POSITIVE_OPTION_TOKENS = setOf("allow", "approve", "proceed", "grant", "permit", "accept")

private val POSITIVE_NAME_PREFIXES = listOf("yes ", "allow ", "approve ", "accept ", "grant ", "proceed ")

private val NEGATOR_WORDS = setOf("no", "not", "dont", "never", "wont", "cant")

private val DONT_ASK_AGAIN_PHRASES = listOf(
    "dont ask again", "do not ask again", "dont ask me again",
    "do not ask me again", "never ask again",
)

private val EXPLICIT_DENY_NAME_EXACT = setOf(
    "no", "deny", "reject", "cancel", "decline", "block", "abort",
    "refuse", "disallow", "no thanks", "no thank you", "dont allow", "do not allow",
)

private val EXPLICIT_DENY_NAME_PREFIXES = listOf(
    "deny ", "reject ", "cancel ", "decline ", "block ", "abort ", "refuse ",
    "dont allow", "do not allow", "never allow",
)

private val NON_DENY_NO_PREFIXES = listOf(
    "no sandbox", "no confirmation", "no confirm", "no prompt", "no prompts",
    "no ask", "no asking", "no approval", "no limit", "no limits",
    "no restriction", "no check", "no review",
)

private val BOOLEAN_FALSE_PHRASES = setOf(
    "no", "false", "nope", "nah", "negative",
    "no thanks", "no thank you", "no please",
    "dont", "do not", "no dont", "no do not",
)

/**
 * Pure security and intent-classification helpers for Hands-Free Mode voice permissions/elicitations.
 * Prevents identifier-boundary regex bypasses, option kind inversions, and negated-phrase escalation.
 */
internal object HandsFreeVoiceSafety {
    fun normalizeSpoken(raw: String): String =
        raw.lowercase()
            .replace("'", "")
            .replace("’", "")
            .replace(NON_ALNUM_SPACE_RE, " ")
            .replace(MULTI_SPACE_RE, " ")
            .trim()

    fun containsSensitiveText(text: String): Boolean {
        if (text.isBlank()) return false
        val tokens = tokenizeIdentifiers(text)
        if (tokens.any { it in SENSITIVE_SINGLE_TOKENS }) return true
        for (i in 0 until tokens.size - 1) {
            if ((tokens[i] + tokens[i + 1]) in SENSITIVE_COMPOUND_BIGRAMS) return true
        }
        return false
    }

    fun isPersistentAllowOption(opt: PermissionOption): Boolean {
        val tokens = tokenizeIdentifiers(opt.optionId) +
            tokenizeIdentifiers(opt.kind.orEmpty()) +
            tokenizeIdentifiers(opt.name)
        return tokens.any { it in PERSISTENT_ALLOW_TOKENS }
    }

    fun isPositiveAllowOption(opt: PermissionOption): Boolean {
        val kindTokens = tokenizeIdentifiers(opt.kind.orEmpty())
        if (kindTokens.any { it in EXPLICIT_DENY_WORDS }) return false
        if (kindTokens.any { it in POSITIVE_OPTION_TOKENS }) return true
        val idTokens = tokenizeIdentifiers(opt.optionId)
        val hasDenyId = idTokens.any { it in EXPLICIT_DENY_WORDS } || hasNegatedPositiveToken(idTokens)
        if (!hasDenyId && idTokens.any { it in POSITIVE_OPTION_TOKENS }) return true
        val normName = normalizeSpoken(opt.name)
        val nameWords = if (normName.isEmpty()) emptyList() else normName.split(' ')
        if (nameWords.any { it in EXPLICIT_DENY_WORDS } || hasNegatedPositiveToken(nameWords)) return false
        if (normName.startsWith("no ")) return false
        return normName == "yes" ||
            POSITIVE_NAME_PREFIXES.any { normName.startsWith(it) } ||
            DONT_ASK_AGAIN_PHRASES.any { normName.contains(it) }
    }

    fun isExplicitDenyOption(opt: PermissionOption): Boolean {
        val kindTokens = tokenizeIdentifiers(opt.kind.orEmpty())
        if (kindTokens.any { it in NEGATIVE_OPTION_KINDS }) return true
        if (kindTokens.any { it in POSITIVE_OPTION_TOKENS } || isPositiveAllowOption(opt)) return false
        val idTokens = tokenizeIdentifiers(opt.optionId)
        if (isExplicitDenyOptionId(idTokens)) return true
        return isExplicitDenyLabel(normalizeSpoken(opt.name))
    }

    fun isNegativePermissionOption(kind: String, name: String, optionId: String = ""): Boolean {
        val lowKind = kind.lowercase()
        if (NEGATIVE_OPTION_KINDS.any { lowKind.contains(it) }) return true
        val idTokens = tokenizeIdentifiers(optionId)
        if (idTokens.any { it in NEGATIVE_OPTION_KINDS || it in NEGATION_OR_DENY_WORDS }) return true
        val normName = normalizeSpoken(name)
        if (normName.isEmpty()) return false
        val words = normName.split(' ')
        return normName.contains("do not") || words.any { it in NEGATION_OR_DENY_WORDS }
    }

    fun findAllowOnceOption(options: List<PermissionOption>): PermissionOption? =
        options.firstOrNull { opt ->
            opt.kind.equals("allow_once", ignoreCase = true) &&
                !isNegativePermissionOption(opt.kind.orEmpty(), opt.name, opt.optionId) &&
                !isPersistentAllowOption(opt)
        } ?: options.firstOrNull { opt ->
            val kind = opt.kind?.lowercase().orEmpty()
            val normName = normalizeSpoken(opt.name)
            val nameWords = normName.split(' ')
            !isNegativePermissionOption(kind, opt.name, opt.optionId) &&
                !isPersistentAllowOption(opt) &&
                (kind.contains("allow") || nameWords.any { it == "allow" || it == "approve" } || normName == "yes")
        }

    fun findAllowAlwaysOption(options: List<PermissionOption>): PermissionOption? =
        options.firstOrNull { opt ->
            opt.kind.equals("allow_always", ignoreCase = true) &&
                !isNegativePermissionOption(opt.kind.orEmpty(), opt.name, opt.optionId)
        } ?: options.firstOrNull { opt ->
            val kind = opt.kind?.lowercase().orEmpty()
            val nameWords = normalizeSpoken(opt.name).split(' ')
            if (isNegativePermissionOption(kind, opt.name, opt.optionId)) return@firstOrNull false
            val kindMatch = kind.contains("allow") && kind.contains("always")
            val nameMatch = kind.isEmpty() &&
                nameWords.contains("always") &&
                nameWords.any { it == "allow" || it == "approve" }
            kindMatch || nameMatch
        }

    fun findDenyOption(options: List<PermissionOption>): PermissionOption? =
        options.firstOrNull { opt ->
            val kind = opt.kind?.lowercase().orEmpty()
            kind == "reject_once" || kind == "reject" || kind == "deny" || kind == "cancel"
        } ?: options.firstOrNull { opt ->
            val kind = opt.kind?.lowercase().orEmpty()
            !isPersistentAllowOption(opt) &&
                !kind.contains("always") &&
                !tokenizeIdentifiers(opt.optionId).contains("always") &&
                isExplicitDenyOption(opt)
        } ?: options.firstOrNull { opt ->
            isExplicitDenyOption(opt)
        }

    fun hasNegationOrDenyToken(norm: String): Boolean {
        if (norm.contains("do not") || norm.contains("never mind")) return true
        return norm.split(' ').any { it in NEGATION_OR_DENY_WORDS }
    }

    fun isDenyUtterance(norm: String): Boolean {
        if (norm in DENY_PHRASES) return true
        if (norm.startsWith("dont allow") ||
            norm.startsWith("do not allow") ||
            norm.startsWith("no ") ||
            norm.startsWith("deny ") ||
            norm.startsWith("reject ") ||
            norm.startsWith("decline ") ||
            norm.startsWith("cancel ") ||
            norm.startsWith("never ")
        ) {
            return true
        }
        val words = norm.split(' ')
        if (words.any { it in EXPLICIT_DENY_WORDS }) return true
        return words.contains("never") && words.any { it == "allow" || it == "approve" }
    }

    fun isBooleanFalseUtterance(norm: String): Boolean = norm in BOOLEAN_FALSE_PHRASES

    fun isBooleanTrueUtterance(norm: String): Boolean = norm == "true" || isAllowOnceUtterance(norm)

    fun isAllowAlwaysUtterance(norm: String): Boolean =
        !hasNegationOrDenyToken(norm) && norm in ALLOW_ALWAYS_PHRASES

    fun isAllowOnceUtterance(norm: String): Boolean =
        !hasNegationOrDenyToken(norm) && norm in ALLOW_ONCE_PHRASES

    private fun hasNegatedPositiveToken(tokens: List<String>): Boolean {
        for (i in 0 until tokens.size - 1) {
            if (tokens[i] in NEGATOR_WORDS && tokens[i + 1] in POSITIVE_OPTION_TOKENS) return true
        }
        return false
    }

    private fun isExplicitDenyOptionId(idTokens: List<String>): Boolean =
        (idTokens.any { it in EXPLICIT_DENY_WORDS } && idTokens.none { it in POSITIVE_OPTION_TOKENS }) ||
            hasNegatedPositiveToken(idTokens) ||
            idTokens == listOf("no")

    private fun isExplicitDenyLabel(normName: String): Boolean {
        if (normName.isEmpty()) return false
        if (normName in EXPLICIT_DENY_NAME_EXACT) return true
        if (EXPLICIT_DENY_NAME_PREFIXES.any { normName.startsWith(it) }) return true
        return normName.startsWith("no ") && NON_DENY_NO_PREFIXES.none { normName.startsWith(it) }
    }

    private fun tokenizeIdentifiers(text: String): List<String> {
        val out = ArrayList<String>()
        for (rawPart in IDENTIFIER_SEPARATOR_RE.split(text)) {
            if (rawPart.isEmpty()) continue
            for (sub in CAMEL_OR_DIGIT_SPLIT_RE.split(rawPart)) {
                if (sub.isNotEmpty()) out.add(sub.lowercase())
            }
        }
        return out
    }
}
