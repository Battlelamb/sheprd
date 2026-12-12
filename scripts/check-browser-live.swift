// macOS only. Exercise the shipping isolated-world script against synthetic
// HTML in a never-ordered, nonactivating panel. No user web views or network.
import AppKit
import WebKit

// Verify that WebKit still delivers page dialogs with no parent window.
// Keep all answers in this fixture and never present a system dialog.
@MainActor private final class DialogFixture: NSObject, WKUIDelegate {
    var seen: [String] = []
    func webView(_ webView: WKWebView, runJavaScriptAlertPanelWithMessage message: String,
                 initiatedByFrame frame: WKFrameInfo, completionHandler: @escaping () -> Void) {
        precondition(frame.isMainFrame)
        seen.append(message)
        completionHandler()
    }
    func webView(_ webView: WKWebView, runJavaScriptConfirmPanelWithMessage message: String,
                 initiatedByFrame frame: WKFrameInfo, completionHandler: @escaping (Bool) -> Void) {
        precondition(frame.isMainFrame)
        seen.append(message)
        completionHandler(true)
    }
    func webView(_ webView: WKWebView, runJavaScriptTextInputPanelWithPrompt prompt: String,
                 defaultText: String?, initiatedByFrame frame: WKFrameInfo,
                 completionHandler: @escaping (String?) -> Void) {
        precondition(frame.isMainFrame)
        seen.append(prompt)
        completionHandler("Sample")
    }
}

