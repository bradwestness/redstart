import RedstartCore
import SwiftUI

/// Pure geometry and semantic rail resolution helpers shared by `GitCommitRailCanvas` and tests.
enum GitRailGeometry {
    static let maxSupportedLanes = 10
    static let laneWidth: CGFloat = 14
    static let horizontalInset: CGFloat = 10

    static let fallbackPaletteHex: [String] = [
        "#F05A28", "#38BDF8", "#4ADE80", "#C084FC",
        "#FBBF24", "#F472B6", "#2DD4BF", "#A3E635",
    ]

    static func clampedLaneCount(_ raw: Int32) -> Int {
        min(max(Int(raw), 1), maxSupportedLanes)
    }

    static func canvasWidth(lanes: Int32) -> CGFloat {
        CGFloat(clampedLaneCount(lanes)) * laneWidth + 12
    }

    static func laneCenterX(_ lane: Int32) -> CGFloat {
        horizontalInset + CGFloat(max(Int(lane), 0)) * laneWidth
    }

    static func parsePalette(_ hexList: [String]) -> [Color] {
        let parsed: [Color] = hexList.compactMap { raw in
            let cleaned = raw
                .trimmingCharacters(in: .whitespacesAndNewlines)
                .trimmingCharacters(in: CharacterSet(charactersIn: "#"))
            guard cleaned.count == 6, let value = UInt32(cleaned, radix: 16) else {
                return nil
            }
            return Color(hex: value)
        }
        if !parsed.isEmpty {
            return parsed
        }
        return fallbackPaletteHex.compactMap { raw in
            let cleaned = raw.trimmingCharacters(in: CharacterSet(charactersIn: "#"))
            guard let value = UInt32(cleaned, radix: 16) else { return nil }
            return Color(hex: value)
        }
    }

    static func color(for index: Int32, in palette: [Color]) -> Color {
        guard !palette.isEmpty else { return .accentColor }
        let mod = Int(index) % palette.count
        let safeIdx = mod >= 0 ? mod : (mod + palette.count)
        return palette[safeIdx]
    }

    /// Resolves a commit's `CoreSemanticRailRow`, synthesizing one from legacy graph edges
    /// when connected to an older host that omitted `rail`.
    static func resolveRow(for commit: CoreGitGraphCommit, maxLanes: Int32) -> CoreSemanticRailRow {
        let clampedLanes = Int32(clampedLaneCount(maxLanes))
        if let existing = commit.rail {
            return CoreSemanticRailRow(
                lanes: Int32(clampedLaneCount(max(existing.lanes, clampedLanes))),
                node: CoreRailNode(
                    lane: max(0, existing.node.lane),
                    colorIdx: max(0, existing.node.colorIdx),
                    kind: existing.node.kind
                ),
                tracks: existing.tracks.map { track in
                    CoreRailTrack(
                        kind: track.kind,
                        fromLane: max(0, track.fromLane),
                        toLane: max(0, track.toLane),
                        colorIdx: max(0, track.colorIdx)
                    )
                }
            )
        }

        var tracks: [CoreRailTrack] = []
        for col in commit.passThrough {
            let safeCol = max(0, col)
            tracks.append(CoreRailTrack(kind: .passThrough, fromLane: safeCol, toLane: safeCol, colorIdx: safeCol))
        }
        for edge in commit.inEdges {
            let kind: CoreRailTrackKind = edge.fromCol == edge.toCol ? .inStraight : .inMerge
            tracks.append(CoreRailTrack(
                kind: kind,
                fromLane: max(0, edge.fromCol),
                toLane: max(0, edge.toCol),
                colorIdx: max(0, edge.colorIdx)
            ))
        }
        for edge in commit.outEdges {
            let kind: CoreRailTrackKind = edge.fromCol == edge.toCol ? .outStraight : .outFork
            tracks.append(CoreRailTrack(
                kind: kind,
                fromLane: max(0, edge.fromCol),
                toLane: max(0, edge.toCol),
                colorIdx: max(0, edge.colorIdx)
            ))
        }

        let nodeKind: CoreRailNodeKind
        if commit.parents.count > 1 {
            nodeKind = .merge
        } else if commit.parents.isEmpty {
            nodeKind = .root
        } else if commit.inEdges.isEmpty {
            nodeKind = .tip
        } else {
            nodeKind = .commit
        }

        return CoreSemanticRailRow(
            lanes: clampedLanes,
            node: CoreRailNode(
                lane: max(0, commit.col),
                colorIdx: max(0, commit.colorIdx),
                kind: nodeKind
            ),
            tracks: tracks
        )
    }
}

