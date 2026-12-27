import Foundation
import RedstartCore

struct SpokenChoiceOption: Equatable, Sendable {
    let index: Int
    let label: String
    let value: String
}

enum HandsFreeChoiceTarget: Equatable, Sendable {
    case permissionQuestion(
        permission: PendingPermission,
        approveOption: PermissionOption?,
        denyOption: PermissionOption?
    )
    case elicitationField(
        elicitation: PendingElicitation,
        fieldName: String,
        isBoolean: Bool
    )
}

enum HandsFreeInteractivePlan: Equatable, Sendable {
    case permissionApproval(
        itemKey: String,
        permission: PendingPermission,
        allowOnceOption: PermissionOption?,
        allowAlwaysOption: PermissionOption?,
        denyOption: PermissionOption?
    )
    case singleChoiceQuestion(
        itemKey: String,
        target: HandsFreeChoiceTarget,
        promptText: String,
        options: [SpokenChoiceOption]
    )
    case screenOnly(
        itemKey: String,
        reason: String
    )

    var itemKey: String {
        switch self {
        case .permissionApproval(let key, _, _, _, _): key
        case .singleChoiceQuestion(let key, _, _, _): key
        case .screenOnly(let key, _): key
        }
    }

    var isScreenOnly: Bool {
        if case .screenOnly = self { return true }
        return false
    }
}

enum HandsFreeVoiceAnswer: Equatable, Sendable {
    case resolvePermission(
        permission: PendingPermission,
        optionId: String?,
        answers: [String: String],
        spokenConfirmation: String
    )
    case resolveElicitation(
        elicitation: PendingElicitation,
        action: String,
        contentJson: String?,
        spokenConfirmation: String
    )
    case repeatPrompt
    case unrecognized
}

/// Pure voice classifier, spoken prompt formatter, and utterance parser for Hands-Free Mode
/// permissions and elicitations. Keeps sensitive, URL, and multi-field forms strictly screen-only.
enum HandsFreeVoiceElicitation {
    static let maxVoiceChoices = 5
    private static let maxSpokenPromptChars = 120
    private static let maxSpokenOptionChars = 48

    private static let repeatPhrases: Set<String> = [
        "repeat", "say that again", "repeat that", "say again", "pardon", "what", "what was that",
    ]

    private static let cancelChoicePhrases: Set<String> = [
        "cancel", "cancel that", "cancel it", "cancel this", "cancel please", "please cancel", "no cancel", "just cancel",
        "decline", "decline that", "decline it", "decline this", "decline please", "please decline", "no decline",
        "skip", "skip that", "skip it", "skip this", "skip please", "please skip", "no skip",
        "never mind", "never mind that", "nevermind", "nevermind that", "no never mind", "no nevermind",
        "abort", "abort that", "abort it", "abort this", "abort please", "please abort", "no abort",
        "stop", "stop that", "stop it", "please stop",
    ]

    private static let ordinalWords: [String: Int] = [
        "one": 1, "first": 1, "option one": 1, "number one": 1, "choice one": 1, "the first": 1, "first one": 1,
        "two": 2, "second": 2, "option two": 2, "number two": 2, "choice two": 2, "the second": 2, "second one": 2,
        "three": 3, "third": 3, "option three": 3, "number three": 3, "choice three": 3, "the third": 3, "third one": 3,
        "four": 4, "fourth": 4, "option four": 4, "number four": 4, "choice four": 4, "the fourth": 4, "fourth one": 4,
        "five": 5, "fifth": 5, "option five": 5, "number five": 5, "choice five": 5, "the fifth": 5, "fifth one": 5,
    ]

    static func latestPlan(
        permissions: [PendingPermission],
        elicitations: [PendingElicitation]
    ) -> HandsFreeInteractivePlan? {
        if let perm = permissions.last {
            return classify(permission: perm)
        }
        if let elic = elicitations.last {
            return classify(elicitation: elic)
        }
        return nil
    }

    static func classify(permission: PendingPermission) -> HandsFreeInteractivePlan {
        let key = "p:\(permission.id)"
        if HandsFreeVoiceSafety.containsSensitiveText(permission.title)
            || permission.options.contains(where: { HandsFreeVoiceSafety.containsSensitiveText($0.name) })
        {
            return .screenOnly(itemKey: key, reason: "sensitive permission")
        }
        if !permission.questions.isEmpty {
            return classifyPermissionQuestions(permission: permission, key: key)
        }
        let allowOnce = HandsFreeVoiceSafety.findAllowOnceOption(permission.options)
        let allowAlways = HandsFreeVoiceSafety.findAllowAlwaysOption(permission.options)
        let deny = HandsFreeVoiceSafety.findDenyOption(permission.options)
        if allowOnce == nil && allowAlways == nil && deny == nil {
            return .screenOnly(itemKey: key, reason: "unrecognized permission options")
        }
        return .permissionApproval(
            itemKey: key,
            permission: permission,
            allowOnceOption: allowOnce,
            allowAlwaysOption: allowAlways,
            denyOption: deny
        )
    }

