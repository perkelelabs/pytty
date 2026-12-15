import CoreGraphics
import Testing
@testable import KukkaModel

private let sampleMetrics = UpdateBannerLayout.Metrics(
    icon: CGSize(width: 18, height: 18),
    singleLineLabel: CGSize(width: 530, height: 17),
    decline: CGSize(width: 240, height: 18),
    dismiss: CGSize(width: 76, height: 22),
    relaunch: CGSize(width: 150, height: 22)
)

@Test func wideWindowUsesSingleRowUpdateBanner() {
    let layout = UpdateBannerLayout.compute(width: 1200, metrics: sampleMetrics) { _ in 17 }
    #expect(layout.rows == 1)
    #expect(layout.icon.minX == UpdateBannerLayout.padX)
    #expect(layout.relaunch.maxX == 1200 - UpdateBannerLayout.padX)
    #expect(layout.dismiss.maxX < layout.relaunch.minX)
    #expect(layout.decline.maxX < layout.dismiss.minX)
    #expect(layout.label.maxX <= layout.decline.minX)
    #expect(layout.separator == CGRect(x: 0, y: layout.height - 1, width: 1200, height: 1))
}

@Test func defaultWindowUsesTwoRowUpdateBanner() {
    let layout = UpdateBannerLayout.compute(width: 740, metrics: sampleMetrics) { width in
        width < 530 ? 34 : 17
    }
    #expect(layout.rows == 2)
    // Checkbox aligns with the text column on row 2; buttons sit at the trailing edge.
    #expect(layout.decline.minX == layout.label.minX)
    #expect(layout.decline.minY > layout.label.maxY)
    #expect(layout.relaunch.maxX == 740 - UpdateBannerLayout.padX)
    #expect(layout.dismiss.maxX < layout.relaunch.minX)
    #expect(layout.decline.maxX < layout.dismiss.minX)
}

@Test func narrowWindowStacksCheckboxAndButtons() {
    let layout = UpdateBannerLayout.compute(width: 420, metrics: sampleMetrics) { _ in 34 }
    #expect(layout.rows == 3)
    #expect(layout.decline.minX == UpdateBannerLayout.padX)
    #expect(layout.decline.minY > layout.label.maxY)
    #expect(layout.relaunch.minY > layout.decline.maxY)
    #expect(layout.relaunch.maxX == 420 - UpdateBannerLayout.padX)
    #expect(layout.dismiss.maxX < layout.relaunch.minX)
}
