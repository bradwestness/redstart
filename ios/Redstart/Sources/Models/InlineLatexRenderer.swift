import Foundation
import SwiftUI

/// Renders a raw inline LaTeX math expression (without surrounding `$`) into a styled
/// Foundation `AttributedString` using native serif italic runs, Unicode math symbols,
/// and sub/superscript baseline offsets.
enum InlineLatexRenderer {
    private static let maxRecursionDepth = 6
    private static let maxSqrtIndexScan = 32

    private static let symbols: [String: String] = [
        "alpha": "α", "beta": "β", "gamma": "γ", "delta": "δ", "epsilon": "ε",
        "varepsilon": "ε", "zeta": "ζ", "eta": "η", "theta": "θ", "iota": "ι",
        "kappa": "κ", "lambda": "λ", "mu": "μ", "nu": "ν", "xi": "ξ", "pi": "π",
        "rho": "ρ", "sigma": "σ", "tau": "τ", "upsilon": "υ", "phi": "φ", "varphi": "φ",
        "chi": "χ", "psi": "ψ", "omega": "ω",
        "Gamma": "Γ", "Delta": "Δ", "Theta": "Θ", "Lambda": "Λ", "Xi": "Ξ",
        "Pi": "Π", "Sigma": "Σ", "Phi": "Φ", "Psi": "Ψ", "Omega": "Ω",
        "infty": "∞", "pm": "±", "mp": "∓", "times": "×", "cdot": "·", "div": "÷",
        "le": "≤", "leq": "≤", "ge": "≥", "geq": "≥", "ne": "≠", "neq": "≠",
        "approx": "≈", "equiv": "≡", "sim": "∼", "propto": "∝",
        "in": "∈", "notin": "∉", "subset": "⊂", "subseteq": "⊆", "cup": "∪", "cap": "∩",
        "to": "→", "rightarrow": "→", "leftarrow": "←", "leftrightarrow": "↔",
        "Rightarrow": "⇒", "forall": "∀", "exists": "∃", "partial": "∂", "nabla": "∇",
        "sum": "∑", "prod": "∏", "int": "∫", "dots": "…", "ldots": "…", "cdots": "⋯",
    ]

    private static let blackboardBold: [Character: String] = [
        "R": "ℝ", "N": "ℕ", "Z": "ℤ", "Q": "ℚ", "C": "ℂ", "E": "𝔼", "P": "ℙ",
    ]

    static func render(
        _ source: String,
        basePointSize: CGFloat,
        depth: Int = 0
    ) -> AttributedString {
        var out = AttributedString()
        appendLatex(
            source,
            into: &out,
            basePointSize: basePointSize,
            font: .system(size: basePointSize, design: .serif).italic(),
            baselineOffset: nil,
            depth: depth
        )
        return out
    }

    private static func appendStyled(
        _ text: String,
        into out: inout AttributedString,
        font: Font,
        baselineOffset: CGFloat?
    ) {
        guard !text.isEmpty else { return }
        var piece = AttributedString(text)
        piece.font = font
        if let baselineOffset {
            piece.baselineOffset = baselineOffset
        }
        out.append(piece)
    }

    private static func appendLatex(
        _ source: String,
        into out: inout AttributedString,
        basePointSize: CGFloat,
        font: Font,
        baselineOffset: CGFloat?,
        depth: Int
    ) {
        if depth > maxRecursionDepth {
            appendStyled(source, into: &out, font: font, baselineOffset: baselineOffset)
            return
        }

        let chars = Array(source)
        let count = chars.count
        var i = 0

        while i < count {
            let ch = chars[i]
            if ch == "\\" {
                i = appendLatexCommand(
                    chars,
                    start: i,
                    into: &out,
                    basePointSize: basePointSize,
                    font: font,
                    baselineOffset: baselineOffset,
                    depth: depth
                )
            } else if ch == "^" || ch == "_" {
                let (arg, next) = readLatexGroup(chars, start: i + 1)
                let scriptSize = max(10, basePointSize * 0.72)
                let shift = (ch == "^" ? basePointSize * 0.28 : -basePointSize * 0.18)
                    + (baselineOffset ?? 0)
                appendLatex(
                    arg,
                    into: &out,
                    basePointSize: scriptSize,
                    font: .system(size: scriptSize, design: .serif),
                    baselineOffset: shift,
                    depth: depth + 1
                )
                i = next
            } else if ch == "{" || ch == "}" {
                i += 1
            } else if ch == "-" {
                appendStyled("−", into: &out, font: font, baselineOffset: baselineOffset)
                i += 1
            } else {
                appendStyled(String(ch), into: &out, font: font, baselineOffset: baselineOffset)
                i += 1
            }
        }
    }

