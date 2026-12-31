import Foundation
import RedstartCore
import UIKit
import UniformTypeIdentifiers

enum VoiceDictationState: Equatable, Sendable {
    case idle
    case requestingPermission
    case listening(transcript: String, lockedHandsFree: Bool)
    case error(String)

    var isListening: Bool {
        if case .listening = self { return true }
        return false
    }

    var isLockedHandsFree: Bool {
        if case .listening(_, let locked) = self { return locked }
        return false
    }
}

/// Pure helpers for merging spoken voice transcripts cleanly onto an existing composer draft.
enum VoiceTranscriptMerger {
    static func merge(prefix: String, spoken: String) -> String {
        let trimmedSpoken = spoken.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmedSpoken.isEmpty else { return prefix }
        guard !prefix.isEmpty else { return trimmedSpoken }
        let needsSpace = !prefix.hasSuffix(" ") && !prefix.hasSuffix("\n") && !prefix.hasSuffix("\t")
        return needsSpace ? "\(prefix) \(trimmedSpoken)" : "\(prefix)\(trimmedSpoken)"
    }
}

/// Composer attachment ready to send over ACP `session/prompt` (image, audio clip, or text resource).
struct PendingComposerAttachment: Identifiable, Equatable, Sendable {
    enum Kind: Equatable, Sendable {
        case image(PromptImageAttachment, previewData: Data)
        case audio(PromptAudioAttachment, durationSeconds: Double)
        case resource(PromptResourceAttachment)
    }

    let id: UUID
    let displayName: String
    let byteCount: Int
    let kind: Kind

    init(id: UUID = UUID(), displayName: String, byteCount: Int, kind: Kind) {
        self.id = id
        self.displayName = displayName
        self.byteCount = byteCount
        self.kind = kind
    }

    var isImage: Bool {
        if case .image = kind { return true }
        return false
    }
}

/// Bounded image & text resource encoders for multimodal ACP prompts.
enum AttachmentEncoder {
    static let maxAttachmentsPerPrompt = 8
    static let maxImageDimension: CGFloat = 1600
    static let maxImageBytes = 5 * 1024 * 1024
    static let maxRawImageImportBytes = 25 * 1024 * 1024
    static let maxTextFileBytes = 256 * 1024

    static func encodeBoundedImageData(
        _ rawData: Data,
        displayName: String = "Image"
    ) -> Result<PendingComposerAttachment, AttachmentEncodeError> {
        guard rawData.count <= maxRawImageImportBytes else {
            return .failure(.fileTooLarge(limitLabel: "25 MB"))
        }
        return encodeImageData(rawData, displayName: displayName)
    }

    static func loadBoundedAttachment(from url: URL) -> Result<PendingComposerAttachment, AttachmentEncodeError> {
        let scoped = url.startAccessingSecurityScopedResource()
        defer {
            if scoped {
                url.stopAccessingSecurityScopedResource()
            }
        }

        let fileName = url.lastPathComponent.isEmpty ? "attachment" : url.lastPathComponent
        let values = try? url.resourceValues(forKeys: [.isRegularFileKey, .fileSizeKey, .contentTypeKey])
        if values?.isRegularFile == false {
            return .failure(.unreadableFile(fileName))
        }

        let ext = url.pathExtension.lowercased()
        let imageExts: Set<String> = ["png", "jpg", "jpeg", "heic", "webp", "gif"]
        let isImage = imageExts.contains(ext) || (values?.contentType?.conforms(to: .image) == true)
        let byteLimit = isImage ? maxRawImageImportBytes : maxTextFileBytes
        let limitLabel = isImage ? "25 MB" : "256 KB"

        if let reportedSize = values?.fileSize, reportedSize > byteLimit {
            return .failure(.fileTooLarge(limitLabel: limitLabel))
        }

        guard let handle = try? FileHandle(forReadingFrom: url) else {
            return .failure(.unreadableFile(fileName))
        }
        defer { try? handle.close() }

        let data: Data
        do {
            data = try handle.read(upToCount: byteLimit + 1) ?? Data()
        } catch {
            return .failure(.unreadableFile(fileName))
        }
        guard data.count <= byteLimit else {
            return .failure(.fileTooLarge(limitLabel: limitLabel))
        }

        return isImage
            ? encodeImageData(data, displayName: fileName)
            : encodeTextResource(data: data, fileName: fileName)
    }

