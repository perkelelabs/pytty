import AppKit
import CoreText
import PyTTYCore

/// Resolved colours and fonts of the sidebar, built from `Core.SidebarLookInfo`
/// (`pytty_app_sidebar_look`, `pytty_app_sidebar_font_family`, `pytty_app_window_opacity`,
/// `pytty_app_sidebar_font_files`). Reloaded at `CONFIG_RELOADED` and appearance changes.
struct SidebarLook: Equatable {
    let backgroundRGB: UInt32
    let foregroundRGB: UInt32
    let isDark: Bool
    let opacity: Double
    let background: NSColor
    let foreground: NSColor
    let dim: NSColor
    let selected: NSColor
    let selectedForeground: NSColor
    let blocked: NSColor
    let error: NSColor
    let done: NSColor
    let working: NSColor
    let idle: NSColor
    let unknown: NSColor
    let agentIconColors: [UInt32: NSColor]
    let font: NSFont
    let boldFont: NSFont
    /// Slightly smaller font (~0.92x) for priority secondary metadata and compact program labels.
    let secondaryFont: NSFont
    /// 1 pt section divider blended from `foreground` (Spaces/Agents horizontal divider).
    let divider: NSColor
    /// 1 pt structural divider pre-blended onto `background` at `opacity` (Spaces/Terminal
    /// vertical divider and split pane dividers, covering `window.backgroundColor`).
    let dividerSurface: NSColor
    /// Subtle 1 pt tier divider colour blended from `foreground` (adapts to dark and light themes).
    let tierDivider: NSColor
    /// Advance width of one cell in `font` (used for the 2-cell symbol and number columns).
    let cellWidth: CGFloat
    /// Height of one single-line row in `font`.
    let lineHeight: CGFloat
    /// Height of one single line in `secondaryFont`.
    let secondaryLineHeight: CGFloat

    /// Font files already registered with CoreText for this process (`[font] files`).
    @MainActor private static var registeredFontFiles: Set<String> = []

    /// Registers any new `[font] files` for this process, then resolves `info` into colours
    /// and fonts. Never falls back to the non-monospace system font.
    @MainActor
    init(_ info: Core.SidebarLookInfo) {
        Self.registerFontFiles(info.fontFiles)
        backgroundRGB = info.background
        foregroundRGB = info.foreground
        isDark = Self.isDarkColor(info.background)
        opacity = info.opacity
        background = Self.color(info.background, alpha: CGFloat(info.opacity))
        foreground = Self.color(info.foreground)
        dim = Self.color(info.dim)
        selected = Self.color(info.selected)
        selectedForeground = Self.color(info.selectedForeground)
        blocked = Self.color(info.blocked)
        error = Self.color(info.error)
        done = Self.color(info.done)
        working = Self.color(info.working)
        idle = Self.color(info.idle)
        unknown = Self.color(info.unknown)
        agentIconColors = info.agentIconColors.mapValues { Self.color($0) }
        let size = max(1, info.fontSize)
        font = Self.resolveFont(family: info.fontFamily, size: size, bold: false)
        boldFont = Self.resolveFont(family: info.fontFamily, size: size, bold: true)
        secondaryFont = Self.resolveFont(family: info.fontFamily, size: max(1, size * Self.secondaryFontScale), bold: false)
        divider = foreground.withAlphaComponent(Self.dividerAlpha)
        dividerSurface = Self.blend(info.background, toward: info.foreground,
                                    fraction: Self.dividerAlpha, alpha: CGFloat(info.opacity))
        tierDivider = foreground.withAlphaComponent(Self.tierDividerAlpha)
        let sample = NSAttributedString(string: "0", attributes: [.font: font])
        cellWidth = max(4, sample.size().width)
        lineHeight = max(12, ceil(sample.size().height))
        let secondarySample = NSAttributedString(string: "0", attributes: [.font: secondaryFont])
        secondaryLineHeight = max(10, ceil(secondarySample.size().height))
    }

    func color(for state: PyTTYProgramState) -> NSColor {
        switch state {
        case PYTTY_PROGRAM_STATE_BLOCKED: blocked
        case PYTTY_PROGRAM_STATE_ERROR: error
        case PYTTY_PROGRAM_STATE_DONE: done
        case PYTTY_PROGRAM_STATE_WORKING: working
        case PYTTY_PROGRAM_STATE_IDLE: idle
        case PYTTY_PROGRAM_STATE_UNKNOWN: unknown
        default: dim
        }
    }

