// Reads and presses the controls of the PyTTY Settings window through the accessibility API, for
// the checks in the VM (docs/macos.md, "GUI runs in the VM"): SwiftUI controls are not
// NSControls, so the debug steps of the app cannot reach them, and a SwiftUI button has no name
// in the accessibility tree, so a control is chosen by its place among the controls of its role,
// counted from 0 in the order of the window. AXPress and AXConfirm do not take the keyboard focus.
//   ui-ax dump                     one line for each control: role | index | value | placeholder | enabled
//                                  (and "text | <value>" for each static text)
//   ui-ax press <button index>     AXPress
//   ui-ax type <field index> <text>    set a text field and confirm it (Return)
//   ui-ax set <field index> <text>     set a text field without confirming it
//   ui-ax items <popup index>      the items of a pop-up button, separated by commas
//   ui-ax pick <popup index> <item>    choose an item of a pop-up button
//   ui-ax toggle <switch index>    AXPress of a switch
//   ui-ax labels <window title>    another window, by its title (the Insert Path list): role |
//                                  label for each element that has a label, as VoiceOver names
//                                  it (AXDescription, else AXTitle), depth first, the window first
//   ui-ax click <window title> <label> [2]   a click (2: a double click) of the mouse through the
//                                  window server, in the middle of the first element with that
//                                  label in that window (a keyboard run: smoke runs' windows
//                                  ignore the mouse); only in a virtual machine
//   ui-ax drag <window title> <label> <window title> <label>   a drag of the mouse through the
//                                  window server from the middle of the first element to the
//                                  middle of the second (a native tab to another window's tab
//                                  bar; a window is never the element), out of the first
//                                  one's bar first; only in a virtual machine
//   ui-ax axpress <window title> <label>   AXPress of that element (as VoiceOver's VO-Space)
//   ui-ax keys <chord>...          each key pressed and released through the window server
//                                  (k, return, ctrl+f, shift+n): an input method gets them as
//                                  from a keyboard, which it does not for the app's own key
//                                  events (a keyboard run); only in a virtual machine
//   ui-ax pages                    one line for each page the window navigates to (a sidebar row
//                                  or a toolbar item): page | name | reachable, or
//                                  page | name | hidden | why. Reachable: the item has an
//                                  element (a toolbar item in the overflow menu has none) and
//                                  lies inside the window and the visible part of its scroll
//                                  view. (No hit test: smoke runs' windows ignore the mouse, so
//                                  one lands on the menu bar or the desktop.)
// The window is the Settings window (AX identifier "pytty-settings"; else the one with a
// toolbar); a sheet on it is searched instead when there is one. The controls are counted
// without the sidebar (AX identifier "settings-sidebar") and its search field
// ("settings-search"), so they do not move the indexes.
// Every run first waits (10 s max) for that window and for its tree to hold still. An action
// returns once the window showed its effect: the tree changed and held still again (the
// Settings write the config file while they handle the action, so it is written by then).
// One tree fetch asks each element for all its attributes at once
// (AXUIElementCopyMultipleAttributeValues), so a dump of a whole page takes milliseconds,
// where System Events took seconds. vm.sh builds it on the host (swiftc), like vm-display.
import AppKit
import ApplicationServices

func fail(_ message: String) -> Never {
    FileHandle.standardError.write(Data("ui-ax: \(message)\n".utf8))
    exit(1)
}

/// The value of an attribute as text, the way AppleScript's `as text` wrote it ("" for none).
func text(_ value: AnyObject?) -> String {
    guard let value else { return "" }
    if CFGetTypeID(value) == AXValueGetTypeID() { return "" } // an error or a geometry value
    if let s = value as? String { return s }
    if CFGetTypeID(value) == CFBooleanGetTypeID() { return (value as! Bool) ? "true" : "false" }
    if let n = value as? NSNumber {
        return CFNumberIsFloatType(n) ? "\(n.doubleValue)" : "\(n.intValue)"
    }
    return ""
}

func attribute(_ element: AXUIElement, _ name: String) -> AnyObject? {
    var value: AnyObject?
    guard AXUIElementCopyAttributeValue(element, name as CFString, &value) == .success else { return nil }
    return value
}

