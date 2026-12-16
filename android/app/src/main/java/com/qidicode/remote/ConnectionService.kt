package com.qidicode.remote

import android.annotation.SuppressLint
import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.Context
import android.content.Intent
import android.content.pm.ServiceInfo
import android.os.Build
import android.os.IBinder
import android.os.PowerManager
import androidx.core.app.NotificationCompat
import androidx.core.app.ServiceCompat
import androidx.core.content.ContextCompat

/**
 * UX-3 后台连接保活：前台服务 `dataSync` + `PARTIAL_WAKE_LOCK`
 * （规格见 docs/mobile/ux3-background-service.md §1.2 / §1.4）。
 *
 * 为什么需要它：App 一旦进入后台，系统会冻结/降级 WebView 渲染进程
 * （页面 JS 计时器与 WebSocket 心跳被挂起），保持中的会话随即被判死、回前台要手动重连。
 * 前台服务把本应用进程标记为"用户可感知的正在工作"，配合 PARTIAL_WAKE_LOCK
 * 阻止 CPU 深度休眠，页面侧的 WebSocket 心跳与重连计时器才能继续跑到后台。
 *
 * 职责边界（**故意只做保活，不搬 WebSocket**）：
 * - 服务不持有连接对象、不解析协议、不感知会话状态；连接完全归页面 JS 管。
 * - 页面在会话就绪时用 `window.QidiBackground.start()` 拉起本服务，
 *   用户主动断开时 `stop()` 关掉它；**网络抖动/重连期间不 stop**——
 *   服务常驻，页面自己在后台重连。
 * - `START_NOT_STICKY`：进程被系统杀死后**不**自动重建服务，否则会出现
 *   "通知栏写着已连接、实际没有任何连接"的假状态（是否恢复由页面决定）。
 *
 * 通知：渠道 `qidi_connection`，常驻、静音、低优先级；点击回到 [MainActivity]。
 * 不新增图片资源（小图标复用现有单色 vector `ic_launcher_foreground`）。
 * 不申请 `POST_NOTIFICATIONS`：前台服务通知无需运行时授权，用户折叠/隐藏通知栏
 * 也不影响服务与被保活的进程。
 */
class ConnectionService : Service() {

    // 电源锁：onStartCommand 获取，onDestroy 释放（服务生命周期内唯一持有者）
    private var wakeLock: PowerManager.WakeLock? = null

    // ------------------------------------------------------------ 生命周期

    /** 非绑定服务：不提供 Binder。 */
    override fun onBind(intent: Intent?): IBinder? = null