    static func classify(elicitation: PendingElicitation) -> HandsFreeInteractivePlan {
        let key = "e:\(elicitation.id)"
        let isForm = elicitation.mode.trimmingCharacters(in: .whitespacesAndNewlines).lowercased() == "form"
        let hasUrl = !(elicitation.url?.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty ?? true)
        if !isForm || hasUrl {
            return .screenOnly(itemKey: key, reason: "non-form elicitation")
        }
        if HandsFreeVoiceSafety.containsSensitiveText(elicitation.message)
            || elicitation.fields.contains(where: isSensitiveField)
        {
            return .screenOnly(itemKey: key, reason: "sensitive elicitation")
        }
        let (primaryFields, companionFields) = partitionPrimaryFields(elicitation.fields)
        if primaryFields.count != 1 || companionFields.contains(where: { $0.required }) {
            return .screenOnly(itemKey: key, reason: "multi-field form")
        }
        let field = primaryFields[0]
        let prompt = elicitation.message.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
            ? field.title
            : elicitation.message

        switch field.fieldType.lowercased() {
        case "boolean":
            return .singleChoiceQuestion(
                itemKey: key,
                target: .elicitationField(elicitation: elicitation, fieldName: field.name, isBoolean: true),
                promptText: prompt,
                options: [
                    SpokenChoiceOption(index: 1, label: "Yes", value: "true"),
                    SpokenChoiceOption(index: 2, label: "No", value: "false"),
                ]
            )
        case "enum":
            guard !field.options.isEmpty, field.options.count <= maxVoiceChoices else {
                return .screenOnly(itemKey: key, reason: "too many options")
            }
            let choices = field.options.enumerated().map { idx, opt in
                SpokenChoiceOption(index: idx + 1, label: opt.label, value: opt.value)
            }
            return .singleChoiceQuestion(
                itemKey: key,
                target: .elicitationField(elicitation: elicitation, fieldName: field.name, isBoolean: false),
                promptText: prompt,
                options: choices
            )
        default:
            return .screenOnly(itemKey: key, reason: "free-form input")
        }
    }

    static func formatSpokenPrompt(_ plan: HandsFreeInteractivePlan) -> String {
        switch plan {
        case .screenOnly:
            return "This needs your screen when it's safe to pull over."
        case .permissionApproval(_, let permission, let allowOnce, let allowAlways, let deny):
            let cleaned = cleanSpokenSegment(permission.title, maxChars: maxSpokenPromptChars)
            let title = cleaned.isEmpty ? "an action" : cleaned
            var choices: [String] = []
            if allowOnce != nil { choices.append("allow") }
            if allowAlways != nil { choices.append("allow always") }
            if deny != nil { choices.append("deny") }
            let cue = formatChoiceList(choices.isEmpty ? ["allow", "deny"] : choices)
            return "Permission requested: \(title). Say \(cue)."
        case .singleChoiceQuestion(_, let target, let promptText, let options):
            let cleaned = cleanSpokenSegment(promptText, maxChars: maxSpokenPromptChars)
            let q = cleaned.isEmpty ? "Choose an option" : cleaned
            if case .elicitationField(_, _, true) = target {
                return "\(q). Say yes, no, or cancel."
            }
            let spokenOpts = options.map { opt in
                "\(opt.index): \(cleanSpokenSegment(opt.label, maxChars: maxSpokenOptionChars))"
            }.joined(separator: ". ")
            return "\(q). \(spokenOpts). Say the option number or name, or say cancel."
        }
    }

    static func formatRetryHint(_ plan: HandsFreeInteractivePlan) -> String {
        switch plan {
        case .permissionApproval(_, _, _, let allowAlways, _):
            return allowAlways != nil
                ? "Didn't catch that. Say allow, allow always, or deny."
                : "Didn't catch that. Say allow or deny."
        case .singleChoiceQuestion(_, let target, _, let options):
            if case .elicitationField(_, _, true) = target {
                return "Didn't catch that. Say yes, no, or cancel."
            }
            return "Didn't catch that. Say a number from 1 to \(options.count), or say cancel."
        case .screenOnly:
            return "Handle this on screen when it's safe to pull over."
        }
    }