func children(_ element: AXUIElement) -> [AXUIElement] {
    (attribute(element, kAXChildrenAttribute) as? [AXUIElement]) ?? []
}

func role(_ element: AXUIElement) -> String { text(attribute(element, kAXRoleAttribute)) }

struct Node {
    let element: AXUIElement
    let role: String
    let value: String
    let placeholder: String
    let enabled: String
}

let fetched = [kAXRoleAttribute, kAXValueAttribute, kAXPlaceholderValueAttribute, kAXEnabledAttribute, kAXChildrenAttribute,
               kAXIdentifierAttribute]
/// The page list of the Settings window and its search field, which no check counts controls in.
let sidebarID = "settings-sidebar"
let skipped = [sidebarID, "settings-search"]
let settingsID = "pytty-settings"

/// The descendants of `root` in the order of System Events' `entire contents`: depth first,
/// each element before its children.
func tree(_ root: AXUIElement) -> [Node] {
    var out: [Node] = []
    func walk(_ element: AXUIElement) {
        var values: CFArray?
        guard AXUIElementCopyMultipleAttributeValues(element, fetched as CFArray, [], &values) == .success,
              let list = values as? [AnyObject], list.count == fetched.count, !skipped.contains(text(list[5])) else { return }
        out.append(Node(element: element, role: text(list[0]), value: text(list[1]), placeholder: text(list[2]),
                        enabled: text(list[3])))
        for child in (list[4] as? [AXUIElement]) ?? [] { walk(child) }
    }
    for child in children(root) { walk(child) }
    return out
}

let counted = ["AXButton", "AXTextField", "AXPopUpButton", "AXCheckBox"]

/// Each control with its index among the controls of its role, and the static texts.
func indexed(_ nodes: [Node]) -> [(node: Node, index: Int)] {
    var next: [String: Int] = [:]
    return nodes.compactMap { node in
        if node.role == "AXStaticText" { return (node, -1) }
        guard counted.contains(node.role) else { return nil }
        defer { next[node.role, default: 0] += 1 }
        return (node, next[node.role, default: 0])
    }
}

func dump(_ nodes: [Node]) -> String {
    indexed(nodes).map { node, index in
        index < 0 ? "text | \(node.value)\n"
            : "\(node.role) | \(index) | \(node.value) | \(node.placeholder) | enabled \(node.enabled)\n"
    }.joined()
}

func application() -> AXUIElement? {
    NSWorkspace.shared.runningApplications.first { $0.localizedName == "PyTTY" }
        .map { AXUIElementCreateApplication($0.processIdentifier) }
}

/// The Settings window: by its identifier, else (older builds) the one with a toolbar.
func settingsWindow() -> AXUIElement? {
    guard let app = application() else { return nil }
    let windows = (attribute(app, kAXWindowsAttribute) as? [AXUIElement]) ?? []
    return windows.first { text(attribute($0, kAXIdentifierAttribute)) == settingsID }
        ?? windows.first { children($0).contains { role($0) == "AXToolbar" } }
}

/// The Settings window, or the sheet on it.
func root() -> AXUIElement? {
    guard let window = settingsWindow() else { return nil }
    return children(window).first { role($0) == "AXSheet" } ?? window
}

func pause(_ seconds: Double) { Thread.sleep(forTimeInterval: seconds) }

/// The page's dump once it held still for three fetches in a row (50 ms apart) and, with
/// `changedFrom`, differs from that dump; nil when that did not happen within `timeout` seconds.
func settled(changedFrom before: String? = nil, timeout: Double) -> (AXUIElement, [Node])? {
    let limit = Date().addingTimeInterval(timeout)
    var last: String?
    var same = 0
    while Date() < limit {
        if let root = root() {
            let nodes = tree(root)
            let now = dump(nodes)
            same = now == last ? same + 1 : 0
            last = now
            if !nodes.isEmpty, now != before, same >= 2 { return (root, nodes) }
        }
        pause(0.05)
    }
    return nil
}

