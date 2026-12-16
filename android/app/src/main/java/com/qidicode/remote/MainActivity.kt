package com.qidicode.remote

import android.Manifest
import android.annotation.SuppressLint
import android.app.Activity
import android.content.ActivityNotFoundException
import android.content.Intent
import android.content.pm.PackageManager
import android.net.Uri
import android.os.Bundle
import android.provider.Settings
import android.speech.RecognizerIntent
import android.speech.SpeechRecognizer
import android.webkit.JavascriptInterface
import android.webkit.PermissionRequest
import android.webkit.ValueCallback
import android.webkit.WebChromeClient
import android.webkit.WebResourceRequest
import android.webkit.WebResourceResponse
import android.webkit.WebSettings
import android.webkit.WebView
import android.widget.Toast
import androidx.activity.OnBackPressedCallback
import androidx.activity.result.ActivityResultLauncher
import androidx.activity.result.contract.ActivityResultContracts
import androidx.appcompat.app.AlertDialog
import androidx.appcompat.app.AppCompatActivity
import androidx.core.content.ContextCompat
import androidx.webkit.WebResourceErrorCompat
import androidx.webkit.WebViewAssetLoader
import androidx.webkit.WebViewClientCompat
import org.json.JSONObject

/**
 * 唯一 Activity：极简 WebView 壳。
 *
 * 界面来自 APK 内置 assets（即仓库 mobile/ 目录，通过 sourceSets 直接引用）。
 * 资源经 WebViewAssetLoader 映射到合成安全源
 * https://appassets.androidplatform.net/assets/ ，使页面处于 https 安全上下文。
 * debug 构建允许页面内对 ws:// 明文 WebSocket 的连接（仅限可信局域网调试）；
 * release 构建禁止混合内容，页面只能使用 wss://。
 *
 * 深链接（I4-A4）：二维码内容 `qidi://pair#u=...&p=...&c=...&go=1` 由系统分发给本 Activity
 * （AndroidManifest 中 qidi scheme + pair host 的 VIEW/BROWSABLE intent-filter）。
 * 原生层只把 `#` 之后的**原始**参数串搬到 `INDEX_URL + "#" + 载荷`，
 * 不做任何 decode/re-encode——`ws%3A%2F%2F…` 等编码由页面侧 parseDeepLink 解析 location.hash。
 * 一次性配对码只存在于 URL 与页面内，原生层不写日志。
 *
 * 语音输入（UX-2，docs/mobile/ux2-voice-image-rendering.md §1.2）：
 * 页面侧调用 `window.QidiVoice.start()`（桥方法名 `startSpeech()` / `start()`），
 * 原生层用 `RecognizerIntent.ACTION_RECOGNIZE_SPEECH` 调起**系统**语音识别界面；
 * 识别结果经 `webView.post { evaluateJavascript(...) }` 回调
 * `window.__qidiVoiceResult(text, error)`（text 与 error 二选一）。
 * 无识别器/取消/出错时只回调 error，绝不崩溃。
 *
 * 麦克风权限（UX-2.1，docs/mobile/ux2-1-voice-permission.md）：
 * 识别本身仍由持有录音权限的系统识别器完成，但本应用自己持有 `RECORD_AUDIO`，
 * 点击麦克风时**先查权限**——未授权则弹 App 内说明弹窗（不让用户自己去系统里找），
 * 用户点“允许并继续”才触发系统运行时授权；被拒绝后弹“去设置”引导弹窗。
 * 任何**未能真正发起识别**的分支都会回调页面 error，页面据此复位麦克风按钮。
 *
 * 后台保活（UX-3，docs/mobile/ux3-background-service.md §1.3）：
 * 页面调用 `window.QidiBackground.start()` / `stop()`，原生层据主线程启动/停止
 * [ConnectionService]（前台服务 dataSync + PARTIAL_WAKE_LOCK），使 WebView 的
 * WebSocket 心跳在 App 退到后台后仍能跑。
 * 因此 `onPause` **不再**调用 `webView.onPause()`（那会暂停 JS 与重连计时器），
 * `onResume` 仍保留 `webView.onResume()`；`onDestroy` 先停服务再销毁 WebView。
 *
 * WebChromeClient（UX-2.4，docs/mobile/ux2-4-webchrome-file-audio.md）：
 * 未设置 WebChromeClient 时，页面里的 `<input type="file">` 点了没反应、`getUserMedia`
 * 直接被拒。这里补两件事：
 *  - `onShowFileChooser` → 转成系统 `ACTION_GET_CONTENT`（MIME 只挑图片，单/多选均可），
 *    结果经 [fileChooserLauncher] 组装成 `Array<Uri>` 回给 WebView；
 *  - `onPermissionRequest` → 本应用已持有 `RECORD_AUDIO` 时 grant
 *    `RESOURCE_AUDIO_CAPTURE`，否则 deny。
 * 文件选择回调同一时刻只保留一个（新选择先取消旧的，销毁时再取消一次），避免回调泄漏。
 */