    override fun onCreate() {
        super.onCreate()
        createNotificationChannel()
    }

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        // 必须先在 5 秒限制内 startForeground，再拿 WakeLock：
        // 只持锁而没有前台通知的服务会被系统当作后台耗电直接杀掉。
        if (!goForeground()) {
            // 前台化失败（权限被 ROM 收回 / 后台启动限制等）：不留无通知的持锁服务。
            releaseWakeLock()
            stopSelf()
            return START_NOT_STICKY
        }
        acquireWakeLock()
        // 进程被杀后不自动重生：避免"通知说有连接、实际没有"的虚假恢复。
        return START_NOT_STICKY
    }

    override fun onDestroy() {
        // 先释放电源锁再撤通知：任何退出路径（stopService / 页面 stop() / stopSelf）
        // 都不会留下锁或通知残留。
        releaseWakeLock()
        ServiceCompat.stopForeground(this, ServiceCompat.STOP_FOREGROUND_REMOVE)
        super.onDestroy()
    }

    // ------------------------------------------------------------ 前台通知

    /** 进入前台状态；返回 false 表示前台化失败，调用方应停止服务。 */
    // InlinedApi：FOREGROUND_SERVICE_TYPE_DATA_SYNC 是编译期内联的 int 常量，
    // 在 API 24~28 上读取它本身是安全的；ServiceCompat 只在 API 29+ 才把它交给系统。
    @SuppressLint("InlinedApi")
    private fun goForeground(): Boolean {
        return try {
            // ServiceCompat 按系统版本选择正确重载：
            // API 34+ → startForeground(id, notification, type)；API 29~33 带 type；
            // 更低版本忽略 type。type 与 Manifest 的 foregroundServiceType="dataSync" 一致。
            ServiceCompat.startForeground(
                this,
                NOTIFICATION_ID,
                buildNotification(),
                ServiceInfo.FOREGROUND_SERVICE_TYPE_DATA_SYNC
            )
            true
        } catch (e: Throwable) {
            // SecurityException（权限缺失）/ ForegroundServiceStartNotAllowedException
            // （后台启动限制）等一律降级为"服务退出"，绝不崩溃。
            false
        }
    }

    private fun buildNotification(): Notification {
        // 点击通知回到唯一 Activity；已在栈里时复用实例（launchMode=singleTop）。
        val contentIntent = PendingIntent.getActivity(
            this,
            NOTIFICATION_ID,
            Intent(this, MainActivity::class.java).apply {
                flags = Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_SINGLE_TOP
            },
            PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE
        )

        return NotificationCompat.Builder(this, CHANNEL_ID)
            // 复用现有单色 vector 图标，不新增图片资源
            .setSmallIcon(R.drawable.ic_launcher_foreground)
            .setContentTitle(NOTIFICATION_TITLE)
            .setContentText(NOTIFICATION_TEXT)
            .setContentIntent(contentIntent)
            // 常驻、静音、不显示时间：用户看得到"在保活"，但不被打扰
            .setOngoing(true)
            .setSilent(true)
            .setShowWhen(false)
            .setCategory(NotificationCompat.CATEGORY_SERVICE)
            .setPriority(NotificationCompat.PRIORITY_LOW)
            .setVisibility(NotificationCompat.VISIBILITY_PUBLIC)
            .setForegroundServiceBehavior(NotificationCompat.FOREGROUND_SERVICE_IMMEDIATE)
            .build()
    }

    private fun createNotificationChannel() {
        // 通知渠道仅 Android 8.0（API 26）起存在
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.O) return
        val manager = getSystemService(Context.NOTIFICATION_SERVICE) as? NotificationManager ?: return
        if (manager.getNotificationChannel(CHANNEL_ID) != null) return

        val channel = NotificationChannel(
            CHANNEL_ID,
            CHANNEL_NAME,
            // LOW：无声音、无横幅，但可以常驻（前台服务通知的最小合理重要性）
            NotificationManager.IMPORTANCE_LOW
        ).apply {
            description = CHANNEL_DESCRIPTION
            setShowBadge(false)
            lockscreenVisibility = Notification.VISIBILITY_PUBLIC
        }
        manager.createNotificationChannel(channel)
    }

    // ------------------------------------------------------------ 电源锁

    /**
     * 获取 PARTIAL_WAKE_LOCK（只锁 CPU，不亮屏）。
     *
     * 不设超时是**故意的**：锁的生命周期严格等于服务生命周期（onDestroy 必释放），
     * 服务由页面 start()/stop() 与 Activity.onDestroy 显式控制；
     * 设超时会在长会话里静默掉锁，等于保活失效。
     */
    @SuppressLint("WakelockTimeout")
    private fun acquireWakeLock() {
        if (wakeLock?.isHeld == true) return

        val powerManager = getSystemService(Context.POWER_SERVICE) as? PowerManager ?: return
        val lock = powerManager.newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, WAKE_LOCK_TAG).apply {
            // 非引用计数：重复 acquire / release 不会因计数不匹配而泄漏
            setReferenceCounted(false)
        }

        try {
            lock.acquire()
        } catch (e: Throwable) {
            // SecurityException / ROM 限流：降级为"只有前台通知"，不崩溃
            return
        }
        wakeLock = lock
    }

    private fun releaseWakeLock() {
        val lock = wakeLock ?: return
        wakeLock = null
        try {
            if (lock.isHeld) lock.release()
        } catch (e: Throwable) {
            // 已被系统回收（isHeld 与真实状态存在竞态）：忽略
        }
    }

    companion object {
        /** 通知渠道 id（规格冻结值，勿改）。 */
        private const val CHANNEL_ID = "qidi_connection"

        private const val CHANNEL_NAME = "连接保活"
        private const val CHANNEL_DESCRIPTION = "在与电脑会话保持连接时显示"

        /** 前台服务通知 id（固定值：重复 start 只更新同一条通知）。 */
        private const val NOTIFICATION_ID = 1

        /** 通知文案（规格冻结值，勿改）。 */
        private const val NOTIFICATION_TITLE = "QIDI 已连接"
        private const val NOTIFICATION_TEXT = "手机端正在保持与电脑会话的连接"

        /** WakeLock 标签，便于在 `dumpsys power` 中定位。 */
        private const val WAKE_LOCK_TAG = "qidi:connection"

        /**
         * 启动（或复用）保活服务。
         *
         * 需在主线程、且应用处于前台时调用：Android 12+ 起后台启动前台服务受限；
         * 页面 `start()` 的调用时机（会话就绪）都在前台。
         */
        fun start(context: Context) {
            // API 26+ 走 startForegroundService（8.0 前等价 startService），
            // 服务须在 5 秒内 startForeground —— 见 onStartCommand。
            ContextCompat.startForegroundService(
                context,
                Intent(context, ConnectionService::class.java)
            )
        }

        /**
         * 停止保活服务：`stopService` 触发 [onDestroy]，释放 WakeLock 并撤掉通知。
         * 服务本就没跑时是空操作（不会"启动一下再停"）。
         */
        fun stop(context: Context) {
            context.stopService(Intent(context, ConnectionService::class.java))
        }
    }
}