func frame(_ element: AXUIElement) -> CGRect? {
    guard let p = attribute(element, kAXPositionAttribute), let s = attribute(element, kAXSizeAttribute) else { return nil }
    var origin = CGPoint.zero, size = CGSize.zero
    guard AXValueGetValue(p as! AXValue, .cgPoint, &origin), AXValueGetValue(s as! AXValue, .cgSize, &size) else { return nil }
    return CGRect(origin: origin, size: size)
}

/// The name of a navigation item: its first static text (a sidebar row), else its title or
/// description (a toolbar item).
func name(_ element: AXUIElement) -> String {
    func label(_ element: AXUIElement) -> String? {
        if role(element) == "AXStaticText" { return text(attribute(element, kAXValueAttribute)) }
        return children(element).lazy.compactMap(label).first
    }
    if let value = label(element) { return value }
    return [kAXTitleAttribute, kAXDescriptionAttribute].lazy.map { text(attribute(element, $0)) }.first { !$0.isEmpty } ?? ""
}

/// Each page the Settings window navigates to: the rows of its sidebar, or the items of its
/// toolbar (older builds; an item in the overflow menu has no element there).
func pages() -> String {
    guard let window = settingsWindow(), let bounds = frame(window) else { fail("no Settings window") }
    var out = ""
    func visit(_ element: AXUIElement, clip: CGRect, inNav: Bool) {
        let r = role(element)
        var clip = clip
        if r == "AXScrollView", let f = frame(element) { clip = clip.intersection(f) }
        let nav = inNav || r == "AXToolbar" || text(attribute(element, kAXIdentifierAttribute)) == sidebarID
        let item = nav && (r == "AXRow" || (r != "AXToolbar" && ["AXButton", "AXRadioButton", "AXCheckBox"].contains(r)))
        if item {
            let label = name(element)
            let f = frame(element) ?? .null
            let why = f.isEmpty ? "no frame" : !clip.contains(f) ? "at \(f), outside \(clip)" : nil
            out += "page | \(label) | " + (why.map { "hidden | \($0)" } ?? "reachable") + "\n"
            return
        }
        for child in children(element) { visit(child, clip: clip, inNav: nav) }
    }
    visit(window, clip: bounds, inNav: false)
    return out
}

let argv = CommandLine.arguments.dropFirst().map { $0 }
guard let verb = argv.first else {
    fail("usage: ui-ax dump | pages | press|toggle|items <index> | type|set|pick <index> <text> | labels <window> | click <window> <label> [2] | drag <window> <label> <window> <label> | axpress <window> <label> | keys <chord>...")
}
/// Events of the mouse or the keyboard of the machine: only in a VM.
func requireVM(_ what: String) {
    var present: Int32 = 0
    var size = MemoryLayout<Int32>.size
    guard sysctlbyname("kern.hv_vmm_present", &present, &size, nil, 0) == 0, present == 1 else {
        fail("\(what): only in a virtual machine (kern.hv_vmm_present)")
    }
}
guard AXIsProcessTrusted() else { fail("not trusted for accessibility (System Settings > Privacy & Security > Accessibility)") }