    static func encodeImageData(
        _ rawData: Data,
        displayName: String = "Image"
    ) -> Result<PendingComposerAttachment, AttachmentEncodeError> {
        guard let image = UIImage(data: rawData) else {
            return .failure(.unsupportedImage)
        }
        let resized = downscaleIfNeeded(image, maxDimension: maxImageDimension)
        guard let jpeg = resized.jpegData(compressionQuality: 0.82)
            ?? resized.jpegData(compressionQuality: 0.65)
        else {
            return .failure(.unsupportedImage)
        }
        guard jpeg.count <= maxImageBytes else {
            return .failure(.fileTooLarge(limitLabel: "5 MB"))
        }
        let attachment = PromptImageAttachment(
            mimeType: "image/jpeg",
            dataBase64: jpeg.base64EncodedString()
        )
        let previewThumb = downscaleIfNeeded(resized, maxDimension: 220).jpegData(compressionQuality: 0.7) ?? jpeg
        return .success(
            PendingComposerAttachment(
                displayName: displayName,
                byteCount: jpeg.count,
                kind: .image(attachment, previewData: previewThumb)
            )
        )
    }

    static func encodeTextResource(
        data: Data,
        fileName: String,
        mimeType: String? = nil
    ) -> Result<PendingComposerAttachment, AttachmentEncodeError> {
        guard data.count <= maxTextFileBytes else {
            return .failure(.fileTooLarge(limitLabel: "256 KB"))
        }
        guard let text = String(data: data, encoding: .utf8) else {
            return .failure(.nonUtf8File)
        }
        let cleanName = fileName.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
            ? "attachment.txt"
            : fileName.trimmingCharacters(in: .whitespacesAndNewlines)
        let resolvedMime = mimeType ?? inferredTextMimeType(for: cleanName)
        let uri = "attachment://\(cleanName.addingPercentEncoding(withAllowedCharacters: .urlPathAllowed) ?? "file")"
        let resource = PromptResourceAttachment(
            uri: uri,
            name: cleanName,
            mimeType: resolvedMime,
            text: text
        )
        return .success(
            PendingComposerAttachment(
                displayName: cleanName,
                byteCount: data.count,
                kind: .resource(resource)
            )
        )
    }

    static func splitForPrompt(
        _ attachments: [PendingComposerAttachment]
    ) -> (images: [PromptImageAttachment], audio: [PromptAudioAttachment], resources: [PromptResourceAttachment]) {
        var images: [PromptImageAttachment] = []
        var audio: [PromptAudioAttachment] = []
        var resources: [PromptResourceAttachment] = []
        for item in attachments {
            switch item.kind {
            case .image(let img, _): images.append(img)
            case .audio(let clip, _): audio.append(clip)
            case .resource(let res): resources.append(res)
            }
        }
        return (images, audio, resources)
    }

    private static func downscaleIfNeeded(_ image: UIImage, maxDimension: CGFloat) -> UIImage {
        let size = image.size
        let longest = max(size.width, size.height)
        guard longest > maxDimension, longest > 0 else { return image }
        let scale = maxDimension / longest
        let targetSize = CGSize(
            width: max(1, (size.width * scale).rounded()),
            height: max(1, (size.height * scale).rounded())
        )
        let format = UIGraphicsImageRendererFormat()
        format.scale = 1.0
        let renderer = UIGraphicsImageRenderer(size: targetSize, format: format)
        return renderer.image { _ in
            image.draw(in: CGRect(origin: .zero, size: targetSize))
        }
    }

    private static func inferredTextMimeType(for fileName: String) -> String {
        switch (fileName as NSString).pathExtension.lowercased() {
        case "md", "markdown": "text/markdown"
        case "json": "application/json"
        case "swift": "text/x-swift"
        case "rs": "text/x-rust"
        case "ts", "tsx": "text/typescript"
        case "js", "jsx": "text/javascript"
        case "py": "text/x-python"
        case "yaml", "yml": "text/yaml"
        case "toml": "application/toml"
        case "html", "htm": "text/html"
        case "css": "text/css"
        case "csv": "text/csv"
        default: "text/plain"
        }
    }
}

enum AttachmentEncodeError: Error, Equatable, Sendable {
    case unsupportedImage
    case nonUtf8File
    case fileTooLarge(limitLabel: String)
    case limitReached(Int)
    case unreadableFile(String)

    var message: String {
        switch self {
        case .unsupportedImage:
            "Could not decode the selected image."
        case .nonUtf8File:
            "Only UTF-8 text or code files can be attached."
        case .fileTooLarge(let limit):
            "Attachment exceeds the \(limit) size limit."
        case .limitReached(let cap):
            "Up to \(cap) attachments can be sent per message."
        case .unreadableFile(let name):
            "Could not read \(name)."
        }
    }
}

/// Captures host/session/epoch/send context so delayed async attachment imports cannot leak across
/// host switches, session switches, or already-sent prompts.
struct ComposerAttachmentFence: Equatable, Sendable {
    let hostId: String?
    let sessionId: String?
    let connectionEpoch: UInt64
    let attachmentGen: UInt64
}

