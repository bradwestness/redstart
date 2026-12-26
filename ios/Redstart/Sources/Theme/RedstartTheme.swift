import SwiftUI

enum ThemePreference: String, CaseIterable, Codable, Identifiable, Sendable {
    case system
    case light
    case dark

    var id: String { rawValue }

    var label: String {
        switch self {
        case .system: "System"
        case .light: "Light"
        case .dark: "Dark"
        }
    }

    var colorScheme: ColorScheme? {
        switch self {
        case .system: nil
        case .light: .light
        case .dark: .dark
        }
    }
}

enum ChatFontFamily: String, CaseIterable, Codable, Identifiable, Sendable {
    case serif
    case sans
    case mono

    var id: String { rawValue }

    var label: String {
        switch self {
        case .sans: "Sans"
        case .serif: "Serif"
        case .mono: "Mono"
        }
    }
}

enum ChatTextSize: String, CaseIterable, Codable, Identifiable, Sendable {
    case small
    case medium
    case large

    var id: String { rawValue }

    var label: String {
        switch self {
        case .small: "Small"
        case .medium: "Medium"
        case .large: "Large"
        }
    }

    var bodyPointSize: CGFloat {
        switch self {
        case .small: 14.5
        case .medium: 16.0
        case .large: 18.0
        }
    }

    var codePointSize: CGFloat {
        switch self {
        case .small: 12.5
        case .medium: 13.5
        case .large: 15.0
        }
    }
}

/// Obsidian / Alabaster Studio semantic palette matching Redstart Web UI and Android tokens.
struct RedstartPalette: Sendable {
    let primary: Color
    let onPrimary: Color
    let primaryContainer: Color
    let canvas: Color
    let chromeSurface: Color
    let elevatedSurface: Color
    let tonalFill: Color
    let hairline: Color
    let primaryText: Color
    let secondaryText: Color
    let okText: Color
    let warnText: Color
    let cautionText: Color
    let errText: Color
    let infoText: Color
    let purpleText: Color
    let folderIcon: Color

    static let dark = RedstartPalette(
        primary: Color(hex: 0xDD633A),
        onPrimary: Color(hex: 0x14171D),
        primaryContainer: Color(hex: 0x3A2422),
        canvas: Color(hex: 0x14171D),
        chromeSurface: Color(hex: 0x181C23),
        elevatedSurface: Color(hex: 0x1D222B),
        tonalFill: Color(hex: 0x242A36),
        hairline: Color.white.opacity(0.08),
        primaryText: Color(hex: 0xD4DAE6),
        secondaryText: Color(hex: 0x858F9F),
        okText: Color(hex: 0x4ADE80),
        warnText: Color(hex: 0xFBBF24),
        cautionText: Color(hex: 0xFB923C),
        errText: Color(hex: 0xF87171),
        infoText: Color(hex: 0x38BDF8),
        purpleText: Color(hex: 0xC084FC),
        folderIcon: Color(hex: 0xE2A74E)
    )

    static let light = RedstartPalette(
        primary: Color(hex: 0xCC5229),
        onPrimary: .white,
        primaryContainer: Color(hex: 0xFDE9E1),
        canvas: Color(hex: 0xF8F9FB),
        chromeSurface: Color(hex: 0xF2F4F7),
        elevatedSurface: .white,
        tonalFill: Color(hex: 0xEBEEF3),
        hairline: Color(hex: 0x0F172A).opacity(0.09),
        primaryText: Color(hex: 0x181C23),
        secondaryText: Color(hex: 0x5D6676),
        okText: Color(hex: 0x166534),
        warnText: Color(hex: 0x92400E),
        cautionText: Color(hex: 0x9A3412),
        errText: Color(hex: 0xB91C1C),
        infoText: Color(hex: 0x0369A1),
        purpleText: Color(hex: 0x7E22CE),
        folderIcon: Color(hex: 0xB45309)
    )

    static func forScheme(_ scheme: ColorScheme) -> RedstartPalette {
        scheme == .dark ? .dark : .light
    }
}

enum RedstartTypography {
    static func proseFont(family: ChatFontFamily, size: ChatTextSize) -> Font {
        let pt = size.bodyPointSize
        switch family {
        case .serif:
            return .custom("Literata", size: pt, relativeTo: .body)
        case .sans:
            return .custom("Inter Variable", size: pt, relativeTo: .body)
        case .mono:
            return .custom("Monaspace Neon Var", size: size.codePointSize + 0.5, relativeTo: .body)
        }
    }

    static func userBubbleFont(size: ChatTextSize) -> Font {
        .custom("Inter Variable", size: size.bodyPointSize, relativeTo: .body)
    }

    static func codeFont(size: ChatTextSize) -> Font {
        .custom("Monaspace Neon Var", size: size.codePointSize, relativeTo: .footnote)
    }
}

extension Color {
    init(hex: UInt32, opacity: Double = 1.0) {
        let r = Double((hex >> 16) & 0xFF) / 255.0
        let g = Double((hex >> 8) & 0xFF) / 255.0
        let b = Double(hex & 0xFF) / 255.0
        self.init(.sRGB, red: r, green: g, blue: b, opacity: opacity)
    }
}