class MainActivity : AppCompatActivity() {

    private lateinit var webView: WebView

    // 二次返回退出：上一次按下返回键的时间戳（毫秒）
    private var lastBackPress = 0L

    // onNewIntent 的"两段式加载"待办 URL：about:blank 落地后才加载（见 onNewIntent）
    private var pendingEntry: String? = null

    // 语音识别结果是否在途：防止页面连点导致重复 launch（回调里复位）
    private var voiceInFlight = false

    // UX-2.1：麦克风权限引导流程进行中（引导弹窗在显示 / 系统授权对话框在等结果）
    // 防止连点麦克风叠出多个弹窗；与 voiceInFlight 分开，语义各管一段流程
    private var permissionFlowInFlight = false

    // UX-2.1：当前显示中的权限引导弹窗（Activity 销毁时 dismiss，防窗口泄漏）
    private var permissionDialog: AlertDialog? = null

    // UX-2.4：在途的文件选择回调（WebChromeClient.onShowFileChooser 交来的）。
    // 同一时刻只允许一个：新选择到来前先取消旧的，Activity 销毁时也要取消，
    // 否则页面 `<input type="file">` 会一直等一个永远不会来的结果（按钮从此"点了没反应"）。
    private var fileChooserCallback: ValueCallback<Array<Uri>>? = null

    /**
     * 文件选择结果回调（UX-2.4）。与 [speechLauncher] 一样是**构造期注册**
     * （`registerForActivityResult` 必须在 Activity 进入 STARTED 之前调用）。
     *
     * - 单张图 → `data.data`；
     * - 多张图 → `data.clipData`（系统在 `EXTRA_ALLOW_MULTIPLE=true` 时用它回多个 Uri）；
     * - 用户取消（`RESULT_CANCELED`）/ 结果为空 / 解析异常 → 回调 `null`
     *   （WebView 约定：null 表示"用户没选"，页面据此复位附件按钮）；
     * - 回调取出后立刻置空，保证一次选择只通知一次。
     */
    private val fileChooserLauncher: ActivityResultLauncher<Intent> =
        registerForActivityResult(ActivityResultContracts.StartActivityForResult()) { result ->
            val callback = takeFileChooserCallback() ?: return@registerForActivityResult
            val uris = if (result.resultCode == Activity.RESULT_OK) {
                collectChosenUris(result.data)
            } else {
                null
            }
            deliverFileChooserResult(callback, uris)
        }

    /**
     * 语音识别结果回调（UX-2）。必须在 Activity 进入 STARTED 之前注册，
     * 因此作为字段初始化（registerForActivityResult 是构造期注册）。
     */
    private val speechLauncher: ActivityResultLauncher<Intent> =
        registerForActivityResult(ActivityResultContracts.StartActivityForResult()) { result ->
            voiceInFlight = false
            val text = result.data
                ?.getStringArrayListExtra(RecognizerIntent.EXTRA_RESULTS)
                ?.firstOrNull()
                ?.trim()
            when {
                // 用户取消 / 识别器自己放弃：RESULT_CANCELED（可能有也可能没有 data）
                result.resultCode != Activity.RESULT_OK ->
                    deliverVoiceResult(null, VOICE_CANCELLED)
                text.isNullOrEmpty() ->
                    deliverVoiceResult(null, VOICE_EMPTY)
                else ->
                    deliverVoiceResult(text, null)
            }
        }

    /**
     * 麦克风运行时权限请求回调（UX-2.1）。与 [speechLauncher] 一样必须在 Activity
     * 进入 STARTED 之前注册，故同样作为字段初始化（构造期注册）。
     *
     * - granted → 继续调起系统识别器（用户点“允许并继续”后的正常路径）。
     * - denied  → 弹“去设置”引导弹窗：用户已在系统对话框里拒过一次，
     *   再 `launch()` 同一个权限不会再弹窗（系统静默返回 denied），只能引导去设置。
     *   该分支**不**立即回调页面 error——取消/去设置时统一回调，保证每次点击恰好一次回调。
     */
    private val recordAudioLauncher: ActivityResultLauncher<String> =
        registerForActivityResult(ActivityResultContracts.RequestPermission()) { granted ->
            permissionFlowInFlight = false
            if (isFinishing || isDestroyed) return@registerForActivityResult
            if (granted) {
                launchSpeechRecognizer()
            } else {
                showMicSettingsDialog()
            }
        }

    // assets 加载器：把 /assets/ 路径映射到 APK 内置 assets。
    private val assetLoader: WebViewAssetLoader by lazy {
        WebViewAssetLoader.Builder()
            .addPathHandler("/assets/", WebViewAssetLoader.AssetsPathHandler(this))
            .build()
    }

