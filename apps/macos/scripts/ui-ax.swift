// Reads and presses the controls of the Kukka Settings window through the accessibility API, for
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
// The window is the one with a toolbar; a sheet on it is searched instead when there is one.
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

let fetched = [kAXRoleAttribute, kAXValueAttribute, kAXPlaceholderValueAttribute, kAXEnabledAttribute, kAXChildrenAttribute]

/// The descendants of `root` in the order of System Events' `entire contents`: depth first,
/// each element before its children.
func tree(_ root: AXUIElement) -> [Node] {
    var out: [Node] = []
    func walk(_ element: AXUIElement) {
        var values: CFArray?
        guard AXUIElementCopyMultipleAttributeValues(element, fetched as CFArray, [], &values) == .success,
              let list = values as? [AnyObject], list.count == fetched.count else { return }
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

/// The Settings window (the one with a toolbar), or the sheet on it.
func root() -> AXUIElement? {
    guard let app = NSWorkspace.shared.runningApplications.first(where: { $0.localizedName == "Kukka" }) else { return nil }
    let windows = (attribute(AXUIElementCreateApplication(app.processIdentifier), kAXWindowsAttribute) as? [AXUIElement]) ?? []
    guard let window = windows.first(where: { children($0).contains { role($0) == "AXToolbar" } }) else { return nil }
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

let argv = CommandLine.arguments.dropFirst().map { $0 }
guard let verb = argv.first else { fail("usage: ui-ax dump | press|toggle|items <index> | type|set|pick <index> <text>") }
guard AXIsProcessTrusted() else { fail("not trusted for accessibility (System Settings > Privacy & Security > Accessibility)") }
guard let (page, nodes) = settled(timeout: 10) else { fail("no Settings window, or it never held still") }
if verb == "dump" {
    print(dump(nodes), terminator: "")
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
