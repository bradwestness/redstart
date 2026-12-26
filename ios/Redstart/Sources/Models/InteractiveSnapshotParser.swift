import Foundation
import RedstartCore

/// Pure parsers for hydrating pending permission and elicitation cards from `CoreSessionSnapshot`,
/// plus form/question serialization helpers shared with SwiftUI interactive cards.
enum InteractiveSnapshotParser {
    private static let syntheticUiPermKeyBit: UInt64 = 0x8000_0000_0000_0000
    private static let rustSyntheticPermIdBase: UInt64 = 0x4000_0000_0000_0001
    private static let maxSchemaFields = 32
    private static let maxSchemaOptions = 64

    static func parsePendingPermissions(_ rawJsonItems: [String], sessionId: String) -> [PendingPermission] {
        var result: [PendingPermission] = []
        result.reserveCapacity(rawJsonItems.count)
        for raw in rawJsonItems {
            guard let data = raw.data(using: .utf8),
                  let obj = try? JSONSerialization.jsonObject(with: data) as? [String: Any],
                  let parsed = parsePendingPermissionObject(obj, sessionId: sessionId)
            else {
                continue
            }
            if !result.contains(where: { $0.id == parsed.id }) {
                result.append(parsed)
            }
        }
        return result
    }

    static func parsePendingElicitations(_ rawJsonItems: [String], sessionId: String) -> [PendingElicitation] {
        var result: [PendingElicitation] = []
        result.reserveCapacity(rawJsonItems.count)
        for raw in rawJsonItems {
            guard let data = raw.data(using: .utf8),
                  let obj = try? JSONSerialization.jsonObject(with: data) as? [String: Any],
                  let parsed = parsePendingElicitationObject(obj, sessionId: sessionId)
            else {
                continue
            }
            if !result.contains(where: { $0.id == parsed.id }) {
                result.append(parsed)
            }
        }
        return result
    }

