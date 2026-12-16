import UIKit

@main
final class QidiPhoneApp: UIResponder, UIApplicationDelegate {

    var window: UIWindow?

    func application(
        _ application: UIApplication,
        didFinishLaunchingWithOptions launchOptions: [UIApplication.LaunchOptionsKey: Any]? = nil
    ) -> Bool {
        let window = UIWindow(frame: UIScreen.main.bounds)
        window.rootViewController = WebViewController()
        window.makeKeyAndVisible()
        self.window = window
        return true
    }

    /// 支持 qidiiphone://config?u=<ws>&k=<secret>&c=<cwd>&go=1 深链接：
    /// 手机相机扫“原生 App 二维码”时直接用本 App 打开并带上连接参数。
    func application(_ app: UIApplication, open url: URL,
                     options: [UIApplication.OpenURLOptionsKey: Any] = [:]) -> Bool {
        guard url.scheme == "qidiiphone" else { return false }
        (window?.rootViewController as? WebViewController)?.openDeepLink(url)
        return true
    }
}