@MainActor private func check() async throws {
    let app = NSApplication.shared
    app.setActivationPolicy(.prohibited)
    let size = NSRect(x: 0, y: 0, width: 540, height: 320)
    let panel = NSPanel(contentRect: size, styleMask: [.nonactivatingPanel, .borderless], backing: .buffered, defer: false)
    let other = NSTextView(frame: size)
    panel.contentView?.addSubview(other)
    panel.makeFirstResponder(other)
    let config = WKWebViewConfiguration()
    config.websiteDataStore = .nonPersistent()
    let tab = WKWebView(frame: size, configuration: config)
    panel.contentView?.addSubview(tab)
    tab.isHidden = true
    tab.setFrameOrigin(NSPoint(x: -100000, y: -100000))
    tab.loadHTMLString("""
        <body style="background:#00ff00;height:3000px;margin:0">
        <button style="width:100px;height:50px" onclick="document.body.style.background='#ff0000'">Change</button>
        <input style="width:100px;height:50px" type="text">
        </body>
        """, baseURL: URL(string: "https://example.invalid/"))
    for _ in 0..<80 {
        if !tab.isLoading { break }
        try await Task.sleep(for: .milliseconds(50))
    }
    let code = try String(contentsOfFile: "crates/sheprd-gpui/src/browser/live/input.js", encoding: .utf8)
    let world: WKContentWorld
    #if compiler(>=6.4)
    if #available(macOS 27, *) {
        let settings = WKContentWorld.Configuration()
        settings.allowAccessingClosedShadowRoots = true
        world = WKContentWorld(configuration: settings)
    } else {
        world = WKContentWorld.world(name: "Sheprd.LiveBrowser")
    }
    #else
    world = WKContentWorld.world(name: "Sheprd.LiveBrowser")
    #endif
    func read(_ js: String, in context: WKContentWorld? = nil) async throws -> String {
        try await withCheckedThrowingContinuation { continuation in
            tab.evaluateJavaScript(js, in: nil, in: context ?? world) { result in
                continuation.resume(with: result.map { String(describing: $0 ?? "") })
            }
        }
    }
    func verify(_ action: String, _ expected: String = "ok", frame: String = "1") async throws {
        let result = try await read("""
            \(code)({origin:"https://example.invalid", frame:"\(frame)", action:\(action)})
            """)
        precondition(result == expected, "\(action) returned \(result)")
        precondition(panel.firstResponder === other && !app.isActive)
    }
    func snapshot(red: Bool) async throws {
        let conf = WKSnapshotConfiguration()
        conf.afterScreenUpdates = false
        let image = try await tab.takeSnapshot(configuration: conf)
        let data = NSBitmapImageRep(data: image.tiffRepresentation!)!
        let color = data.colorAt(x: data.pixelsWide / 2, y: data.pixelsHigh / 2)!.usingColorSpace(.sRGB)!
        precondition(red ? color.redComponent > 0.9 : color.greenComponent > 0.9)
        precondition(panel.firstResponder === other && !app.isActive)
    }
    let stamp = "{kind:'stamp'}"
    try await verify(stamp)
    try await snapshot(red: false)
    try await verify("{kind:'check'}")
    tab.removeFromSuperview()
    try await verify("{kind:'tap',x:500,y:700}", "stale", frame: "2")
    try await verify("{kind:'tap',x:500,y:700}")
    try await verify("{kind:'tap',x:500,y:700}", "stale")
    try await snapshot(red: true)
    let dialogs = DialogFixture()
    tab.uiDelegate = dialogs
    let response = try await read("alert('Changed'); confirm('Keep?') && prompt('Name')")
    precondition(response == "Sample" && dialogs.seen == ["Changed", "Keep?", "Name"])
    tab.uiDelegate = nil
    try await verify(stamp)
    try await verify("{kind:'tap',grant:7,x:2500,y:700}")
    try await verify(stamp)
    try await verify("{kind:'insert',grant:8,text:'wrong handover'}", "stale")
    try await verify(stamp)
    try await verify("{kind:'insert',grant:7,text:'Hello 🌊'}")
    let typed = try await read("document.querySelector('input').value")
    precondition(typed == "Hello 🌊")
    try await verify(stamp)
    try await verify("{kind:'scroll',dy:180}")
    let scroll = try await read("String(scrollY)")
    precondition(scroll == "180")
    try await verify(stamp)
    try await verify("{kind:'navigate',url:'https://other.invalid/'}", "unsupported")
    try await verify(stamp)
    _ = try await read("document.body.append(document.createElement('p'))")
    try await verify("{kind:'check'}", "stale")
    try await verify("{kind:'tap',x:500,y:700}", "stale")
    _ = try await read("""
        const link = document.createElement('a');
        link.href = 'mailto:test@example.invalid';
        link.style = 'position:fixed;inset:0;z-index:1';
        link.onclick = event => { event.preventDefault(); };
        document.body.append(link)
        """)
    try await verify(stamp)
    try await verify("{kind:'tap',x:500,y:700}", "unsupported")
    _ = try await read("""
        link.remove();
        const scroller = document.createElement('div');
        scroller.style = 'position:fixed;inset:0;height:60px;overflow:auto';
        scroller.innerHTML = '<button style="height:100px">First</button><div style="height:200px"></div>';
        document.body.append(scroller);
        """)
    try await verify(stamp)
    _ = try await read("scroller.scrollTop = 40")
    try await verify("{kind:'tap',x:500,y:700}", "stale")
    _ = try await read("""
        const style = document.createElement('style');
        document.head.append(style);
        """)
    try await verify(stamp)
    // CSSOM edits do not generate a mutation record.
    _ = try await read("style.sheet.insertRule('button { transform: translateX(120px) }')")
    try await verify("{kind:'tap',x:500,y:700}", "stale")
    _ = try await read("scroller.remove(); style.remove()")
    // A page or another client script cannot replace our guard's APIs.
    for context in [WKContentWorld.page, .defaultClient] {
        _ = try await read("""
            document.querySelector = () => null;
            Element.prototype.matches = () => false;
            window.MutationObserver = class { observe() {} disconnect() {} };
            void 0
            """, in: context)
    }
    _ = try await read("""
        const host = document.createElement('div');
        document.body.append(host);
        const child = document.createElement('span');
        host.attachShadow({mode:'open'}).append(child);
        const nested = child.attachShadow({mode:'open'});
        """)
    try await verify(stamp)
    _ = try await read("nested.innerHTML = '<button>Changed</button>'")
    try await verify("{kind:'check'}", "stale")
    for field in ["type=password", "type=file", "autocomplete=cc-number", "autocomplete=one-time-code"] {
        _ = try await read("nested.innerHTML = '<input \(field)>'; nested.firstChild.focus()")
        try await verify(stamp, "private")
    }
    _ = try await read("nested.innerHTML = ''")
    try await verify(stamp)
    _ = try await read("nested.innerHTML = '<iframe></iframe>'")
    try await verify("{kind:'check'}", "private")
    if world.name == nil {
        _ = try await read("""
            const closed = document.createElement('div');
            document.body.append(closed);
            closed.attachShadow({mode:'closed'}).innerHTML = '<input type=password>';
            """, in: .page)
        try await verify(stamp, "private")
        _ = try await read("closed.remove()", in: .page)
    }
    _ = try await read("host.remove(); document.querySelector('input').type='password'")
    try await verify(stamp, "private")
    panel.contentView?.addSubview(tab)
    try await Task.sleep(for: .milliseconds(100))
    try await snapshot(red: true)
    print("Passed hidden capture, page dialogs, input, stale and private guards, reattachment and keyboard focus")
}

Task { @MainActor in
    do { try await check(); exit(0) } catch { print(error); exit(1) }
}
RunLoop.main.run(until: Date(timeIntervalSinceNow: 8))
exit(2)