    static func parseVoiceAnswer(plan: HandsFreeInteractivePlan, rawTranscript: String) -> HandsFreeVoiceAnswer {
        let norm = HandsFreeVoiceSafety.normalizeSpoken(rawTranscript)
        guard !norm.isEmpty else { return .unrecognized }
        if repeatPhrases.contains(norm) { return .repeatPrompt }
        switch plan {
        case .screenOnly:
            return .unrecognized
        case .permissionApproval(_, let permission, let allowOnce, let allowAlways, let deny):
            return parsePermissionApproval(
                permission: permission,
                allowOnce: allowOnce,
                allowAlways: allowAlways,
                deny: deny,
                norm: norm
            )
        case .singleChoiceQuestion(_, let target, _, let options):
            return parseSingleChoiceAnswer(target: target, options: options, norm: norm)
        }
    }

    // MARK: - Private Helpers

    private static func classifyPermissionQuestions(
        permission: PendingPermission,
        key: String
    ) -> HandsFreeInteractivePlan {
        guard permission.questions.count == 1 else {
            return .screenOnly(itemKey: key, reason: "multi-question prompt")
        }
        let q = permission.questions[0]
        guard !q.multiSelect, !q.options.isEmpty, q.options.count <= maxVoiceChoices else {
            return .screenOnly(itemKey: key, reason: "complex question")
        }
        if HandsFreeVoiceSafety.containsSensitiveText(q.question)
            || HandsFreeVoiceSafety.containsSensitiveText(q.header ?? "")
            || q.options.contains(where: {
                HandsFreeVoiceSafety.containsSensitiveText($0.label)
                    || HandsFreeVoiceSafety.containsSensitiveText($0.description ?? "")
            })
        {
            return .screenOnly(itemKey: key, reason: "sensitive question")
        }
        guard let approveOpt = HandsFreeVoiceSafety.findAllowOnceOption(permission.options) else {
            return .screenOnly(itemKey: key, reason: "no safe single-use approve option")
        }
        let denyOpt = HandsFreeVoiceSafety.findDenyOption(permission.options)
        let choices = q.options.enumerated().map { idx, opt in
            SpokenChoiceOption(index: idx + 1, label: opt.label, value: opt.label)
        }
        return .singleChoiceQuestion(
            itemKey: key,
            target: .permissionQuestion(permission: permission, approveOption: approveOpt, denyOption: denyOpt),
            promptText: q.question,
            options: choices
        )
    }

    private static func parsePermissionApproval(
        permission: PendingPermission,
        allowOnce: PermissionOption?,
        allowAlways: PermissionOption?,
        deny: PermissionOption?,
        norm: String
    ) -> HandsFreeVoiceAnswer {
        if HandsFreeVoiceSafety.isDenyUtterance(norm) {
            return .resolvePermission(
                permission: permission,
                optionId: deny?.optionId,
                answers: [:],
                spokenConfirmation: "Denied."
            )
        }
        if HandsFreeVoiceSafety.isAllowAlwaysUtterance(norm) {
            guard let opt = allowAlways ?? allowOnce else { return .unrecognized }
            let confirmation = (opt.optionId == allowAlways?.optionId) ? "Allowed always." : "Allowed."
            return .resolvePermission(
                permission: permission,
                optionId: opt.optionId,
                answers: [:],
                spokenConfirmation: confirmation
            )
        }
        if HandsFreeVoiceSafety.isAllowOnceUtterance(norm) {
            // Never escalate ambiguous "yes" or "allow" to allow_always.
            guard let opt = allowOnce else { return .unrecognized }
            return .resolvePermission(
                permission: permission,
                optionId: opt.optionId,
                answers: [:],
                spokenConfirmation: "Allowed."
            )
        }
        return .unrecognized
    }

    private static func parseSingleChoiceAnswer(
        target: HandsFreeChoiceTarget,
        options: [SpokenChoiceOption],
        norm: String
    ) -> HandsFreeVoiceAnswer {
        if cancelChoicePhrases.contains(norm) {
            switch target {
            case .permissionQuestion(let permission, _, let deny):
                return .resolvePermission(
                    permission: permission,
                    optionId: deny?.optionId,
                    answers: [:],
                    spokenConfirmation: "Cancelled."
                )
            case .elicitationField(let elicitation, _, _):
                return .resolveElicitation(
                    elicitation: elicitation,
                    action: "cancel",
                    contentJson: nil,
                    spokenConfirmation: "Cancelled."
                )
            }
        }

        guard let matched = matchChoiceOption(target: target, options: options, norm: norm) else {
            return .unrecognized
        }
        let spokenLabel = cleanSpokenSegment(matched.label, maxChars: maxSpokenOptionChars)
        switch target {
        case .permissionQuestion(let permission, let approve, _):
            return .resolvePermission(
                permission: permission,
                optionId: approve?.optionId,
                answers: ["0": matched.value],
                spokenConfirmation: "Selected \(spokenLabel)."
            )
        case .elicitationField(let elicitation, let fieldName, let isBoolean):
            let valueObj: Any = isBoolean ? (matched.value == "true") : matched.value
            let payloadDict: [String: Any] = [fieldName: valueObj]
            let contentJson: String? = (try? JSONSerialization.data(withJSONObject: payloadDict))
                .flatMap { String(data: $0, encoding: .utf8) }
            return .resolveElicitation(
                elicitation: elicitation,
                action: "accept",
                contentJson: contentJson,
                spokenConfirmation: "Selected \(spokenLabel)."
            )
        }
    }