    static func parsePendingPermissionObject(
        _ obj: [String: Any],
        sessionId: String
    ) -> PendingPermission? {
        guard let idVal = obj["id"],
              let rawIdJson = serializeRpcId(idVal),
              let params = obj["params"] as? [String: Any]
        else {
            return nil
        }
        let reqId = resolvePermissionUiKey(idVal: idVal, rawRequestIdJson: rawIdJson)
        let tc = params["toolCall"] as? [String: Any]
        let rawTitle = (tc?["title"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        let title = rawTitle.isEmpty ? "Permission requested" : rawTitle
        let options = parsePermissionOptions(params["options"] as? [Any])
        let meta = tc?["_meta"] as? [String: Any]
        let rawInput = tc?["rawInput"] as? [String: Any]
        let rawQuestions = (meta?["qwenQuestions"] as? [Any]) ?? (rawInput?["questions"] as? [Any])
        let questions = parsePermissionQuestions(rawQuestions)
        return PendingPermission(
            requestId: reqId,
            requestIdJson: rawIdJson,
            sessionId: sessionId,
            title: title,
            options: options,
            questions: questions
        )
    }

    static func parsePendingElicitationObject(
        _ obj: [String: Any],
        sessionId: String
    ) -> PendingElicitation? {
        guard let idVal = obj["id"],
              let reqIdJson = serializeRpcId(idVal),
              let params = obj["params"] as? [String: Any]
        else {
            return nil
        }
        let rawMode = ((params["mode"] as? String) ?? "")
            .trimmingCharacters(in: .whitespacesAndNewlines)
            .lowercased()
        let rawUrl = ((params["url"] as? String) ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
        let url = rawUrl.isEmpty ? nil : rawUrl
        let mode = (rawMode == "url" || (rawMode.isEmpty && url != nil)) ? "url" : "form"
        let rawMessage = ((params["message"] as? String) ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
        let message = String((rawMessage.isEmpty ? "Input requested" : rawMessage).prefix(2048))
        let rawElicId = ((params["elicitationId"] as? String) ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
        let elicitationId = rawElicId.isEmpty ? nil : rawElicId
        let fields = mode == "form"
            ? parseSchemaFields(params["requestedSchema"] as? [String: Any])
            : []
        return PendingElicitation(
            requestIdJson: reqIdJson,
            sessionId: sessionId,
            mode: mode,
            message: message,
            elicitationId: elicitationId,
            url: url,
            fields: fields
        )
    }

    // MARK: - JSON-RPC ID & Schema helpers

    private static func serializeRpcId(_ idVal: Any) -> String? {
        if let str = idVal as? String {
            guard let data = try? JSONSerialization.data(withJSONObject: [str]),
                  let arrStr = String(data: data, encoding: .utf8),
                  arrStr.count >= 2
            else {
                return nil
            }
            return String(arrStr.dropFirst().dropLast())
        }
        if let num = idVal as? NSNumber, CFGetTypeID(num) != CFBooleanGetTypeID() {
            return num.stringValue
        }
        return nil
    }

    private static func resolvePermissionUiKey(idVal: Any, rawRequestIdJson: String) -> UInt64 {
        if let num = idVal as? NSNumber,
           CFGetTypeID(num) != CFBooleanGetTypeID(),
           let parsed = UInt64(rawRequestIdJson),
           parsed < rustSyntheticPermIdBase
        {
            return parsed
        }
        var hash: UInt64 = 0xcbf2_9ce4_8422_2325
        for byte in rawRequestIdJson.utf8 {
            hash = (hash ^ UInt64(byte)) &* 0x0000_0100_0000_01b3
        }
        return hash | syntheticUiPermKeyBit
    }

    private static func parsePermissionOptions(_ raw: [Any]?) -> [PermissionOption] {
        guard let raw else { return [] }
        return raw.compactMap { entry in
            guard let dict = entry as? [String: Any] else { return nil }
            let id = ((dict["optionId"] as? String) ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
            guard !id.isEmpty else { return nil }
            let rawName = ((dict["name"] as? String) ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
            let rawKind = ((dict["kind"] as? String) ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
            return PermissionOption(
                optionId: id,
                name: rawName.isEmpty ? id : rawName,
                kind: rawKind.isEmpty ? nil : rawKind
            )
        }
    }

    private static func parsePermissionQuestions(_ raw: [Any]?) -> [UserQuestionInfo] {
        guard let raw else { return [] }
        return raw.compactMap { entry in
            guard let dict = entry as? [String: Any] else { return nil }
            let text = ((dict["question"] as? String) ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
            guard !text.isEmpty else { return nil }
            let rawHeader = ((dict["header"] as? String) ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
            let multi = (dict["multiSelect"] as? Bool ?? false) || (dict["multi_select"] as? Bool ?? false)
            let opts = parseQuestionOptions(dict["options"] as? [Any])
            return UserQuestionInfo(
                question: text,
                header: rawHeader.isEmpty ? nil : rawHeader,
                options: opts,
                multiSelect: multi
            )
        }
    }

    private static func parseQuestionOptions(_ raw: [Any]?) -> [UserQuestionOptionInfo] {
        guard let raw else { return [] }
        return raw.compactMap { entry in
            if let str = entry as? String {
                let trimmed = str.trimmingCharacters(in: .whitespacesAndNewlines)
                return trimmed.isEmpty ? nil : UserQuestionOptionInfo(label: trimmed, description: nil)
            }
            guard let dict = entry as? [String: Any] else { return nil }
            let rawLabel = ((dict["label"] as? String) ?? (dict["name"] as? String) ?? "")
                .trimmingCharacters(in: .whitespacesAndNewlines)
            guard !rawLabel.isEmpty else { return nil }
            let rawDesc = ((dict["description"] as? String) ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
            return UserQuestionOptionInfo(label: rawLabel, description: rawDesc.isEmpty ? nil : rawDesc)
        }
    }

    private static func parseSchemaFields(_ schema: [String: Any]?) -> [ElicitationFieldInfo] {
        guard let schema, let props = schema["properties"] as? [String: Any] else { return [] }
        let reqArray = (schema["required"] as? [String]) ?? []
        let requiredSet = Set(reqArray.filter { !$0.isEmpty })
        var out: [ElicitationFieldInfo] = []
        for name in props.keys.sorted() {
            if out.count >= maxSchemaFields { break }
            guard let prop = props[name] as? [String: Any] else { continue }
            out.append(parseSchemaField(name: name, prop: prop, required: requiredSet.contains(name)))
        }
        return out
    }

    private static func parseSchemaField(
        name: String,
        prop: [String: Any],
        required: Bool
    ) -> ElicitationFieldInfo {
        let rawTitle = ((prop["title"] as? String) ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
        let title = String((rawTitle.isEmpty ? name : rawTitle).prefix(512))
        let rawDesc = ((prop["description"] as? String) ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
        let desc = rawDesc.isEmpty ? nil : String(rawDesc.prefix(512))
        var fieldType = resolveSchemaType(prop["type"])
        let options: [ElicitationOptionInfo]
        if fieldType == "array" {
            options = extractSchemaOptions(prop["items"] as? [String: Any])
            if !options.isEmpty { fieldType = "multi_enum" }
        } else {
            options = extractSchemaOptions(prop)
            if !options.isEmpty { fieldType = "enum" }
        }
        let defaultValue = stringifyJsonScalar(prop["default"])
        return ElicitationFieldInfo(
            name: name,
            title: title,
            description: desc,
            fieldType: fieldType,
            required: required,
            options: options,
            defaultValue: defaultValue
        )
    }

    private static func resolveSchemaType(_ raw: Any?) -> String {
        if let str = raw as? String {
            let trimmed = str.trimmingCharacters(in: .whitespacesAndNewlines)
            return trimmed.isEmpty ? "string" : trimmed
        }
        if let arr = raw as? [String] {
            return arr.first { !$0.isEmpty && $0 != "null" } ?? "string"
        }
        return "string"
    }

    private static func extractSchemaOptions(_ obj: [String: Any]?) -> [ElicitationOptionInfo] {
        guard let obj else { return [] }
        if let variants = (obj["oneOf"] as? [Any]) ?? (obj["anyOf"] as? [Any]) {
            return variants.prefix(maxSchemaOptions).compactMap { entry in
                guard let dict = entry as? [String: Any],
                      let c = stringifyJsonScalar(dict["const"])
                else {
                    return nil
                }
                let rawTitle = ((dict["title"] as? String) ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
                let label = String((rawTitle.isEmpty ? c : rawTitle).prefix(512))
                let rawDesc = ((dict["description"] as? String) ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
                let desc = rawDesc.isEmpty ? nil : String(rawDesc.prefix(512))
                return ElicitationOptionInfo(value: c, label: label, description: desc)
            }
        }
        guard let enumArr = obj["enum"] as? [Any] else { return [] }
        let names = obj["enumNames"] as? [String]
        var result: [ElicitationOptionInfo] = []
        for (idx, rawVal) in enumArr.prefix(maxSchemaOptions).enumerated() {
            guard let val = stringifyJsonScalar(rawVal) else { continue }
            let rawName = (names != nil && idx < names!.count)
                ? names![idx].trimmingCharacters(in: .whitespacesAndNewlines)
                : ""
            let label = String((rawName.isEmpty ? val : rawName).prefix(512))
            result.append(ElicitationOptionInfo(value: val, label: label, description: nil))
        }
        return result
    }

    private static func stringifyJsonScalar(_ raw: Any?) -> String? {
        guard let raw, !(raw is NSNull) else { return nil }
        if let str = raw as? String { return str }
        if let num = raw as? NSNumber {
            if CFGetTypeID(num) == CFBooleanGetTypeID() {
                return num.boolValue ? "true" : "false"
            }
            return num.stringValue
        }
        return nil
    }
}

/// Pure helpers for AskUserQuestion index-keyed answer collection and typed elicitation JSON encoding.
enum InteractiveFormHelpers {
    /// Collects 0-based index-keyed (`"0"`, `"1"`, ...) answers matching ACP / Android / Web UI conventions,
    /// joining `multiSelect` choices with `", "`.
    static func collectQuestionAnswers(
        questions: [UserQuestionInfo],
        selectedOptions: [Int: [String]],
        freeTextAnswers: [Int: String]
    ) -> [String: String] {
        var out: [String: String] = [:]
        for (idx, q) in questions.enumerated() {
            if !q.options.isEmpty {
                let picked = selectedOptions[idx] ?? []
                if !picked.isEmpty {
                    out[String(idx)] = q.multiSelect ? picked.joined(separator: ", ") : (picked.last ?? "")
                }
            } else {
                let text = (freeTextAnswers[idx] ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
                if !text.isEmpty {
                    out[String(idx)] = text
                }
            }
        }
        return out
    }

    /// Serializes elicitation form values into typed JSON, honoring pre-selected option defaults and
    /// native `boolean`/`integer`/`number`/`multi_enum` JSON types.
    static func buildElicitationContentJson(
        fields: [ElicitationFieldInfo],
        values: [String: String]
    ) -> String? {
        guard !fields.isEmpty else { return nil }
        var obj: [String: Any] = [:]
        for field in fields {
            let fallbackOption = field.options.first?.value
            let rawValue = values[field.name] ?? field.defaultValue ?? fallbackOption
            switch field.fieldType {
            case "boolean":
                if let raw = rawValue, let parsed = parseBool(raw) {
                    obj[field.name] = parsed
                } else if field.options.isEmpty {
                    obj[field.name] = false
                }
            case "integer":
                if let raw = rawValue?.trimmingCharacters(in: .whitespacesAndNewlines),
                   let parsed = Int64(raw)
                {
                    obj[field.name] = parsed
                }
            case "number":
                if let raw = rawValue?.trimmingCharacters(in: .whitespacesAndNewlines),
                   let parsed = Double(raw),
                   parsed.isFinite
                {
                    obj[field.name] = parsed
                }
            case "multi_enum":
                if let raw = rawValue {
                    let parts = raw
                        .split(whereSeparator: { $0 == "," || $0 == ";" })
                        .map { $0.trimmingCharacters(in: .whitespacesAndNewlines) }
                        .filter { !$0.isEmpty }
                    if !parts.isEmpty {
                        obj[field.name] = parts
                    }
                }
            default:
                if let raw = rawValue {
                    obj[field.name] = raw
                }
            }
        }
        guard let data = try? JSONSerialization.data(withJSONObject: obj, options: [.sortedKeys]) else {
            return nil
        }
        return String(data: data, encoding: .utf8)
    }

    static func parseBool(_ raw: String) -> Bool? {
        switch raw.trimmingCharacters(in: .whitespacesAndNewlines).lowercased() {
        case "true", "yes", "y", "1", "on":
            return true
        case "false", "no", "n", "0", "off":
            return false
        default:
            return nil
        }
    }
}
