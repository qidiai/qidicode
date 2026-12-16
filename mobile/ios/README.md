# QIDI iPhone · iOS 壳工程

把 `qidiiphone/` 的网页三件套（index.html / style.css / app.js）包成一个原生 iOS App。
与 `../android` 的思路一致：**不拷贝网页文件**，以 folder reference 加入工程，单一事实源。

## 打包步骤（需要一台 Mac + Xcode）

1. Xcode → **Create New Project → iOS → App**：
   - Product Name: `QIDI iPhone`（或 QidiPhone）
   - Interface: **Storyboard**，Language: **Swift**
   - 删除自动生成的 `Main.storyboard` 与 `ViewController.swift`，把本目录的
     `QidiPhoneApp.swift`、`WebViewController.swift` 拖进工程（弹窗勾选 Copy items）。
2. **加入网页资源**：把 `..`（即 mobile/ 目录本身，含 index.html / style.css / app.js /
   icon-180.png / manifest.webmanifest）拖进工程导航栏，弹窗选择
   **Create folder references**（蓝色文件夹，不要选 Create groups），文件夹名保持 `qidiiphone`。
   代码里按子目录 `web` 查找——请把加入的蓝色文件夹**重命名为 `web`**（或在
   `WebViewController.loadLocalIndex` 里改 `subdirectory:`）。
3. **Info.plist** 增加两项（右键 Info.plist → Open As → Source Code，或图形界面添加）：
   - **URL Types**（`CFBundleURLTypes`）：Identifier `com.qidicode.iphone`，
     URL Schemes `qidiiphone`（用于原生 App 深链接，见下）；
   - `NSLocalNetworkUsageDescription` = "连接你局域网内的电脑，直连 QIDI Code。"；
     `NSBonjourServices` 可加 `_qidi._tcp`（可选）。
   - iOS 14+ 访问局域网需要上面的 Usage Description，否则 WS 连接会被系统静默拦截。
4. **部署**：Targets → Signing & Capabilities 选你的 Team（免费 Apple ID 即可，
   App 有效期 7 天，到期重签）。连接 iPhone，真机 Run。
   （模拟器也可跑，但模拟器访问不到你电脑的局域网地址时用 localhost 测试。）

## 深链接（原生 App 二维码）

网页版二维码内容是 `http://<电脑IP>:8419/#u=...&k=...&c=...&go=1`，相机扫后会开 Safari。
装上本 App 后，可以改扫这种原生深链接（电脑端把链接协议换成 `qidiiphone://config?`）：

```
qidiiphone://config?u=ws%3A%2F%2F192.168.1.222%3A2419%2Fws&k=<密钥>&c=<会话目录>&go=1
```

系统相机/微信扫到 `qidiiphone://` 会直接用本 App 打开，`QidiPhoneApp.application(_:open:)`
收到后交给 WebViewController 拼上 `#` 片段——网页里的“扫码即连”逻辑原样复用，自动连接。

## 与网页版的分工

| 场景 | 用什么 |
| --- | --- |
| 今天就想用 | Safari 打开 `http://<电脑IP>:8419/` → 分享 → 添加到主屏幕（PWA，含图标） |
| 长期/体验更好 | 本壳工程打出真· App |
| Android | 用仓库根 `android/` 的 Gradle 壳（com.qidicode.remote，Gradle 直接把 `../mobile` 作为 assets 源） |

安全说明与网页版相同：`ws://` 明文、密钥走 URL query，仅限可信局域网。
