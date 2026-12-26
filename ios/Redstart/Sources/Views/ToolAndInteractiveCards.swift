import RedstartCore
import SwiftUI

struct ToolCallCard: View {
    let title: String
    let kind: String?
    let status: String
    let detail: String?
    let textSize: ChatTextSize
    let palette: RedstartPalette

    @State private var expanded = false

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            Button {
                if let detail, !detail.isEmpty {
                    withAnimation(.easeInOut(duration: 0.16)) {
                        expanded.toggle()
                    }
                }
            } label: {
                HStack(spacing: 8) {
                    statusIcon
                    Text(title)
                        .font(.footnote.weight(.medium))
                        .foregroundStyle(palette.primaryText)
                        .lineLimit(2)
                        .multilineTextAlignment(.leading)
                    Spacer()
                    if let kind, !kind.isEmpty {
                        Text(kind)
                            .font(.caption2.monospaced())
                            .padding(.horizontal, 6)
                            .padding(.vertical, 2)
                            .background(palette.tonalFill, in: Capsule())
                            .foregroundStyle(palette.secondaryText)
                    }
                    if let detail, !detail.isEmpty {
                        Image(systemName: expanded ? "chevron.up" : "chevron.down")
                            .font(.caption2)
                            .foregroundStyle(palette.secondaryText)
                    }
                }
                .padding(.horizontal, 10)
                .padding(.vertical, 8)
            }
            .buttonStyle(.plain)

            if expanded, let detail, !detail.isEmpty {
                Divider().overlay(palette.hairline)
                ScrollView(.horizontal, showsIndicators: true) {
                    Text(detail)
                        .font(RedstartTypography.codeFont(size: textSize))
                        .foregroundStyle(palette.secondaryText)
                        .textSelection(.enabled)
                        .padding(10)
                }
                .background(palette.canvas.opacity(0.6))
            }
        }
        .background(palette.elevatedSurface, in: RoundedRectangle(cornerRadius: 10, style: .continuous))
        .overlay(
            RoundedRectangle(cornerRadius: 10, style: .continuous)
                .stroke(palette.hairline, lineWidth: 1)
        )
    }

    @ViewBuilder
    private var statusIcon: some View {
        switch status.lowercased() {
        case "completed", "done", "ok":
            Image(systemName: "checkmark.circle.fill")
                .foregroundStyle(palette.okText)
                .font(.footnote)
        case "failed", "error", "cancelled":
            Image(systemName: "xmark.circle.fill")
                .foregroundStyle(palette.errText)
                .font(.footnote)
        default:
            ProgressView()
                .controlSize(.mini)
        }
    }
}

struct PlanProgressBar: View {
    let steps: [PlanStep]
    let palette: RedstartPalette

    @State private var expanded = false

    private var completedCount: Int {
        steps.filter { $0.status.lowercased() == "completed" }.count
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            Button {
                withAnimation(.easeInOut(duration: 0.16)) {
                    expanded.toggle()
                }
            } label: {
                HStack(spacing: 8) {
                    Image(systemName: "checklist")
                        .foregroundStyle(palette.primary)
                    Text("Plan (\(completedCount)/\(steps.count))")
                        .font(.caption.weight(.semibold))
                        .foregroundStyle(palette.primaryText)
                    Spacer()
                    Image(systemName: expanded ? "chevron.up" : "chevron.down")
                        .font(.caption2)
                        .foregroundStyle(palette.secondaryText)
                }
            }
            .buttonStyle(.plain)

            if expanded {
                VStack(alignment: .leading, spacing: 5) {
                    ForEach(Array(steps.enumerated()), id: \.offset) { _, step in
                        HStack(alignment: .top, spacing: 6) {
                            Image(systemName: stepIcon(step.status))
                                .font(.caption)
                                .foregroundStyle(stepTint(step.status))
                                .padding(.top, 2)
                            Text(step.content)
                                .font(.caption)
                                .foregroundStyle(palette.primaryText)
                        }
                    }
                }
                .padding(.top, 2)
            }
        }
        .padding(.horizontal, 12)
        .padding(.vertical, 8)
        .background(palette.elevatedSurface)
        .overlay(alignment: .bottom) {
            Divider().overlay(palette.hairline)
        }
    }

    private func stepIcon(_ status: String) -> String {
        switch status.lowercased() {
        case "completed": "checkmark.circle.fill"
        case "in_progress": "circle.dotted.circle.fill"
        default: "circle"
        }
    }

    private func stepTint(_ status: String) -> Color {
        switch status.lowercased() {
        case "completed": palette.okText
        case "in_progress": palette.primary
        default: palette.secondaryText
        }
    }
}

