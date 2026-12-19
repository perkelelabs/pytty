import Testing
@testable import PyTTYModel

@Test func extentReadsAndWritesTheLiteralsOfPercentOrCount() {
    #expect(Extent(literal: "\"40%\"") == Extent(number: 40, isPercent: true))
    #expect(Extent(literal: "30") == Extent(number: 30, isPercent: false))
    #expect(Extent(literal: "") == nil)
    #expect(Extent(literal: "\"40\"") == nil)
    #expect(Extent(number: 40, isPercent: true).literal == "\"40%\"")
    #expect(Extent(number: 30, isPercent: false).literal == "30")
    // The limits of the schema: 10 to 100 %, 1 to 1000 rows or columns.
    #expect(Extent(number: 5, isPercent: true).literal == "\"10%\"")
    #expect(Extent(number: 500, isPercent: true).literal == "\"100%\"")
    #expect(Extent(number: 0, isPercent: false).literal == "1")
    #expect(Extent(number: 5000, isPercent: false).literal == "1000")
}