    func agentIconColor(for icon: PyTTYAgentIcon) -> NSColor {
        agentIconColors[icon.rawValue] ?? foreground
    }

    /// Foreground alpha (~55%) for the ` · <program>` suffix on the first line of an agent
    /// row (matches `SUFFIX_ALPHA` on Linux): inherits normal or selected text colour.
    static let suffixAlpha: CGFloat = 0.55
    /// Font scale for priority metadata and right-aligned program labels (matches `0.92em` on Linux).
    static let secondaryFontScale: CGFloat = 0.92
    /// Foreground alpha (20%) for 1 pt structural dividers (Spaces/Agents, Sidebar/Terminal,
    /// split panes): visible against both dark and light themes regardless of system appearance.
    static let dividerAlpha: CGFloat = 0.20
    /// Foreground alpha (14%) for the 1 pt tier divider between attention and non-attention rows
    /// in priority order (matches `color-mix(in srgb, currentColor 14%, transparent)` on Linux).
    static let tierDividerAlpha: CGFloat = 0.14

    private static func isDarkColor(_ rgb: UInt32) -> Bool {
        let (r, g, b) = (Double((rgb >> 16) & 0xff), Double((rgb >> 8) & 0xff), Double(rgb & 0xff))
        return 0.299 * r + 0.587 * g + 0.114 * b < 128
    }

    private static func blend(_ base: UInt32, toward target: UInt32, fraction t: CGFloat, alpha: CGFloat) -> NSColor {
        let r0 = CGFloat((base >> 16) & 0xff) / 255
        let g0 = CGFloat((base >> 8) & 0xff) / 255
        let b0 = CGFloat(base & 0xff) / 255
        let r1 = CGFloat((target >> 16) & 0xff) / 255
        let g1 = CGFloat((target >> 8) & 0xff) / 255
        let b1 = CGFloat(target & 0xff) / 255
        return NSColor(srgbRed: r0 + (r1 - r0) * t,
                       green: g0 + (g1 - g0) * t,
                       blue: b0 + (b1 - b0) * t,
                       alpha: alpha)
    }

    private static func color(_ rgb: UInt32, alpha: CGFloat = 1) -> NSColor {
        NSColor(srgbRed: CGFloat((rgb >> 16) & 0xff) / 255,
                green: CGFloat((rgb >> 8) & 0xff) / 255,
                blue: CGFloat(rgb & 0xff) / 255,
                alpha: alpha)
    }

    @MainActor
    private static func registerFontFiles(_ paths: [String]) {
        for path in paths where registeredFontFiles.insert(path).inserted {
            let url = URL(fileURLWithPath: path) as CFURL
            CTFontManagerRegisterFontsForURL(url, .process, nil)
        }
    }

    /// Resolves `family` (if set), then `SF Mono`, then `Menlo` (`pytty_text::DEFAULT_FAMILIES`),
    /// then the platform monospace system font.
    private static func resolveFont(family: String?, size: CGFloat, bold: Bool) -> NSFont {
        let candidates = ([family].compactMap(\.self).filter { !$0.isEmpty }) + ["SF Mono", "Menlo"]
        for name in candidates {
            if let resolved = font(named: name, size: size, bold: bold) {
                return resolved
            }
        }
        return .monospacedSystemFont(ofSize: size, weight: bold ? .bold : .regular)
    }

    private static func font(named family: String, size: CGFloat, bold: Bool) -> NSFont? {
        let base = NSFontDescriptor(fontAttributes: [.family: family])
        if bold {
            let boldDesc = base.withSymbolicTraits(.bold)
            if let f = NSFont(descriptor: boldDesc, size: size),
               f.familyName?.caseInsensitiveCompare(family) == .orderedSame {
                return f
            }
        }
        if let regular = NSFont(descriptor: base, size: size),
           regular.familyName?.caseInsensitiveCompare(family) == .orderedSame {
            return bold ? NSFontManager.shared.convert(regular, toHaveTrait: .boldFontMask) : regular
        }
        // Try PostScript / direct name match (some bundled font files expose a style name).
        if let direct = NSFont(name: family, size: size) {
            return bold ? NSFontManager.shared.convert(direct, toHaveTrait: .boldFontMask) : direct
        }
        return nil
    }
}
