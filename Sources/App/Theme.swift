import AppKit
import SwiftUI

/// The app's shared Warm Paper (light) and Inkwell (dark) palette with signature Red Pen vermilion.
/// Both SwiftUI views and `DiffView`'s AppKit table cells read from here so colors stay unified across light and dark.
enum RedPenTheme {
    // MARK: - Signature Red Pen Vermilion

    static let nsVermilion = dynamic(light: 0xC8372D, dark: 0xE85D4F)
    static let nsVermilionSoft = dynamic(light: 0xC8372D, lightAlpha: 0.10, dark: 0xE85D4F, darkAlpha: 0.16)
    static let nsVermilionTint = dynamic(light: 0xFDF6F5, dark: 0x261B1A)
    static let nsVermilionBorder = dynamic(light: 0xC8372D, lightAlpha: 0.24, dark: 0xE85D4F, darkAlpha: 0.32)

    static let vermilion = Color(nsColor: nsVermilion)
    static let vermilionSoft = Color(nsColor: nsVermilionSoft)
    static let vermilionTint = Color(nsColor: nsVermilionTint)
    static let vermilionBorder = Color(nsColor: nsVermilionBorder)

    // MARK: - Surfaces (Warm Paper & Inkwell)

    static let nsChromeBg = dynamic(light: 0xFAF8F5, dark: 0x1E1D1B)
    static let nsCanvasBg = dynamic(light: 0xFFFFFF, dark: 0x181716)
    static let nsSurfaceSubtle = dynamic(light: 0xF4F1EC, dark: 0x23211F)
    static let nsHairline = dynamic(light: 0x1C1B19, lightAlpha: 0.09, dark: 0xFFFAF2, darkAlpha: 0.09)

    static let chromeBg = Color(nsColor: nsChromeBg)
    static let canvasBg = Color(nsColor: nsCanvasBg)
    static let surfaceSubtle = Color(nsColor: nsSurfaceSubtle)
    static let hairline = Color(nsColor: nsHairline)

    // MARK: - Secondary Semantic Inks (never fight the red pen)

    static let nsForgeInk = dynamic(light: 0x4A5D7E, dark: 0x7EA0D6)
    static let nsForgeTint = dynamic(light: 0xF6F8FB, dark: 0x1B2028)
    static let nsTourInk = dynamic(light: 0xA66E1E, dark: 0xDBA14B)
    static let nsTourTint = dynamic(light: 0xFBF8F1, dark: 0x241F17)
    static let nsAgentInk = dynamic(light: 0x5A4B8A, dark: 0xA995E0)
    static let nsAgentTint = dynamic(light: 0xF8F6FB, dark: 0x201D28)
    static let nsHouseInk = dynamic(light: 0x3D6B5E, dark: 0x6FB5A1)
    static let nsHouseTint = dynamic(light: 0xF4F9F7, dark: 0x1A2421)

    static let forgeInk = Color(nsColor: nsForgeInk)
    static let forgeTint = Color(nsColor: nsForgeTint)
    static let tourInk = Color(nsColor: nsTourInk)
    static let tourTint = Color(nsColor: nsTourTint)
    static let agentInk = Color(nsColor: nsAgentInk)
    static let agentTint = Color(nsColor: nsAgentTint)
    static let houseInk = Color(nsColor: nsHouseInk)
    static let houseTint = Color(nsColor: nsHouseTint)

    // MARK: - Status

    static let nsOk = dynamic(light: 0x2D8653, dark: 0x5EC284)
    static let nsWarn = dynamic(light: 0xB87614, dark: 0xE2A94B)
    static let nsHighlightBg = dynamic(light: 0xFFE633, lightAlpha: 0.45, dark: 0xF5D018, darkAlpha: 0.34)

    static let ok = Color(nsColor: nsOk)
    static let warn = Color(nsColor: nsWarn)
    static let highlightBg = Color(nsColor: nsHighlightBg)

    // MARK: - Desaturated Diff Tints (sage green & dusty rose)

    static let nsDiffAddBg = dynamic(light: 0x2D8653, lightAlpha: 0.085, dark: 0x4AA870, darkAlpha: 0.12)
    static let nsDiffAddGutter = dynamic(light: 0x2D8653, lightAlpha: 0.15, dark: 0x4AA870, darkAlpha: 0.19)
    static let nsDiffAddText = dynamic(light: 0x227345, dark: 0x6EC48F)
    static let nsDiffAddWord = dynamic(light: 0x2D8653, lightAlpha: 0.20, dark: 0x4AA870, darkAlpha: 0.28)

    static let nsDiffDelBg = dynamic(light: 0xA84C4C, lightAlpha: 0.08, dark: 0xBA5656, darkAlpha: 0.12)
    static let nsDiffDelGutter = dynamic(light: 0xA84C4C, lightAlpha: 0.14, dark: 0xBA5656, darkAlpha: 0.19)
    static let nsDiffDelText = dynamic(light: 0x9E4343, dark: 0xD47A7A)
    static let nsDiffDelWord = dynamic(light: 0xA84C4C, lightAlpha: 0.20, dark: 0xBA5656, darkAlpha: 0.28)

    static let nsDiffHunkBg = dynamic(light: 0xF7F5F1, dark: 0x1F1E1C)

    static let diffAddText = Color(nsColor: nsDiffAddText)
    static let diffDelText = Color(nsColor: nsDiffDelText)

    // MARK: - Helpers

    static func dynamic(light: UInt32, lightAlpha: CGFloat = 1, dark: UInt32, darkAlpha: CGFloat = 1) -> NSColor {
        NSColor(name: nil) { appearance in
            let isDark = appearance.bestMatch(from: [.darkAqua, .aqua]) == .darkAqua
            return rgb(isDark ? dark : light, alpha: isDark ? darkAlpha : lightAlpha)
        }
    }

    private static func rgb(_ hex: UInt32, alpha: CGFloat = 1) -> NSColor {
        NSColor(
            srgbRed: CGFloat((hex >> 16) & 0xFF) / 255,
            green: CGFloat((hex >> 8) & 0xFF) / 255,
            blue: CGFloat(hex & 0xFF) / 255,
            alpha: alpha
        )
    }
}