    @SuppressLint("SetJavaScriptEnabled")
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)

        // 不使用 XML 布局，代码内直接创建 WebView
        webView = WebView(this)
        setContentView(webView)

        // 页面运行在 https 合成源上；localStorage 依赖 domStorageEnabled。
        // 混合内容策略按构建类型区分：
        //  - release：MIXED_CONTENT_NEVER_ALLOW（必须走 wss://）
        //  - debug：  MIXED_CONTENT_ALWAYS_ALLOW（便于可信局域网 ws:// 调试）
        // 同时关闭文件/内容访问，禁止 JS 自动开窗与多窗口。
        webView.settings.apply {
            javaScriptEnabled = true
            domStorageEnabled = true
            mixedContentMode = if (BuildConfig.DEBUG) {
                WebSettings.MIXED_CONTENT_ALWAYS_ALLOW
            } else {
                WebSettings.MIXED_CONTENT_NEVER_ALLOW
            }
            allowFileAccess = false
            allowContentAccess = false
            javaScriptCanOpenWindowsAutomatically = false
            setSupportMultipleWindows(false)
        }

        webView.webViewClient = object : WebViewClientCompat() {
            // 标准写法：所有请求交给 assetLoader，从内置 assets 读取本地文件。
            override fun shouldInterceptRequest(
                view: WebView,
                request: WebResourceRequest
            ): WebResourceResponse? {
                return assetLoader.shouldInterceptRequest(request.url)
            }

            // 主框架加载失败：在 WebView 内显示错误文案 HTML（inline 字符串，不依赖资源）。
            override fun onReceivedError(
                view: WebView,
                request: WebResourceRequest,
                error: WebResourceErrorCompat
            ) {
                if (request.isForMainFrame) {
                    val detail = error.description?.toString() ?: "未知错误"
                    view.loadDataWithBaseURL(
                        BASE_URL,
                        errorHtml(detail),
                        "text/html",
                        "utf-8",
                        null
                    )
                }
            }

            // onNewIntent 的第二段：空白文档落地后再加载带 hash 的入口页。
            // 放在 onPageFinished 而不是直接连发两次 loadUrl，避免"两次导航竞争"。
            override fun onPageFinished(view: WebView, url: String?) {
                if (url != BLANK_URL) return
                val target = pendingEntry ?: return
                pendingEntry = null
                view.loadUrl(target)
            }
        }

        // UX-2.4：WebChromeClient——文件选择与网页录音权限的唯一通路。
        // 缺了它：页面图片按钮点了没反应（无 onShowFileChooser）、getUserMedia 直接失败。
        webView.webChromeClient = object : WebChromeClient() {
            /**
             * `getUserMedia({audio:true})` 落到这里：本应用已持有 `RECORD_AUDIO` 才放行，
             * 否则 deny（带 `RESOURCE_AUDIO_CAPTURE`）。权限检查放主线程做，
             * 与 `hasRecordAudioPermission()` 的既有语义保持一致。
             */
            override fun onPermissionRequest(request: PermissionRequest) {
                runOnUiThread { resolveWebPermissionRequest(request) }
            }

            /**
             * `<input type="file">` 落到这里：转成系统文件选择器（只挑图片）。
             *
             * 返回 true 表示"由本 Activity 负责回结果"——必须确保回调最终被调用一次
             * （选中 / 取消 / 异常都算），否则该输入框之后再也点不动。
             */
            override fun onShowFileChooser(
                view: WebView,
                filePathCallback: ValueCallback<Array<Uri>>,
                fileChooserParams: FileChooserParams
            ): Boolean {
                if (isFinishing || isDestroyed) return false
                // 新选择到来前先取消旧回调，避免页面侧回调泄漏
                cancelPendingFileChooser()
                fileChooserCallback = filePathCallback
                val intent = Intent(Intent.ACTION_GET_CONTENT).apply {
                    addCategory(Intent.CATEGORY_OPENABLE)
                    type = FILE_CHOOSER_MIME
                    putExtra(Intent.EXTRA_ALLOW_MULTIPLE, true)
                }
                return try {
                    fileChooserLauncher.launch(intent)
                    true
                } catch (_: Throwable) {
                    // 无可用文件选择器（极少数 ROM / 策略禁用）：取消回调并让 WebView 自己处理
                    cancelPendingFileChooser()
                    false
                }
            }
        }

        // 返回键：能后退则后退；否则 2 秒内再按一次才退出，否则 Toast 提示。
        onBackPressedDispatcher.addCallback(this, object : OnBackPressedCallback(true) {
            override fun handleOnBackPressed() {
                if (webView.canGoBack()) {
                    webView.goBack()
                    return
                }
                val now = System.currentTimeMillis()
                if (now - lastBackPress < 2000) {
                    finish()
                } else {
                    lastBackPress = now
                    Toast.makeText(this@MainActivity, "再按一次退出", Toast.LENGTH_SHORT).show()
                }
            }
        })

        // I4-A2：注入安全存储 JS 桥（必须在 loadUrl 前注入，页面加载后即可用 window.QidiSecureStore）。
        // 令牌经 AndroidKeyStore AES/GCM 加密，SharedPreferences 不落明文。
        webView.addJavascriptInterface(SecureStoreBridge(SecureStore(this)), "QidiSecureStore")

        // UX-2：注入语音输入 JS 桥（同样必须在 loadUrl 前注入）。
        // 页面侧契约：window.QidiVoice.start()；原生回调 window.__qidiVoiceResult(text, error)。
        webView.addJavascriptInterface(VoiceBridge(this), "QidiVoice")

        // UX-3：注入后台保活 JS 桥（同样必须在 loadUrl 前注入）。
        // 页面侧契约：window.QidiBackground.start() / stop()——只控制前台服务，不碰连接对象。
        webView.addJavascriptInterface(BackgroundBridge(this), "QidiBackground")

        // 入口加载：WebView / JS 桥初始化完成后再 load。
        // 配置变更/进程恢复导致的重建（savedInstanceState != null）不重放深链接—
        // 一次性配对码可能已被兑换，重放只会得到"配对码无效"。
        loadEntry(if (savedInstanceState == null) intent else null)
    }

    /**
     * 已在前台/已存在的实例再次收到 `qidi://pair#...`（launchMode=singleTop）：
     * 更新持有的 intent 并重新加载带 hash 的入口页，页面 init() 会重新解析 location.hash。
     */
    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        setIntent(intent)
        // 非本 App 深链接（或无载荷）时保持当前页面不动
        if (deepLinkHash(intent) == null) return
        // 实测坑：WebView 把"只有 fragment 不同"的 loadUrl 当同文档导航处理——文档不重载，
        // 页面 init()/parseDeepLink() 不会再跑，新 hash 无人解析（前台扫码看似无反应）。
        // 因此先切到 about:blank 换掉当前文档，等它落地后再加载带 hash 的入口页。
        pendingEntry = entryUrl(intent)
        webView.stopLoading()
        webView.loadUrl(BLANK_URL)
    }

    /**
     * 取出深链接要转成 hash 的原始载荷（**不做 percent 解码**）。
     *
     * 只认 `qidi://pair` 前缀；取值优先级：
     *  1. 有 `#` → 取其后的原始 fragment（`qidi://pair#u=...&p=...&go=1`）
     *  2. 无 `#` 但有 `?` → 取其后的 query，整体当作 hash 参数串
     *     （`qidi://pair?u=...&p=...` 与 `#u=...&p=...` 对页面等价）
     *  3. 两者都没有 / 载荷为空 → null（按"无深链接"处理，直接加载入口页）
     *
     * 返回 null 时调用方不得记录 URL：一次性配对码在原始串里。
     */
    private fun deepLinkHash(intent: Intent?): String? {
        val raw = intent?.dataString ?: return null
        if (!raw.startsWith(DEEP_LINK_PREFIX)) return null
        // host 边界：前缀之后必须紧跟 # / ? / / 或就是结尾，
        // 否则 qidi://pairing 之类会被误判成 qidi://pair
        val rest = raw.substring(DEEP_LINK_PREFIX.length)
        if (rest.isNotEmpty() && rest[0] != '#' && rest[0] != '?' && rest[0] != '/') return null
        val hashAt = raw.indexOf('#')
        val queryAt = raw.indexOf('?')
        val payload = when {
            hashAt >= 0 -> raw.substring(hashAt + 1)
            queryAt >= 0 -> raw.substring(queryAt + 1)
            else -> return null
        }
        return payload.ifEmpty { null }
    }

    /**
     * 入口页 URL：有深链接 → `INDEX_URL + "#" + 原始载荷`；否则 `INDEX_URL`（原有行为）。
     */
    private fun entryUrl(intent: Intent?): String {
        val payload = deepLinkHash(intent) ?: return INDEX_URL
        // 载荷原样拼进 hash（不 decode / 不 re-encode），页面 parseDeepLink 读 location.hash
        return INDEX_URL + "#" + payload
    }

    /** 首次加载入口页：WebView / JS 桥初始化完成后调用。 */
    private fun loadEntry(intent: Intent?) {
        webView.loadUrl(entryUrl(intent))
    }

    // ------------------------------------------------------------- 语音输入（UX-2）

    /**
     * 语音输入总入口（页面 `window.QidiVoice.start()` / `startSpeech()` 的落脚点）。
     *
     * 必须在主线程调用（JS 桥方法已用 `runOnUiThread` 保证）。
     *
     * UX-2.1 起先查 `RECORD_AUDIO`：
     *  - 已授权 → 直接调起系统识别器（[launchSpeechRecognizer]）。
     *  - 未授权 → 弹 App 内说明弹窗（[showMicRationaleDialog]），不让用户自己去系统里找。
     *
     * 每次点击**恰好**产生一次页面回调：真正进入识别时由 [speechLauncher] 回调结果；
     * 任何一个没进入识别的分支（取消 / 去设置 / 无识别器）都立刻回调 error，
     * 页面据此复位麦克风按钮（否则页面 `nativeVoicePending` 会一直挂着“正在听”）。
     *
     * 防连点：识别在途（[voiceInFlight]）或权限引导流程在途（[permissionFlowInFlight]）时
     * 直接忽略，不叠弹窗。
     */
    fun startVoiceRecognition() {
        if (isFinishing || isDestroyed) return
        if (voiceInFlight || permissionFlowInFlight) return

        if (!hasRecordAudioPermission()) {
            showMicRationaleDialog()
            return
        }
        launchSpeechRecognizer()
    }

    // ------------------------------------------------- 麦克风权限引导（UX-2.1）

    /** 当前是否已持有 `RECORD_AUDIO`（每次点击都重新查：用户可能在系统设置里改过）。 */
    private fun hasRecordAudioPermission(): Boolean =
        ContextCompat.checkSelfPermission(this, Manifest.permission.RECORD_AUDIO) ==
            PackageManager.PERMISSION_GRANTED

    /**
     * 未授权时的 App 内说明弹窗（点麦克风的第一个界面）。
     *
     * 先解释“为什么需要”再触发系统授权对话框，避免冷冰冰的系统弹窗直接被拒。
     * 用户点“允许并继续” → 系统运行时授权；点“取消”/返回键 → 回调页面 error。
     */
    private fun showMicRationaleDialog() {
        // 连点保护：已有引导弹窗在显示时不重复创建
        if (permissionDialog != null) return
        permissionFlowInFlight = true

        val dialog = AlertDialog.Builder(this)
            .setTitle(MIC_RATIONALE_TITLE)
            .setMessage(MIC_RATIONALE_MESSAGE)
            .setPositiveButton(MIC_ALLOW_LABEL) { _, _ -> requestRecordAudioPermission() }
            .setNegativeButton(MIC_CANCEL_LABEL) { _, _ -> cancelMicPermissionFlow() }
            .setOnCancelListener { cancelMicPermissionFlow() }
            .create()
        showPermissionDialog(dialog)
    }

    /**
     * 被拒绝后的设置引导弹窗：系统授权对话框拒绝过之后，再 `launch()` 也是静默 denied，
     * 唯一出路是让用户去本 App 的系统设置页手动打开。
     *
     * 点“去设置” → 打开 `ACTION_APPLICATION_DETAILS_SETTINGS` 并回调页面 error
     * （本次不会进入识别；用户返回后**下次**点麦克风会重新检查权限）；
     * 点“取消”/返回键 → 只回调 error。
     */
    private fun showMicSettingsDialog() {
        if (isFinishing || isDestroyed) return
        if (permissionDialog != null) return
        permissionFlowInFlight = true

        val dialog = AlertDialog.Builder(this)
            .setTitle(MIC_DENIED_TITLE)
            .setMessage(MIC_DENIED_MESSAGE)
            .setPositiveButton(MIC_GO_SETTINGS_LABEL) { _, _ ->
                permissionFlowInFlight = false
                openAppSettings()
            }
            .setNegativeButton(MIC_CANCEL_LABEL) { _, _ -> cancelMicPermissionFlow() }
            .setOnCancelListener { cancelMicPermissionFlow() }
            .create()
        showPermissionDialog(dialog)
    }

    /** 统一挂弹窗：记录引用（销毁时 dismiss）+ 消失时清引用（下次点击可再弹）。 */
    private fun showPermissionDialog(dialog: AlertDialog) {
        permissionDialog = dialog
        dialog.setOnDismissListener {
            if (permissionDialog === dialog) permissionDialog = null
        }
        try {
            dialog.show()
        } catch (_: Throwable) {
            // 极端情况（Activity 正在销毁 / 无可用窗口）：不弹窗也不崩，直接回落为 error 回调
            permissionDialog = null
            permissionFlowInFlight = false
            deliverVoiceResult(null, VOICE_PERMISSION_DENIED)
        }
    }

    /** 触发系统运行时权限对话框（只有用户点“允许并继续”才走到这里）。 */
    private fun requestRecordAudioPermission() {
        permissionFlowInFlight = true
        try {
            recordAudioLauncher.launch(Manifest.permission.RECORD_AUDIO)
        } catch (_: Throwable) {
            // 无权限对话框可用（极老 ROM / 策略禁用）：退化为设置引导，不崩溃
            permissionFlowInFlight = false
            showMicSettingsDialog()
        }
    }

    /** 用户放弃本次语音输入（弹窗取消 / 返回键）：复位流程并回调页面 error。 */
    private fun cancelMicPermissionFlow() {
        permissionFlowInFlight = false
        deliverVoiceResult(null, VOICE_PERMISSION_DENIED)
    }

    /**
     * 打开本 App 的系统设置详情页，让用户手动开启麦克风权限。
     *
     * 无论打开成功与否，都**恰好**回调一次页面 error：本次点击不会进入识别，
     * 不回 error 页面会一直卡在“正在听”（`nativeVoicePending` 不会自行复位）。
     * 用户从设置返回后**下次**点麦克风会重新检查权限（[startVoiceRecognition] 每次都查）。
     */
    private fun openAppSettings() {
        try {
            startActivity(
                Intent(
                    Settings.ACTION_APPLICATION_DETAILS_SETTINGS,
                    Uri.fromParts("package", packageName, null)
                )
            )
            deliverVoiceResult(null, VOICE_PERMISSION_DENIED)
        } catch (_: Throwable) {
            // 打不开设置页（极少数 ROM 的限制）：同样回调 error，只保证不崩溃
            deliverVoiceResult(null, VOICE_SETTINGS_UNAVAILABLE)
        }
    }

    // ------------------------------------------- 系统语音识别（UX-2，权限已就绪）

    /**
     * 调起系统语音识别界面（`RecognizerIntent.ACTION_RECOGNIZE_SPEECH`，zh-CN，free-form）。
     *
     * 调用前提：麦克风权限已授予（[startVoiceRecognition] 已确认）。
     * 必须在主线程调用（JS 桥方法已用 `runOnUiThread` 保证）。
     * 无识别器 / 启动被拒时只回调 error，不抛异常、不崩溃。
     */
    private fun launchSpeechRecognizer() {
        // Android 11+ 的包可见性：Manifest 的 <queries> 声明了 RecognitionService，
        // 这里才能看到系统识别器；没有识别器 → 优雅降级为 error 回调。
        if (!SpeechRecognizer.isRecognitionAvailable(this)) {
            deliverVoiceResult(null, VOICE_UNAVAILABLE)
            return
        }

        val intent = Intent(RecognizerIntent.ACTION_RECOGNIZE_SPEECH).apply {
            putExtra(RecognizerIntent.EXTRA_LANGUAGE_MODEL, RecognizerIntent.LANGUAGE_MODEL_FREE_FORM)
            putExtra(RecognizerIntent.EXTRA_LANGUAGE, VOICE_LANGUAGE)
            putExtra(RecognizerIntent.EXTRA_PROMPT, VOICE_PROMPT)
            putExtra(RecognizerIntent.EXTRA_MAX_RESULTS, 1)
        }

        try {
            voiceInFlight = true
            speechLauncher.launch(intent)
        } catch (_: ActivityNotFoundException) {
            // 未见识别器 Activity（包可见性/被禁用/被卸载）
            voiceInFlight = false
            deliverVoiceResult(null, VOICE_UNAVAILABLE)
        } catch (e: Throwable) {
            // SecurityException / 其它 ROM 异常：一律降级为 error 回调，绝不崩溃
            voiceInFlight = false
            deliverVoiceResult(null, "语音识别启动失败：${e.message ?: e.javaClass.simpleName}")
        }
    }

    /**
     * 回调页面：`window.__qidiVoiceResult(text, error)`，text 与 error 二选一（另一个为 null）。
     *
     * - 走 `webView.post`，确保在主线程执行 evaluateJavascript。
     * - 字符串一律经 `JSONObject.quote` 转义，识别文本里的引号/换行/反斜杠不会破坏 JS。
     * - 页面未定义 `__qidiVoiceResult` 时表达式短路返回，不产生 JS 报错。
     */
    private fun deliverVoiceResult(text: String?, error: String?) {
        val textJs = text?.let { JSONObject.quote(it) } ?: "null"
        val errorJs = error?.let { JSONObject.quote(it) } ?: "null"
        webView.post {
            if (isFinishing || isDestroyed) return@post
            webView.evaluateJavascript(
                "window.__qidiVoiceResult && window.__qidiVoiceResult($textJs, $errorJs)",
                null
            )
        }
    }

    // ------------------------------------------------ 文件选择（UX-2.4）

    /**
     * 放行/拒绝网页的权限请求（`getUserMedia`）。
     *
     * 只放行音频采集，且前提是本应用自己已经持有 `RECORD_AUDIO`：
     * 网页不能替用户绕过系统授权，App 也不能在没有系统权限时假 grant。
     * 其它资源（摄像头、受保护媒体等）一律 deny——本壳工程只支持语音。
     *
     * 全部动作套 `runCatching`：请求可能已随页面导航失效（抛异常），此时静默丢弃，不崩溃。
     */
    private fun resolveWebPermissionRequest(request: PermissionRequest) {
        if (isFinishing || isDestroyed) {
            runCatching { request.deny() }
            return
        }
        if (hasRecordAudioPermission()) {
            runCatching { request.grant(arrayOf(PermissionRequest.RESOURCE_AUDIO_CAPTURE)) }
        } else {
            runCatching { request.deny() }
        }
    }

    /** 取出并清空在途的文件选择回调（保证一次选择只通知一次）。 */
    private fun takeFileChooserCallback(): ValueCallback<Array<Uri>>? {
        val callback = fileChooserCallback
        fileChooserCallback = null
        return callback
    }

    /**
     * 取消在途的文件选择回调（返回 null = 用户没选）。
     *
     * 用于三种场景：新一次 `onShowFileChooser` 到来、启动选择器失败、Activity 销毁。
     * `onReceiveValue` 对已失效的回调会抛异常，故一律 `runCatching` 吞掉。
     */
    private fun cancelPendingFileChooser() {
        val callback = takeFileChooserCallback() ?: return
        runCatching { callback.onReceiveValue(null) }
    }

    /**
     * 从选择器返回的 Intent 里组装 `Array<Uri>`。
     *
     * - 多选：系统把多个 Uri 放在 `clipData` 里（`EXTRA_ALLOW_MULTIPLE=true`）；
     * - 单选：只有 `data.data`；
     * - 取消 / 空结果 / 解析异常 → null（WebView 视为"用户没选"）。
     *
     * 异常（畸形 clipData 等）在内部消化：文件选择失败只应让附件按钮复位，绝不能让 App 崩。
     */
    private fun collectChosenUris(data: Intent?): Array<Uri>? {
        if (data == null) return null
        return try {
            val clip = data.clipData
            if (clip != null && clip.itemCount > 0) {
                val uris = ArrayList<Uri>(clip.itemCount)
                for (index in 0 until clip.itemCount) {
                    clip.getItemAt(index)?.uri?.let { uris.add(it) }
                }
                if (uris.isEmpty()) null else uris.toTypedArray()
            } else {
                data.data?.let { arrayOf(it) }
            }
        } catch (_: Throwable) {
            null
        }
    }

    /**
     * 把文件选择结果回给 WebView（必须在主线程；ActivityResult 回调本来就在主线程）。
     *
     * `onReceiveValue` 在回调已失效时可能抛异常——同样 `runCatching`，
     * 选择器结果处理失败不影响 App 其余功能。
     */
    private fun deliverFileChooserResult(callback: ValueCallback<Array<Uri>>, uris: Array<Uri>?) {
        runCatching { callback.onReceiveValue(uris) }
    }

    // ------------------------------------------------------- 后台保活（UX-3）

    /**
     * 启动保活前台服务（页面 `window.QidiBackground.start()`）。
     *
     * 必须在主线程调用：Android 12+ 的后台启动前台服务限制按"应用是否可见"判定，
     * 而页面发起 start() 的时机（会话就绪）本应用都在前台。
     * 启动受阻（ROM 限制 / 权限被收回）时静默失败——保活是增强能力，
     * 拿不到服务只意味着退后台可能断连，绝不能让连接流程崩掉。
     */
    fun startConnectionService() {
        if (isFinishing || isDestroyed) return
        try {
            ConnectionService.start(this)
        } catch (e: Throwable) {
            // IllegalStateException / SecurityException / ForegroundServiceStartNotAllowedException
        }
    }

    /**
     * 停止保活前台服务（页面 `window.QidiBackground.stop()` / Activity 销毁）：
     * 服务 onDestroy 释放 WakeLock 并撤掉"QIDI 已连接"通知。幂等，服务没跑时是空操作。
     */
    fun stopConnectionService() {
        try {
            ConnectionService.stop(this)
        } catch (e: Throwable) {
            // 极端情况下服务已随进程状态失效：忽略，不阻塞销毁流程
        }
    }

    // ------------------------------------------------------------- 生命周期

    // UX-3：不再重写 onPause。原实现里的 webView.onPause() 会暂停页面 JS 定时器
    // （心跳 / 重连），正是"退后台 60 秒即断连"的直接原因；保活改由前台服务承担。

    override fun onResume() {
        super.onResume()
        webView.onResume()
    }

    override fun onDestroy() {
        // UX-2.1：销毁前 dismiss 权限引导弹窗，避免窗口泄漏（Activity 已不在，弹窗无宿主）
        permissionDialog?.dismiss()
        permissionDialog = null
        permissionFlowInFlight = false
        // UX-2.4：销毁前取消未完成的文件选择回调（否则页面的 <input type="file">
        // 永远等不到结果，下次进页面点图片按钮会"没反应"）
        cancelPendingFileChooser()
        // UX-3：先停前台服务（释放 WakeLock + 撤通知），再卸载页面、销毁 WebView；
        // 反过来的话服务可能在 WebView 已销毁后继续挂着"已连接"通知。
        stopConnectionService()
        // 先卸载页面再销毁，避免 WebView 泄漏
        webView.loadUrl("about:blank")
        webView.destroy()
        super.onDestroy()
    }

    // 错误页 HTML（inline 字符串，深色配色与 App 保持一致）
    private fun errorHtml(detail: String): String {
        return """
            <!DOCTYPE html>
            <html lang="zh-CN"><head><meta charset="utf-8">
            <meta name="viewport" content="width=device-width,initial-scale=1">
            <style>
            body{background:#1e1f24;color:#e6e6e6;font-family:sans-serif;
            padding:2rem;line-height:1.6}
            h1{font-size:1.2rem}code{color:#9cdcfe;word-break:break-all}
            </style></head><body>
            <h1>页面加载失败</h1>
            <p>无法从内置资源加载界面，请重新安装应用后重试。</p>
            <p><code>$detail</code></p>
            </body></html>
        """.trimIndent()
    }

    companion object {
        // WebViewAssetLoader 提供的合成源基址
        private const val BASE_URL = "https://appassets.androidplatform.net/assets/"
        // 入口页面
        private const val INDEX_URL = "https://appassets.androidplatform.net/assets/index.html"

        // 强制换文档用的空白页（onNewIntent 两段式加载的第一段）
        private const val BLANK_URL = "about:blank"

        // 二维码/深链接前缀（scheme=qidi, host=pair），见 AndroidManifest 的 intent-filter
        private const val DEEP_LINK_PREFIX = "qidi://pair"

        // 语音识别语言与提示语（UX-2）
        private const val VOICE_LANGUAGE = "zh-CN"
        private const val VOICE_PROMPT = "请说话…"

        // 语音识别降级文案（页面直接 toast，需可读）
        private const val VOICE_UNAVAILABLE = "当前设备没有可用的语音识别服务"
        private const val VOICE_CANCELLED = "语音识别已取消"
        private const val VOICE_EMPTY = "未识别到语音内容"

        // 麦克风权限引导（UX-2.1）：文案与 docs/mobile/ux2-1-voice-permission.md §1 一致
        private const val MIC_RATIONALE_TITLE = "需要麦克风权限"
        private const val MIC_RATIONALE_MESSAGE = "用于把你说的话转成文字。不会保存或上传录音。"
        private const val MIC_DENIED_TITLE = "麦克风权限未开启"
        private const val MIC_DENIED_MESSAGE = "请在系统设置中允许 QIDI 使用麦克风，然后返回重试。"
        private const val MIC_ALLOW_LABEL = "允许并继续"
        private const val MIC_GO_SETTINGS_LABEL = "去设置"
        private const val MIC_CANCEL_LABEL = "取消"

        // 未授予权限 / 未真正发起识别时回调页面的 error 文案
        private const val VOICE_PERMISSION_DENIED = "未授予麦克风权限"
        private const val VOICE_SETTINGS_UNAVAILABLE = "无法打开系统设置，请手动在设置中允许麦克风权限"

        // 文件选择（UX-2.4）：附件只挑图片，与页面图片按钮的用途一致
        private const val FILE_CHOOSER_MIME = "image/*"
    }
}

