import SwiftUI
#if canImport(UIKit)
import UIKit
#endif

/// Semantic colors modeled on the DSH iOS reference (MIT © 2026 ImPai),
/// re-implemented for Pharos. See docs/ios/ATTRIBUTION.md.

#if canImport(UIKit)
private func rgb(_ hex: UInt32) -> (CGFloat, CGFloat, CGFloat) {
    (
        CGFloat((hex >> 16) & 0xFF) / 255,
        CGFloat((hex >> 8) & 0xFF) / 255,
        CGFloat(hex & 0xFF) / 255
    )
}

extension Color {
    init(hex: UInt32) {
        let (r, g, b) = rgb(hex)
        self.init(.sRGB, red: Double(r), green: Double(g), blue: Double(b), opacity: 1)
    }

    init(light: UInt32, dark: UInt32) {
        let (lr, lg, lb) = rgb(light)
        let (dr, dg, db) = rgb(dark)
        self.init(uiColor: UIColor { traits in
            traits.userInterfaceStyle == .dark
                ? UIColor(red: dr, green: dg, blue: db, alpha: 1)
                : UIColor(red: lr, green: lg, blue: lb, alpha: 1)
        })
    }

    static let phAccentBlue = Color(hex: 0x0A84FF)
    static let phAccentGreen = Color(hex: 0x20C997)
    static let phWarning = Color(hex: 0xFF9F0A)
    static let phDestructive = Color(hex: 0xFF453A)

    static let phSurfacePrimary = Color(light: 0xF2F2F7, dark: 0x202022)
    static let phSurfaceElevated = Color(light: 0xFFFFFF, dark: 0x29292B)
    static let phSurfaceSelected = Color(light: 0xE5E5EA, dark: 0x242426)
    static let phBackgroundPrimary = Color(light: 0xFFFFFF, dark: 0x000000)
}
#else
extension Color {
    static let phAccentBlue = Color.blue
    static let phAccentGreen = Color.green
    static let phWarning = Color.orange
    static let phDestructive = Color.red
    static let phSurfacePrimary = Color.gray.opacity(0.15)
    static let phSurfaceElevated = Color.gray.opacity(0.1)
    static let phSurfaceSelected = Color.gray.opacity(0.2)
    static let phBackgroundPrimary = Color(nsColor: .windowBackgroundColor)
}
#endif

enum PharosRadius {
    static let small: CGFloat = 10
    static let medium: CGFloat = 16
    static let large: CGFloat = 24
    static let xLarge: CGFloat = 30
}
