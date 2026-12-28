import Foundation
import RedstartCore

/// Single flattened row in the iOS Workspace Files list, supporting VS Code `explorer.fileNesting`.
struct WorkspaceFileRowItem: Identifiable, Equatable, Sendable {
    let path: String
    let nestedCount: Int
    let isNestedExpanded: Bool
    let isNestedChild: Bool

    var id: String { isNestedChild ? "nested:\(path)" : "file:\(path)" }
    var hasNestedChildren: Bool { nestedCount > 0 }
}

/// Pure, UI-agnostic file-nesting flattener matching Redstart Web UI and Android.
enum WorkspaceFileNesting {
    static func flatten(
        files: [String],
        nestedGroups: [CoreFileNestingGroup],
        expandedParents: Set<String>,
        expandAll: Bool,
        nestedExpandDefault: Bool = false,
        collapsedParents: Set<String> = []
    ) -> [WorkspaceFileRowItem] {
        guard !files.isEmpty else { return [] }
        guard !nestedGroups.isEmpty else {
            return files.map {
                WorkspaceFileRowItem(
                    path: $0,
                    nestedCount: 0,
                    isNestedExpanded: false,
                    isNestedChild: false
                )
            }
        }

        let fileSet = Set(files)
        var rawByParent: [String: [String]] = [:]
        rawByParent.reserveCapacity(nestedGroups.count)
        for group in nestedGroups {
            rawByParent[group.parent] = group.children
        }

        var claimed = Set<String>()
        var childrenByParent: [String: [String]] = [:]

        for parent in files {
            if claimed.contains(parent) { continue }
            guard let rawChildren = rawByParent[parent], !rawChildren.isEmpty else { continue }
            var matched: [String] = []
            for child in rawChildren {
                if child == parent || claimed.contains(child) || childrenByParent[child] != nil {
                    continue
                }
                guard fileSet.contains(child) else { continue }
                claimed.insert(child)
                matched.append(child)
            }
            if !matched.isEmpty {
                matched.sort {
                    WorkspaceFormatters.splitPath($0).fileName.localizedCaseInsensitiveCompare(
                        WorkspaceFormatters.splitPath($1).fileName
                    ) == .orderedAscending
                }
                childrenByParent[parent] = matched
            }
        }

        var rows: [WorkspaceFileRowItem] = []
        rows.reserveCapacity(files.count)
        for path in files {
            if claimed.contains(path) { continue }
            let children = childrenByParent[path] ?? []
            let expanded = !children.isEmpty && (
                expandAll || (nestedExpandDefault ? !collapsedParents.contains(path) : expandedParents.contains(path))
            )
            rows.append(
                WorkspaceFileRowItem(
                    path: path,
                    nestedCount: children.count,
                    isNestedExpanded: expanded,
                    isNestedChild: false
                )
            )
            if expanded {
                for child in children {
                    rows.append(
                        WorkspaceFileRowItem(
                            path: child,
                            nestedCount: 0,
                            isNestedExpanded: false,
                            isNestedChild: true
                        )
                    )
                }
            }
        }
        return rows
    }
}
