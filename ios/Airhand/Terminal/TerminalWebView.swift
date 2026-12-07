import UIKit
import WebKit

final class TerminalWebView: UIView, WKNavigationDelegate {
    var onMessage: ((JSON) -> Void)?
    var onGone: (() -> Void)?

    static let background = UIColor(red: 17 / 255, green: 24 / 255, blue: 21 / 255, alpha: 1)

    private let web: WKWebView
    private var allowedURL: URL?
    private var ready = false
    private var released = false
    private var pending: [String] = []

    init(fontSize: Int) {
        let config = WKWebViewConfiguration()
        config.websiteDataStore = .nonPersistent()
        config.dataDetectorTypes = []
        let content = WKUserContentController()
        config.userContentController = content
        web = WKWebView(frame: .zero, configuration: config)
        super.init(frame: .zero)
        content.add(WeakMessageHandler(self), name: "airhand")
        backgroundColor = Self.background
        web.isOpaque = false
        web.backgroundColor = Self.background
        web.scrollView.backgroundColor = Self.background
        web.scrollView.isScrollEnabled = false
        web.scrollView.bounces = false
        web.scrollView.contentInsetAdjustmentBehavior = .never
        web.scrollView.pinchGestureRecognizer?.isEnabled = false
        web.navigationDelegate = self
        #if DEBUG
        web.isInspectable = true
        #endif
        web.frame = bounds
        web.autoresizingMask = [.flexibleWidth, .flexibleHeight]
        addSubview(web)
        load(fontSize: fontSize)
    }

    required init?(coder: NSCoder) { fatalError() }

    private func load(fontSize: Int) {
        guard let index = Bundle.main.url(forResource: "index", withExtension: "html", subdirectory: "terminal") else {
            Log.warn("the terminal page isn't in the app bundle (scripts/terminal-page.sh)")
            return
        }
        var c = URLComponents(url: index, resolvingAgainstBaseURL: false)
        c?.queryItems = [URLQueryItem(name: "font", value: String(fontSize))]
        let target = c?.url ?? index
        allowedURL = target
        web.loadFileURL(target, allowingReadAccessTo: index.deletingLastPathComponent())
    }

    func webView(
        _ webView: WKWebView,
        decidePolicyFor navigationAction: WKNavigationAction,
        decisionHandler: @escaping (WKNavigationActionPolicy) -> Void
    ) {
        guard let url = navigationAction.request.url,
              let allowed = allowedURL,
              url.isFileURL,
              url.standardizedFileURL.path == allowed.standardizedFileURL.path else {
            decisionHandler(.cancel)
            return
        }
        decisionHandler(.allow)
    }

    fileprivate func received(_ body: Any) {
        guard !released, let s = body as? String, let m = Json.parse(s) else { return }
        if m.str("t") == "ready" {
            ready = true
            let scripts = pending
            pending.removeAll()
            for script in scripts { web.evaluateJavaScript(script, completionHandler: nil) }
        }
        onMessage?(m)
    }

    func call(_ fn: String, _ args: Any...) {
        guard !released else { return }
        let script = "airhand.\(fn).apply(null, \(Json.string(args)))"
        if ready {
            web.evaluateJavaScript(script, completionHandler: nil)
        } else {
            pending.append(script)
        }
    }

    func copyText(_ max: Int, _ done: @escaping (String) -> Void) {
        guard ready, !released else {
            done("")
            return
        }
        web.evaluateJavaScript("airhand.copyText(\(max))") { r, _ in done((r as? String) ?? "") }
    }

    func webViewWebContentProcessDidTerminate(_ webView: WKWebView) {
        Log.warn("the terminal page's web content process terminated")
        guard !released else { return }
        ready = false
        onGone?()
    }

    func release() {
        guard !released else { return }
        released = true
        pending.removeAll()
        onMessage = nil
        onGone = nil
        web.configuration.userContentController.removeScriptMessageHandler(forName: "airhand")
        web.navigationDelegate = nil
        web.stopLoading()
        removeFromSuperview()
    }
}

private final class WeakMessageHandler: NSObject, WKScriptMessageHandler {
    weak var target: TerminalWebView?

    init(_ target: TerminalWebView) { self.target = target }

    func userContentController(_ userContentController: WKUserContentController, didReceive message: WKScriptMessage) {
        target?.received(message.body)
    }
}
