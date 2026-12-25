import UIKit
import XCTest

final class PageTests: Driver {
    func testPaste() {
        open()
        shot("start")
        UIPasteboard.general.string = "echo from-the-key"
        button("Paste").tap(); shot("paste-bubble"); allowPaste(); sleep(1); shot("paste-key")
        button("Enter").tap()
        UIPasteboard.general.string = "echo one\necho two\n"
        sleep(1); button("Paste").tap(); allowPaste(); sleep(1); shot("paste-lines")
        button("Control C").tap()
        // A program that does not know a paste gets the question of the page first.
        submit("cat")
        button("Paste").tap(); allowPaste(); sleep(1); shot("paste-lines-question")
        page.buttons.matching(identifier: "Paste").allElementsBoundByIndex.last?.tap(); sleep(1); shot("paste-lines-sure")
        button("Control C").tap()
        UIPasteboard.general.url = URL(string: "https://example.com/a?b=c")
        sleep(1); button("Paste").tap(); allowPaste(); sleep(1); shot("paste-link")
        button("Control C").tap()
        let size = CGSize(width: 300, height: 200)
        UIPasteboard.general.image = UIGraphicsImageRenderer(size: size).image { context in
            UIColor.red.setFill()
            context.fill(CGRect(origin: .zero, size: size))
        }
        sleep(1); button("Paste").tap(); allowPaste(); sleep(4); shot("paste-image")
        button("Control C").tap()
        focus(); field.press(forDuration: 1.2); sleep(1); shot("field-menu")
        if app.menuItems["Paste"].firstMatch.exists { app.menuItems["Paste"].firstMatch.tap(); sleep(4); shot("field-image") }
        button("Control C").tap()
        UIPasteboard.general.string = "echo by-long-press"
        sleep(1); at(0.6, 0.35).press(forDuration: 0.9); sleep(1); shot("long-press")
        button("Paste").tap(); allowPaste(); sleep(1); shot("long-press-paste")
        button("Control C").tap()
        sleep(1); button("Paste").tap(); sleep(1); at(0.5, 0.5).tap(); sleep(1); shot("paste-refused")
    }

    func testBackspace() {
        open()
        UIPasteboard.general.string = "echo " + String(repeating: "word ", count: 40)
        button("Paste").tap(); allowPaste(); sleep(1); shot("long-line")
        focus(); shot("keyboard")
        delete.tap(); delete.tap(); sleep(1); shot("backspace-twice")
        for i in 1...3 { delete.press(forDuration: 1.5); sleep(1); shot("backspace-held-short-\(i)") }
        delete.press(forDuration: 6); sleep(1); shot("backspace-held")
        button("Control C").tap()
        app.typeText("Hyvää yötä, åäö and more words here"); sleep(1); shot("draft")
        delete.press(forDuration: 2.5); sleep(1); shot("draft-backspace")
        delete.press(forDuration: 5); sleep(1); shot("draft-gone")
        button("Paste").tap(); allowPaste(); sleep(1)
        button("Backspace").press(forDuration: 3); sleep(1); shot("key-row-backspace")
        button("Control C").tap()
        submit("echo ääkköset"); shot("submitted")
    }
}