/**
 * 语音输入 JS 桥（注入名 `QidiVoice`，契约见 docs/mobile/ux2-voice-image-rendering.md §1.2）：
 * ```js
 * window.QidiVoice.start();        // 启动系统语音识别
 * window.__qidiVoiceResult(text, error);   // 原生回调（text 或 error 二选一）
 * ```
 *
 * - `@JavascriptInterface` 方法运行在 WebView 的 JavaBridge 线程，**不是**主线程，
 *   因此统一 `runOnUiThread` 后再启动识别 Activity（启动 Activity 必须在主线程）。
 * - `start()` 与 `startSpeech()` 等价：页面契约用 `start()`，原生方法名按 UX-2 规格为
 *   `startSpeech()`；两个都暴露，避免页面侧兼容分支。
 */
private class VoiceBridge(private val activity: MainActivity) {

    @JavascriptInterface
    fun start() = startOnUiThread()

    @JavascriptInterface
    fun startSpeech() = startOnUiThread()

    private fun startOnUiThread() {
        activity.runOnUiThread { activity.startVoiceRecognition() }
    }
}

/**
 * 后台保活 JS 桥（注入名 `QidiBackground`，契约见 docs/mobile/ux3-background-service.md §1.1）：
 * ```js
 * window.QidiBackground.start();  // 已连接 / 正在保持会话
 * window.QidiBackground.stop();   // 用户主动断开
 * ```
 *
 * - 与 [VoiceBridge] 同理，`@JavascriptInterface` 方法跑在 WebView 的 JavaBridge 线程，
 *   而启动/停止服务涉及 Activity 生命周期，统一 `runOnUiThread` 后再执行。
 * - 两个方法都是**幂等**且**不抛异常**：桥只负责开关前台服务，
 *   真正的连接状态仍由页面掌握；页面在断线/重连期间不应调用 stop()。
 */
private class BackgroundBridge(private val activity: MainActivity) {

    @JavascriptInterface
    fun start() {
        activity.runOnUiThread { activity.startConnectionService() }
    }

    @JavascriptInterface
    fun stop() {
        activity.runOnUiThread { activity.stopConnectionService() }
    }
}