    private static func matchChoiceOption(
        target: HandsFreeChoiceTarget,
        options: [SpokenChoiceOption],
        norm: String
    ) -> SpokenChoiceOption? {
        if case .elicitationField(_, _, true) = target {
            if HandsFreeVoiceSafety.isBooleanFalseUtterance(norm) {
                return options.first { $0.value == "false" }
            }
            if HandsFreeVoiceSafety.isBooleanTrueUtterance(norm) {
                return options.first { $0.value == "true" }
            }
        }
        if let idx = ordinalWords[norm] {
            return options.first { $0.index == idx }
        }
        if let digitIdx = parseExplicitOptionNumber(norm) {
            return options.first { $0.index == digitIdx }
        }
        if norm == "recommended" || norm == "use recommended" {
            if let rec = options.first(where: { $0.label.lowercased().contains("recommended") }) {
                return rec
            }
        }
        if let exact = options.first(where: { HandsFreeVoiceSafety.normalizeSpoken($0.label) == norm }) {
            return exact
        }
        guard norm.count >= 3 else { return nil }
        let prefixMatches = options.filter { HandsFreeVoiceSafety.normalizeSpoken($0.label).hasPrefix(norm) }
        if prefixMatches.count == 1 { return prefixMatches[0] }
        let wordMatches = options.filter {
            HandsFreeVoiceSafety.normalizeSpoken($0.label).split(separator: " ").map(String.init).contains(norm)
        }
        return wordMatches.count == 1 ? wordMatches[0] : nil
    }

    private static func parseExplicitOptionNumber(_ norm: String) -> Int? {
        let stripped: String
        if norm.hasPrefix("option ") {
            stripped = String(norm.dropFirst("option ".count))
        } else if norm.hasPrefix("choice ") {
            stripped = String(norm.dropFirst("choice ".count))
        } else if norm.hasPrefix("number ") {
            stripped = String(norm.dropFirst("number ".count))
        } else {
            stripped = norm
        }
        guard stripped.count == 1, let num = Int(stripped), (1...maxVoiceChoices).contains(num) else {
            return nil
        }
        return num
    }

    private static func partitionPrimaryFields(
        _ fields: [ElicitationFieldInfo]
    ) -> ([ElicitationFieldInfo], [ElicitationFieldInfo]) {
        let names = Set(fields.map(\.name))
        var primary: [ElicitationFieldInfo] = []
        var companions: [ElicitationFieldInfo] = []
        for field in fields {
            if field.name.hasSuffix("_other") {
                let base = String(field.name.dropLast("_other".count))
                if names.contains(base) {
                    companions.append(field)
                    continue
                }
            }
            primary.append(field)
        }
        return (primary, companions)
    }

    private static func isSensitiveField(_ field: ElicitationFieldInfo) -> Bool {
        HandsFreeVoiceSafety.containsSensitiveText(field.name)
            || HandsFreeVoiceSafety.containsSensitiveText(field.title)
            || HandsFreeVoiceSafety.containsSensitiveText(field.description ?? "")
            || field.options.contains(where: {
                HandsFreeVoiceSafety.containsSensitiveText($0.label)
                    || HandsFreeVoiceSafety.containsSensitiveText($0.value)
                    || HandsFreeVoiceSafety.containsSensitiveText($0.description ?? "")
            })
    }

    private static func cleanSpokenSegment(_ raw: String, maxChars: Int) -> String {
        let cleaned = raw
            .replacingOccurrences(of: "`", with: "")
            .replacingOccurrences(of: #"[*_~#\[\]]"#, with: " ", options: .regularExpression)
            .replacingOccurrences(of: #"\s+"#, with: " ", options: .regularExpression)
            .trimmingCharacters(in: .whitespacesAndNewlines)
        return String(cleaned.prefix(maxChars))
            .trimmingCharacters(in: CharacterSet(charactersIn: ".:,; "))
    }

    private static func formatChoiceList(_ choices: [String]) -> String {
        switch choices.count {
        case 0: ""
        case 1: choices[0]
        case 2: "\(choices[0]) or \(choices[1])"
        default: "\(choices.dropLast().joined(separator: ", ")), or \(choices.last ?? "")"
        }
    }
}
