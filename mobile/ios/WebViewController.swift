import UIKit
import WebKit

/// QIDI iPhone 的 WebView 壳：加载随 App 打包的 qidiiphone 网页三件套
/// （index.html / style.css / app.js，以 folder reference 加入工程，名为 web）。
/// 与 Android 壳（WebViewAssetLoader）对应，这里是 loadFileURL + 读访问目录。
final class WebViewController: UIViewController, WKNavigationDelegate {

    private var webView: WKWebView!

    override func loadView() {
        let config = WKWebViewConfiguration()
        config.defaultWebpagePreferences.allowsContentJavaScript = true
        webView = WKWebView(frame: .zero, configuration: config)
        webView.navigationDelegate = self
        webView.scrollView.contentInsetAdjustmentBehavior = .never
        webView.isOpaque = false
        webView.backgroundColor = UIColor(red: 0.043, green: 0.051, blue: 0.075, alpha: 1)
        view = webView
    }

    override func viewDidLoad() {
        super.viewDidLoad()
        loadLocalIndex(deepLinkFragment: nil)
    }

    /// 从 Bundle 的 web/ 目录加载 index.html；deepLinkFragment 形如
    /// "u=ws%3A%2F%2F...&k=...&c=...&go=1"，拼到 # 后面即走网页内的扫码即连逻辑。
    func loadLocalIndex(deepLinkFragment: String?) {
        guard let indexURL = Bundle.main.url(forResource: "index", withExtension: "html",
                                             subdirectory: "web") else {
            showMissingAssets()
            return
        }
        var url = indexURL
        if let fragment = deepLinkFragment {
            url = URL(string: indexURL.absoluteString + "#" + fragment) ?? indexURL
        }
        webView.loadFileURL(url, allowingReadAccessAt: indexURL.deletingLastPathComponent())
    }

    func openDeepLink(_ url: URL) {
        // qidiiphone://config?u=...&k=...&c=...&go=1 → #u=...&k=...&c=...&go=1
        var fragment = url.query ?? ""
        if let f = url.fragment, !f.isEmpty { fragment += "&" + f }
        loadLocalIndex(deepLinkFragment: fragment.isEmpty ? nil : fragment)
    }

    private func showMissingAssets() {
        let html = "<meta name=viewport content='width=device-width'><body style='background:#0b0d13;color:#edeef4;font-family:-apple-system;padding:24px'>未找到网页资源：请在 Xcode 里把 qidiiphone 目录（含 index.html/style.css/app.js）以 <b>Folder Reference</b>（蓝色文件夹）加入工程，并命名为 <b>web</b>。</body>"
        webView.loadHTMLString(html, baseURL: nil)
    }

    /// 允许 http/https 外链（页面里 Markdown 链接）在系统浏览器打开
    func webView(_ webView: WKWebView,
                 decidePolicyFor navigationAction: WKNavigationAction,
                 decisionHandler: @escaping (WKNavigationActionPolicy) -> Void) {
        if let url = navigationAction.request.url,
           url.scheme == "file" || url.scheme == "about" {
            decisionHandler(.allow)
            return
        }
        if navigationAction.targetFrame == nil, let url = navigationAction.request.url {
            UIApplication.shared.open(url)
            decisionHandler(.cancel)
            return
        }
        decisionHandler(.allow)
    }
}
