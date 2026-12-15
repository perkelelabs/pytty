import CoreGraphics

/// Responsive layout of the full-width top update banner bar on macOS (`UpdateBanner`), in
/// top-down points. Single row on wide windows; wraps to two rows (text above, checkbox and
/// buttons below) on medium windows and three rows on very narrow windows so controls never
/// force the window wider than its minimum size.
public enum UpdateBannerLayout {
    /// Visual sizes (alignment rects, without AppKit bezel shadow insets) of the bar's items.
    public struct Metrics: Sendable {
        public var icon: CGSize
        public var singleLineLabel: CGSize
        public var decline: CGSize
        public var dismiss: CGSize
        public var relaunch: CGSize

        public init(
            icon: CGSize,
            singleLineLabel: CGSize,
            decline: CGSize,
            dismiss: CGSize,
            relaunch: CGSize
        ) {
            self.icon = icon
            self.singleLineLabel = singleLineLabel
            self.decline = decline
            self.dismiss = dismiss
            self.relaunch = relaunch
        }
    }

    /// Computed visual alignment rects (in top-down coordinates) and total bar height.
    public struct Result: Equatable, Sendable {
        public var height: CGFloat
        public var rows: Int
        public var icon: CGRect
        public var label: CGRect
        public var decline: CGRect
        public var dismiss: CGRect
        public var relaunch: CGRect
        public var separator: CGRect
    }

    public static let padX: CGFloat = 16
    public static let padY: CGFloat = 11
    public static let iconGap: CGFloat = 10
    public static let sectionGap: CGFloat = 16
    public static let rowGap: CGFloat = 10
    public static let declineGap: CGFloat = 14
    public static let buttonGap: CGFloat = 8
    public static let separatorHeight: CGFloat = 1

    public static func compute(
        width: CGFloat,
        metrics m: Metrics,
        wrappedLabelHeight: (CGFloat) -> CGFloat
    ) -> Result {
        let safeWidth = max(0, width)
        let innerWidth = max(0, safeWidth - 2 * padX)
        let buttonsWidth = m.dismiss.width + buttonGap + m.relaunch.width
        let controlsWidth = m.decline.width + declineGap + buttonsWidth
        let controlsHeight = max(m.decline.height, m.dismiss.height, m.relaunch.height)
        let buttonsHeight = max(m.dismiss.height, m.relaunch.height)
        let labelX = padX + m.icon.width + iconGap

        let singleRowNeeded = m.icon.width + iconGap + m.singleLineLabel.width + sectionGap + controlsWidth
        if singleRowNeeded <= innerWidth {
            let rowHeight = max(m.icon.height, m.singleLineLabel.height, controlsHeight)
            let midY = padY + rowHeight / 2
            let relaunchX = safeWidth - padX - m.relaunch.width
            let dismissX = relaunchX - buttonGap - m.dismiss.width
            let declineX = dismissX - declineGap - m.decline.width
            let labelWidth = max(0, declineX - sectionGap - labelX)
            let totalHeight = ceil(padY + rowHeight + padY + separatorHeight)
            return Result(
                height: totalHeight,
                rows: 1,
                icon: centered(x: padX, midY: midY, size: m.icon),
                label: centered(x: labelX, midY: midY, size: CGSize(width: labelWidth, height: m.singleLineLabel.height)),
                decline: centered(x: declineX, midY: midY, size: m.decline),
                dismiss: centered(x: dismissX, midY: midY, size: m.dismiss),
                relaunch: centered(x: relaunchX, midY: midY, size: m.relaunch),
                separator: CGRect(x: 0, y: totalHeight - separatorHeight, width: safeWidth, height: separatorHeight)
            )
        }

        // Row 1: icon + wrapped label across the full inner width.
        let labelWidth = max(1, safeWidth - padX - labelX)
        let labelHeight = max(m.singleLineLabel.height, ceil(wrappedLabelHeight(labelWidth)))
        let row1Height = max(m.icon.height, labelHeight)
        let iconRect: CGRect
        let labelRect: CGRect
        if labelHeight <= m.singleLineLabel.height + 1 {
            let midY1 = padY + row1Height / 2
            iconRect = centered(x: padX, midY: midY1, size: m.icon)
            labelRect = centered(x: labelX, midY: midY1, size: CGSize(width: labelWidth, height: labelHeight))
        } else {
            let firstLineMidY = padY + m.singleLineLabel.height / 2
            iconRect = CGRect(
                x: padX,
                y: max(padY, (firstLineMidY - m.icon.height / 2).rounded()),
                width: m.icon.width,
                height: m.icon.height
            )
            labelRect = CGRect(x: labelX, y: padY, width: labelWidth, height: labelHeight)
        }

        let row2Y = padY + row1Height + rowGap
        if controlsWidth <= innerWidth {
            let alignedWidth = innerWidth - m.icon.width - iconGap
            let declineX = controlsWidth <= alignedWidth ? labelX : padX
            let relaunchX = safeWidth - padX - m.relaunch.width
            let dismissX = relaunchX - buttonGap - m.dismiss.width
            let midY2 = row2Y + controlsHeight / 2
            let totalHeight = ceil(row2Y + controlsHeight + padY + separatorHeight)
            return Result(
                height: totalHeight,
                rows: 2,
                icon: iconRect,
                label: labelRect,
                decline: centered(x: declineX, midY: midY2, size: m.decline),
                dismiss: centered(x: dismissX, midY: midY2, size: m.dismiss),
                relaunch: centered(x: relaunchX, midY: midY2, size: m.relaunch),
                separator: CGRect(x: 0, y: totalHeight - separatorHeight, width: safeWidth, height: separatorHeight)
            )
        }

        // Row 2: checkbox; Row 3: Dismiss + Relaunch buttons.
        let declineRect = CGRect(
            x: padX,
            y: row2Y,
            width: min(m.decline.width, innerWidth),
            height: m.decline.height
        )
        let row3Y = row2Y + m.decline.height + rowGap
        let midY3 = row3Y + buttonsHeight / 2
        let dismissX: CGFloat
        let relaunchX: CGFloat
        if buttonsWidth <= innerWidth {
            relaunchX = safeWidth - padX - m.relaunch.width
            dismissX = relaunchX - buttonGap - m.dismiss.width
        } else {
            dismissX = padX
            relaunchX = dismissX + m.dismiss.width + buttonGap
        }
        let totalHeight = ceil(row3Y + buttonsHeight + padY + separatorHeight)
        return Result(
            height: totalHeight,
            rows: 3,
            icon: iconRect,
            label: labelRect,
            decline: declineRect,
            dismiss: centered(x: dismissX, midY: midY3, size: m.dismiss),
            relaunch: centered(x: relaunchX, midY: midY3, size: m.relaunch),
            separator: CGRect(x: 0, y: totalHeight - separatorHeight, width: safeWidth, height: separatorHeight)
        )
    }

    private static func centered(x: CGFloat, midY: CGFloat, size: CGSize) -> CGRect {
        CGRect(x: x.rounded(), y: (midY - size.height / 2).rounded(), width: size.width, height: size.height)
    }
}
