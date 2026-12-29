// Opens the real page in WebKit, as Tauri does, with fake.js in place of the engine,
// and runs tests.js in it. Shows nothing on screen and touches no audio.
import AppKit
import WebKit

let here = URL(fileURLWithPath: CommandLine.arguments[1], isDirectory: true)
let ui = here.appendingPathComponent("../../ui").standardizedFileURL
func text(_ name: String) -> String { try! String(contentsOf: here.appendingPathComponent(name), encoding: .utf8) }
func finish(_ message: String, _ code: Int32) -> Never { print(message); exit(code) }

final class Runner: NSObject, WKNavigationDelegate {
    func webView(_ view: WKWebView, didFinish _: WKNavigation!) {
        Task { @MainActor in
            do {
                let result = try await view.callAsyncJavaScript(text("tests.js"), contentWorld: .page) as? [String: Any]
                let failed = result?["failed"] as? [String] ?? ["no result"]
                let passed = result?["passed"] as? Int ?? 0
                if failed.isEmpty && passed > 0 { finish("window tests passed: \(passed)", 0) }
                finish("window tests failed:\n  " + failed.joined(separator: "\n  "), 1)
            } catch { finish("window tests could not run: \(error)", 1) }
        }
    }
    func webView(_: WKWebView, didFailProvisionalNavigation _: WKNavigation!, withError error: Error) { finish("\(error)", 1) }
}

let app = NSApplication.shared
app.setActivationPolicy(.prohibited)
let config = WKWebViewConfiguration()
config.websiteDataStore = .nonPersistent()
config.userContentController.addUserScript(WKUserScript(source: text("fake.js"), injectionTime: .atDocumentStart, forMainFrameOnly: true))
let size = NSRect(x: 0, y: 0, width: 1140, height: 620) // as in tauri.conf.json
let view = WKWebView(frame: size, configuration: config)
let window = NSWindow(contentRect: size, styleMask: .borderless, backing: .buffered, defer: false)
window.contentView = view
let runner = Runner()
view.navigationDelegate = runner
view.loadFileURL(ui.appendingPathComponent("index.html"), allowingReadAccessTo: ui)
DispatchQueue.main.asyncAfter(deadline: .now() + 60) { finish("window tests took too long", 1) }
app.run()