/// Typed `redstart/phone_action` bridge actions parsed from `CoreRawNotification.phoneBridge`.
enum PhoneBridgeAction: Equatable, Sendable {
    case speak(text: String, sessionId: String?)
    case copyClipboard(text: String, label: String?, sensitive: Bool, sessionId: String?)
    case openUrl(url: String, label: String?, sessionId: String?)
    case sharedFile(path: String, title: String?, cwd: String?, sessionId: String?)
    case ignored
}

/// Parses `redstart/phone_action` payloads with strict URL validation and session scoping.
enum PhoneBridgeParser {
    static func parse(rawParamsJson: String) -> PhoneBridgeAction {
        guard let data = rawParamsJson.data(using: .utf8),
              let obj = try? JSONSerialization.jsonObject(with: data) as? [String: Any]
        else {
            return .ignored
        }
        let action = (obj["action"] as? String)?
            .trimmingCharacters(in: .whitespacesAndNewlines)
            .lowercased() ?? ""
        let sessionId = nonBlankString(obj["sessionId"] ?? obj["session_id"])

        switch action {
        case "speak", "speak_on_phone", "speak_on_speaker":
            guard let text = nonBlankString(obj["text"] ?? obj["message"]) else { return .ignored }
            return .speak(text: String(text.prefix(1200)), sessionId: sessionId)

        case "copy", "copy_clipboard", "copy_to_phone_clipboard":
            guard let text = nonBlankString(obj["text"] ?? obj["content"]) else { return .ignored }
            let label = nonBlankString(obj["label"] ?? obj["title"])
            let sensitive = (obj["sensitive"] as? Bool) ?? false
            return .copyClipboard(
                text: String(text.prefix(16_384)),
                label: label,
                sensitive: sensitive,
                sessionId: sessionId
            )

        case "open_url", "open_url_on_phone", "expose_preview", "preview_url":
            guard let rawUrl = nonBlankString(obj["url"]),
                  isSafeWebLinkUrl(url: rawUrl)
            else {
                return .ignored
            }
            let label = nonBlankString(obj["label"] ?? obj["title"])
            return .openUrl(url: rawUrl, label: label, sessionId: sessionId)

        case "receive_file", "send_file", "send_file_to_phone", "share_file":
            guard let path = nonBlankString(obj["path"] ?? obj["filePath"] ?? obj["file_path"]) else {
                return .ignored
            }
            let title = nonBlankString(obj["title"] ?? obj["label"] ?? obj["caption"] ?? obj["filename"])
            let cwd = nonBlankString(obj["cwd"])
            return .sharedFile(path: path, title: title, cwd: cwd, sessionId: sessionId)

        default:
            return .ignored
        }
    }

    /// Extracts the unstripped `params.command` string from a raw `redstart/phone_action` JSON-RPC
    /// notification so strict validation can reject control/newline/bidi characters that
    /// `coreClassifyRawNotification` strips during pre-sanitization.
    static func extractRawSuggestedCommand(fromRawNotificationJson rawJson: String) -> String? {
        guard let data = rawJson.data(using: .utf8),
              let obj = try? JSONSerialization.jsonObject(with: data) as? [String: Any],
              let params = obj["params"] as? [String: Any],
              let rawCommand = params["command"] as? String
        else {
            return nil
        }
        return rawCommand
    }

    /// Enforces v0.11.0 multi-client session correlation scoping: when an action stamps a
    /// `sessionId`, it must match the currently viewed session.
    static func matchesActiveSession(actionSessionId: String?, activeSessionId: String?) -> Bool {
        guard let stamped = actionSessionId?.trimmingCharacters(in: .whitespacesAndNewlines),
              !stamped.isEmpty
        else {
            return true
        }
        guard let active = activeSessionId?.trimmingCharacters(in: .whitespacesAndNewlines),
              !active.isEmpty
        else {
            return false
        }
        return stamped == active
    }

    private static func nonBlankString(_ value: Any?) -> String? {
        guard let s = value as? String else { return nil }
        let trimmed = s.trimmingCharacters(in: .whitespacesAndNewlines)
        return trimmed.isEmpty ? nil : trimmed
    }
}

/// Actionable banner displayed in `ChatTimelineView` for live `redstart/phone_action` requests.
struct PhoneActionBanner: Identifiable, Equatable, Sendable {
    enum ActionKind: Equatable, Sendable {
        case openVirtualBrowser
        case copyText(String, sensitive: Bool)
        case openSafeUrl(String)
        case openPrivateShell(suggestedCommand: String)
        case previewWorkspaceFile(path: String, cwd: String?)
        case none
    }

    let id = UUID()
    let title: String
    let subtitle: String
    let actionLabel: String?
    let kind: ActionKind
}

/// Workspace file/diff preview paired with an optional overriding working directory from
/// `send_file_to_phone` (`receive_file`) payloads.
struct PendingWorkspacePreview: Identifiable, Equatable, Sendable {
    let target: WorkspacePreviewTarget
    let cwd: String?

    var id: String { "\(cwd ?? ""):\(target.id)" }
}