/// The elements of a window (with the window) that have a label: role | label lines, once they
/// held still for three fetches in a row (SwiftUI makes its tree when asked first), 30 s max:
/// a runner of the CI is slow.
func labels(ofWindow title: String) -> [(element: AXUIElement, line: String)] {
    func walk(_ element: AXUIElement) -> [(element: AXUIElement, line: String)] {
        let label = [kAXDescriptionAttribute, kAXTitleAttribute].lazy.map { text(attribute(element, $0)) }.first { !$0.isEmpty }
        return (label.map { [(element, "\(role(element)) | \($0)")] } ?? []) + children(element).flatMap(walk)
    }
    let limit = Date().addingTimeInterval(30)
    var last: [String] = []
    var same = 0
    while Date() < limit {
        let windows = application().flatMap { attribute($0, kAXWindowsAttribute) as? [AXUIElement] } ?? []
        let now = windows.first { text(attribute($0, kAXTitleAttribute)) == title }.map(walk) ?? []
        same = now.map(\.line) == last ? same + 1 : 0
        last = now.map(\.line)
        if now.count > 1, same >= 2 { return now }
        pause(0.05)
    }
    fail("no window \(title), or it never held still")
}
if verb == "labels", argv.count == 2 {
    print(labels(ofWindow: argv[1]).map { $0.line + "\n" }.joined(), terminator: "")
    exit(0)
}
/// The first element of a window with that name.
func named(_ name: String, inWindow title: String) -> AXUIElement {
    guard let element = labels(ofWindow: title).first(where: { $0.line.hasSuffix(" | \(name)") })?.element else {
        fail("no element \(name) in \(title)")
    }
    return element
}
if verb == "axpress", argv.count == 3 {
    let error = AXUIElementPerformAction(named(argv[2], inWindow: argv[1]), kAXPressAction as CFString)
    guard error == .success else { fail("AXPress failed (\(error.rawValue))") }
    print("ok")
    exit(0)
}
if verb == "click", argv.count >= 3 {
    requireVM("click moves the mouse")
    guard let box = frame(named(argv[2], inWindow: argv[1])) else { fail("\(argv[2]) in \(argv[1]) has no frame") }
    let at = CGPoint(x: box.midX, y: box.midY)
    CGEvent(mouseEventSource: nil, mouseType: .mouseMoved, mouseCursorPosition: at, mouseButton: .left)?.post(tap: .cghidEventTap)
    for count in 1...(argv.count > 3 ? 2 : 1) {
        for type in [CGEventType.leftMouseDown, .leftMouseUp] {
            let event = CGEvent(mouseEventSource: nil, mouseType: type, mouseCursorPosition: at, mouseButton: .left)
            event?.setIntegerValueField(.mouseEventClickState, value: Int64(count))
            event?.post(tap: .cghidEventTap)
            pause(0.03)
        }
    }
    print("ok")
    exit(0)
}
if verb == "drag", argv.count == 5 {
    requireVM("drag moves the mouse")
    func middle(_ title: String, _ label: String) -> CGPoint {
        guard let element = labels(ofWindow: title).first(where: {
            $0.line.hasSuffix(" | \(label)") && !$0.line.hasPrefix("AXWindow ")
        })?.element, let box = frame(element) else { fail("no element \(label) in \(title)") }
        return CGPoint(x: box.midX, y: box.midY)
    }
    let from = middle(argv[1], argv[2]), to = middle(argv[3], argv[4])
    func post(_ type: CGEventType, _ at: CGPoint) {
        CGEvent(mouseEventSource: nil, mouseType: type, mouseCursorPosition: at, mouseButton: .left)?.post(tap: .cghidEventTap)
    }
    post(.mouseMoved, from)
    pause(0.1)
    post(.leftMouseDown, from)
    pause(0.3)
    // Down out of the tab bar, across and up into the other one: a tab that stays in its bar
    // is only moved along it. Small steps, as a hand moves.
    var at = from
    for corner in [CGPoint(x: from.x, y: from.y + 80), CGPoint(x: to.x, y: to.y + 80), to] {
        let start = at
        for step in 1...20 {
            let f = CGFloat(step) / 20
            at = CGPoint(x: start.x + (corner.x - start.x) * f, y: start.y + (corner.y - start.y) * f)
            post(.leftMouseDragged, at)
            pause(0.02)
        }
    }
    pause(0.8) // the other bar makes room for the tab
    post(.leftMouseUp, to)
    print("ok")
    exit(0)
}
if verb == "keys", argv.count >= 2 {
    requireVM("keys types on the keyboard")
    // The keys of the US layout (the virtual key codes of Carbon's kVK_ANSI_*).
    let codes: [String: CGKeyCode] = [
        "a": 0, "s": 1, "d": 2, "f": 3, "h": 4, "g": 5, "z": 6, "x": 7, "c": 8, "v": 9, "b": 11, "q": 12,
        "w": 13, "e": 14, "r": 15, "y": 16, "t": 17, "1": 18, "2": 19, "3": 20, "4": 21, "6": 22, "5": 23,
        "9": 25, "7": 26, "minus": 27, "8": 28, "0": 29, "o": 31, "u": 32, "i": 34, "p": 35, "return": 36,
        "l": 37, "j": 38, "k": 40, "n": 45, "m": 46, "tab": 48, "space": 49, "escape": 53,
    ]
    let mods: [String: CGEventFlags] = ["ctrl": .maskControl, "alt": .maskAlternate, "shift": .maskShift,
                                        "cmd": .maskCommand]
    for chord in argv.dropFirst() {
        let parts = chord.split(separator: "+").map(String.init)
        guard let key = parts.last, let code = codes[key] else { fail("no key \(chord)") }
        let flags = parts.dropLast().reduce(into: CGEventFlags()) { $0.insert(mods[$1] ?? []) }
        for down in [true, false] {
            let event = CGEvent(keyboardEventSource: nil, virtualKey: code, keyDown: down)
            event?.flags = flags
            event?.post(tap: .cghidEventTap)
            pause(0.05)
        }
    }
    print("ok")
    exit(0)
}
guard let (page, nodes) = settled(timeout: 30) else { fail("no Settings window, or it never held still") }
if verb == "dump" {
    print(dump(nodes), terminator: "")
    exit(0)
}
if verb == "pages" {
    print(pages(), terminator: "")
    exit(0)
}