/// Native SwiftUI `Canvas` rendering connected multi-branch Git commit graph rails,
/// cubic-Bezier merge/fork curves, and commit/merge/tip nodes.
struct GitCommitRailCanvas: View {
    let row: CoreSemanticRailRow
    let railPaletteHex: [String]
    let surfaceColor: Color

    var body: some View {
        let colors = GitRailGeometry.parsePalette(railPaletteHex)
        let width = GitRailGeometry.canvasWidth(lanes: row.lanes)

        Canvas { context, size in
            let cy = size.height / 2.0
            let strokeStyle = StrokeStyle(lineWidth: 2.0, lineCap: .round, lineJoin: .round)

            for track in row.tracks {
                let x1 = GitRailGeometry.laneCenterX(track.fromLane)
                let x2 = GitRailGeometry.laneCenterX(track.toLane)
                let color = GitRailGeometry.color(for: track.colorIdx, in: colors)

                switch track.kind {
                case .passThrough:
                    var path = Path()
                    path.move(to: CGPoint(x: x1, y: 0))
                    path.addLine(to: CGPoint(x: x1, y: size.height))
                    context.stroke(path, with: .color(color.opacity(0.78)), style: strokeStyle)

                case .inStraight:
                    var path = Path()
                    path.move(to: CGPoint(x: x1, y: 0))
                    path.addLine(to: CGPoint(x: x2, y: cy))
                    context.stroke(path, with: .color(color), style: strokeStyle)

                case .inMerge:
                    var path = Path()
                    path.move(to: CGPoint(x: x1, y: 0))
                    path.addCurve(
                        to: CGPoint(x: x2, y: cy),
                        control1: CGPoint(x: x1, y: cy * 0.65),
                        control2: CGPoint(x: x2, y: cy * 0.35)
                    )
                    context.stroke(path, with: .color(color), style: strokeStyle)

                case .outStraight:
                    var path = Path()
                    path.move(to: CGPoint(x: x1, y: cy))
                    path.addLine(to: CGPoint(x: x2, y: size.height))
                    context.stroke(path, with: .color(color), style: strokeStyle)

                case .outFork, .outJoin:
                    var path = Path()
                    path.move(to: CGPoint(x: x1, y: cy))
                    path.addCurve(
                        to: CGPoint(x: x2, y: size.height),
                        control1: CGPoint(x: x1, y: cy + (size.height - cy) * 0.65),
                        control2: CGPoint(x: x2, y: cy + (size.height - cy) * 0.35)
                    )
                    context.stroke(path, with: .color(color), style: strokeStyle)
                }
            }

            let cx = GitRailGeometry.laneCenterX(row.node.lane)
            let nodeColor = GitRailGeometry.color(for: row.node.colorIdx, in: colors)
            switch row.node.kind {
            case .merge:
                let r: CGFloat = 4.5
                let rect = CGRect(x: cx - r, y: cy - r, width: r * 2, height: r * 2)
                context.fill(Path(ellipseIn: rect), with: .color(surfaceColor))
                context.stroke(
                    Path(ellipseIn: rect),
                    with: .color(nodeColor),
                    style: StrokeStyle(lineWidth: 2.2)
                )
            case .tip:
                let haloR: CGFloat = 6.5
                let haloRect = CGRect(x: cx - haloR, y: cy - haloR, width: haloR * 2, height: haloR * 2)
                context.fill(Path(ellipseIn: haloRect), with: .color(nodeColor.opacity(0.24)))
                let r: CGFloat = 4.0
                let rect = CGRect(x: cx - r, y: cy - r, width: r * 2, height: r * 2)
                context.fill(Path(ellipseIn: rect), with: .color(nodeColor))
            case .commit, .root:
                let r: CGFloat = 4.0
                let rect = CGRect(x: cx - r, y: cy - r, width: r * 2, height: r * 2)
                context.fill(Path(ellipseIn: rect), with: .color(nodeColor))
            }
        }
        .frame(width: width)
        .frame(minHeight: 54, maxHeight: .infinity)
    }
}