struct PermissionApprovalCard: View {
    let permission: PendingPermission
    let palette: RedstartPalette
    let onRespond: (String?, [String: String]) -> Void

    @State private var selectedOptions: [Int: [String]]
    @State private var freeTextAnswers: [Int: String] = [:]

    init(
        permission: PendingPermission,
        palette: RedstartPalette,
        onRespond: @escaping (String?, [String: String]) -> Void
    ) {
        self.permission = permission
        self.palette = palette
        self.onRespond = onRespond
        var initial: [Int: [String]] = [:]
        for (idx, q) in permission.questions.enumerated() where !q.multiSelect {
            if let first = q.options.first?.label {
                initial[idx] = [first]
            }
        }
        _selectedOptions = State(initialValue: initial)
    }

    private var collectedAnswers: [String: String] {
        InteractiveFormHelpers.collectQuestionAnswers(
            questions: permission.questions,
            selectedOptions: selectedOptions,
            freeTextAnswers: freeTextAnswers
        )
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            Label("Approval Needed", systemImage: "hand.raised.fill")
                .font(.caption.weight(.semibold))
                .foregroundStyle(palette.cautionText)

            Text(permission.title)
                .font(.subheadline.weight(.medium))
                .foregroundStyle(palette.primaryText)

            if !permission.questions.isEmpty {
                ForEach(Array(permission.questions.enumerated()), id: \.offset) { qIdx, q in
                    VStack(alignment: .leading, spacing: 6) {
                        Text(q.question)
                            .font(.caption.weight(.semibold))
                            .foregroundStyle(palette.primaryText)
                        if !q.options.isEmpty {
                            let picked = selectedOptions[qIdx] ?? []
                            ForEach(q.options, id: \.label) { opt in
                                let selected = picked.contains(opt.label)
                                let iconName: String = if q.multiSelect {
                                    selected ? "checkmark.square.fill" : "square"
                                } else {
                                    selected ? "largecircle.fill.circle" : "circle"
                                }
                                Button {
                                    toggleOption(questionIndex: qIdx, label: opt.label, multiSelect: q.multiSelect)
                                } label: {
                                    HStack(spacing: 8) {
                                        Image(systemName: iconName)
                                            .foregroundStyle(selected ? palette.primary : palette.secondaryText)
                                        VStack(alignment: .leading, spacing: 2) {
                                            Text(opt.label)
                                                .font(.caption.weight(.medium))
                                                .foregroundStyle(palette.primaryText)
                                            if let desc = opt.description, !desc.isEmpty {
                                                Text(desc)
                                                    .font(.caption2)
                                                    .foregroundStyle(palette.secondaryText)
                                            }
                                        }
                                        Spacer()
                                    }
                                    .padding(8)
                                    .background(
                                        selected ? palette.primaryContainer : palette.tonalFill,
                                        in: RoundedRectangle(cornerRadius: 8)
                                    )
                                }
                                .buttonStyle(.plain)
                            }
                        } else {
                            TextField("Type answer…", text: Binding(
                                get: { freeTextAnswers[qIdx] ?? "" },
                                set: { freeTextAnswers[qIdx] = $0 }
                            ))
                            .textFieldStyle(.roundedBorder)
                            .font(.caption)
                        }
                    }
                }
            }

            HStack(spacing: 8) {
                ForEach(permission.options, id: \.optionId) { opt in
                    let isAllow = opt.kind?.lowercased().contains("allow") == true
                    Button(opt.name) {
                        onRespond(opt.optionId, collectedAnswers)
                    }
                    .buttonStyle(.borderedProminent)
                    .tint(isAllow ? palette.primary : palette.tonalFill)
                    .controlSize(.small)
                }
                if permission.options.isEmpty {
                    Button("Approve") { onRespond("allow_once", collectedAnswers) }
                        .buttonStyle(.borderedProminent)
                        .controlSize(.small)
                }
                Button("Deny") { onRespond(nil, [:]) }
                    .buttonStyle(.bordered)
                    .controlSize(.small)
            }
        }
        .padding(12)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(palette.elevatedSurface, in: RoundedRectangle(cornerRadius: 12, style: .continuous))
        .overlay(
            RoundedRectangle(cornerRadius: 12, style: .continuous)
                .stroke(palette.cautionText.opacity(0.45), lineWidth: 1)
        )
    }

    private func toggleOption(questionIndex: Int, label: String, multiSelect: Bool) {
        if multiSelect {
            var current = selectedOptions[questionIndex] ?? []
            if let existing = current.firstIndex(of: label) {
                current.remove(at: existing)
            } else {
                current.append(label)
            }
            selectedOptions[questionIndex] = current
        } else {
            selectedOptions[questionIndex] = [label]
        }
    }
}