    private static func appendLatexCommand(
        _ chars: [Character],
        start: Int,
        into out: inout AttributedString,
        basePointSize: CGFloat,
        font: Font,
        baselineOffset: CGFloat?,
        depth: Int
    ) -> Int {
        let count = chars.count
        var j = start + 1
        while j < count && isAsciiAlpha(chars[j]) {
            j += 1
        }
        if j == start + 1 {
            if j < count {
                let esc = chars[j]
                let rendered = (esc == "," || esc == ";" || esc == ":") ? "\u{2009}" : String(esc)
                appendStyled(rendered, into: &out, font: font, baselineOffset: baselineOffset)
                return j + 1
            }
            return count
        }

        let cmd = String(chars[(start + 1)..<j])
        switch cmd {
        case "left", "right":
            return j
        case "quad", "qquad":
            appendStyled("  ", into: &out, font: font, baselineOffset: baselineOffset)
            return j
        case "frac", "dfrac", "tfrac":
            let (num, n1) = readLatexGroup(chars, start: j)
            let (den, n2) = readLatexGroup(chars, start: n1)
            appendStyled("(", into: &out, font: font, baselineOffset: baselineOffset)
            appendLatex(num, into: &out, basePointSize: basePointSize, font: font, baselineOffset: baselineOffset, depth: depth + 1)
            appendStyled(")/(", into: &out, font: font, baselineOffset: baselineOffset)
            appendLatex(den, into: &out, basePointSize: basePointSize, font: font, baselineOffset: baselineOffset, depth: depth + 1)
            appendStyled(")", into: &out, font: font, baselineOffset: baselineOffset)
            return n2
        case "sqrt":
            var nextStart = j
            if nextStart < count && chars[nextStart] == "[" {
                if let closeBracket = findSqrtRootIndexClose(chars, openBracket: nextStart) {
                    nextStart = closeBracket + 1
                }
            }
            let (arg, n1) = readLatexGroup(chars, start: nextStart)
            appendStyled("√(", into: &out, font: font, baselineOffset: baselineOffset)
            appendLatex(arg, into: &out, basePointSize: basePointSize, font: font, baselineOffset: baselineOffset, depth: depth + 1)
            appendStyled(")", into: &out, font: font, baselineOffset: baselineOffset)
            return n1
        case "mathbb":
            let (arg, n1) = readLatexGroup(chars, start: j)
            let mapped = arg.map { blackboardBold[$0] ?? String($0) }.joined()
            appendStyled(mapped, into: &out, font: .system(size: basePointSize, design: .serif), baselineOffset: baselineOffset)
            return n1
        case "text", "mathrm", "operatorname":
            let (arg, n1) = readLatexGroup(chars, start: j)
            appendStyled(arg, into: &out, font: .system(size: basePointSize, design: .serif), baselineOffset: baselineOffset)
            return n1
        case "mathbf", "boldsymbol":
            let (arg, n1) = readLatexGroup(chars, start: j)
            appendLatex(
                arg,
                into: &out,
                basePointSize: basePointSize,
                font: .system(size: basePointSize, weight: .bold, design: .serif),
                baselineOffset: baselineOffset,
                depth: depth + 1
            )
            return n1
        default:
            let symbol = symbols[cmd] ?? cmd
            appendStyled(symbol, into: &out, font: font, baselineOffset: baselineOffset)
            return j
        }
    }

    /// Bounded O(1) scan for the closing `]` of an optional `\sqrt[n]{...}` root index.
    private static func findSqrtRootIndexClose(_ chars: [Character], openBracket: Int) -> Int? {
        let limit = min(chars.count, openBracket + 1 + maxSqrtIndexScan)
        var idx = openBracket + 1
        while idx < limit {
            let ch = chars[idx]
            if ch == "]" {
                return idx
            }
            if ch == "[" || ch == "{" || ch == "}" || ch.isNewline {
                return nil
            }
            idx += 1
        }
        return nil
    }

    private static func isAsciiAlpha(_ ch: Character) -> Bool {
        guard let scalar = ch.unicodeScalars.first, ch.unicodeScalars.count == 1 else {
            return false
        }
        return (scalar.value >= 65 && scalar.value <= 90)
            || (scalar.value >= 97 && scalar.value <= 122)
    }

    private static func readBracedGroup(_ chars: [Character], start: Int) -> (String, Int) {
        let count = chars.count
        var depth = 0
        var j = start
        while j < count {
            if chars[j] == "\\" && j + 1 < count {
                j += 2
                continue
            }
            if chars[j] == "{" {
                depth += 1
            } else if chars[j] == "}" {
                depth -= 1
                if depth == 0 {
                    return (String(chars[(start + 1)..<j]), j + 1)
                }
            }
            j += 1
        }
        return (String(chars[(start + 1)..<count]), count)
    }

    private static func readLatexGroup(_ chars: [Character], start: Int) -> (String, Int) {
        let count = chars.count
        var idx = start
        while idx < count && chars[idx] == " " {
            idx += 1
        }
        guard idx < count else { return ("", idx) }
        if chars[idx] == "{" {
            return readBracedGroup(chars, start: idx)
        }
        if chars[idx] != "\\" {
            return (String(chars[idx]), idx + 1)
        }
        var j = idx + 1
        while j < count && isAsciiAlpha(chars[j]) {
            j += 1
        }
        if j == idx + 1 && j < count {
            j += 1
        }
        return (String(chars[idx..<j]), j)
    }
}