let wanted = ["press": "AXButton", "toggle": "AXCheckBox", "type": "AXTextField", "set": "AXTextField",
              "items": "AXPopUpButton", "pick": "AXPopUpButton"]
guard let want = wanted[verb], argv.count >= 2, let index = Int(argv[1]) else { fail("bad arguments: \(argv)") }
guard let control = indexed(nodes).first(where: { $0.node.role == want && $0.index == index })?.node.element else {
    fail("no control \(verb) \(index)")
}
_ = page

func perform(_ element: AXUIElement, _ action: String) {
    let error = AXUIElementPerformAction(element, action as CFString)
    if error != .success { fail("\(action) failed (\(error.rawValue))") }
}

func setValue(_ element: AXUIElement, _ name: String, _ value: AnyObject) {
    let error = AXUIElementSetAttributeValue(element, name as CFString, value)
    if error != .success { fail("setting \(name) failed (\(error.rawValue))") }
}

/// The menu a pop-up button opened (3 s max).
func openMenu(_ popup: AXUIElement) -> AXUIElement {
    perform(popup, kAXPressAction)
    let limit = Date().addingTimeInterval(3)
    while Date() < limit {
        if let menu = children(popup).first(where: { role($0) == "AXMenu" }), !children(menu).isEmpty { return menu }
        pause(0.05)
    }
    fail("the pop-up button \(index) opened no menu")
}

func title(_ element: AXUIElement) -> String { text(attribute(element, kAXTitleAttribute)) }

let before = dump(nodes)
switch verb {
case "press", "toggle":
    perform(control, kAXPressAction)
case "type", "set":
    guard argv.count >= 3 else { fail("no text") }
    setValue(control, kAXFocusedAttribute, kCFBooleanTrue)
    setValue(control, kAXValueAttribute, argv[2] as CFString)
    if verb == "type" { perform(control, kAXConfirmAction) }
case "items":
    let menu = openMenu(control)
    print(children(menu).filter { role($0) == "AXMenuItem" }.map(title).joined(separator: ", "))
    _ = AXUIElementPerformAction(menu, kAXCancelAction as CFString)
    exit(0)
case "pick":
    guard argv.count >= 3 else { fail("no item") }
    let menu = openMenu(control)
    guard let item = children(menu).first(where: { role($0) == "AXMenuItem" && title($0) == argv[2] }) else {
        _ = AXUIElementPerformAction(menu, kAXCancelAction as CFString)
        fail("the pop-up button \(index) has no item \(argv[2])")
    }
    perform(item, kAXPressAction)
default:
    fail("unknown verb \(verb)")
}
// The effect on screen. An action that shows nothing (none of the checks has one) is waited
// for 2 s, then the run goes on with a note.
if settled(changedFrom: before, timeout: 2) == nil {
    FileHandle.standardError.write(Data("ui-ax: \(argv.joined(separator: " ")): the window showed no change\n".utf8))
}
print("ok")