struct ElicitationPromptCard: View {
    let elicitation: PendingElicitation
    let palette: RedstartPalette
    let onRespond: (String, String?) -> Void

    @State private var fieldValues: [String: String] = [:]

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            Label("Input Requested", systemImage: "questionmark.bubble.fill")
                .font(.caption.weight(.semibold))
                .foregroundStyle(palette.infoText)

            Text(elicitation.message)
                .font(.subheadline)
                .foregroundStyle(palette.primaryText)

            if let urlStr = elicitation.url,
               isSafeWebLinkUrl(url: urlStr),
               let url = URL(string: urlStr) {
                Link(destination: url) {
                    Label(urlStr, systemImage: "arrow.up.right.square")
                        .font(.caption)
                        .lineLimit(1)
                }
            }

            ForEach(elicitation.fields, id: \.name) { field in
                VStack(alignment: .leading, spacing: 4) {
                    if !field.options.isEmpty {
                        Text(field.title + (field.required ? " *" : ""))
                            .font(.caption.weight(.semibold))
                        Picker(field.title, selection: Binding(
                            get: { fieldValues[field.name] ?? field.defaultValue ?? field.options.first?.value ?? "" },
                            set: { fieldValues[field.name] = $0 }
                        )) {
                            ForEach(field.options, id: \.value) { opt in
                                Text(opt.label).tag(opt.value)
                            }
                        }
                        .pickerStyle(.menu)
                    } else if field.fieldType == "boolean" {
                        Toggle(isOn: Binding(
                            get: {
                                let raw = fieldValues[field.name] ?? field.defaultValue ?? "false"
                                return InteractiveFormHelpers.parseBool(raw) ?? false
                            },
                            set: { fieldValues[field.name] = $0 ? "true" : "false" }
                        )) {
                            Text(field.title + (field.required ? " *" : ""))
                                .font(.caption.weight(.semibold))
                        }
                    } else {
                        Text(field.title + (field.required ? " *" : ""))
                            .font(.caption.weight(.semibold))
                        TextField(field.description ?? field.title, text: Binding(
                            get: { fieldValues[field.name] ?? field.defaultValue ?? "" },
                            set: { fieldValues[field.name] = $0 }
                        ))
                        .textFieldStyle(.roundedBorder)
                        .font(.caption)
                    }
                }
            }

            HStack(spacing: 8) {
                Button("Submit") {
                    let payload = InteractiveFormHelpers.buildElicitationContentJson(
                        fields: elicitation.fields,
                        values: fieldValues
                    )
                    onRespond("accept", payload)
                }
                .buttonStyle(.borderedProminent)
                .controlSize(.small)

                Button("Decline") {
                    onRespond("decline", nil)
                }
                .buttonStyle(.bordered)
                .controlSize(.small)
            }
        }
        .padding(12)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(palette.elevatedSurface, in: RoundedRectangle(cornerRadius: 12, style: .continuous))
        .overlay(
            RoundedRectangle(cornerRadius: 12, style: .continuous)
                .stroke(palette.infoText.opacity(0.45), lineWidth: 1)
        )
    }
}
