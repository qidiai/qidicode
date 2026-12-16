plugins {
    id("com.android.application")
    id("org.jetbrains.kotlin.android")
}

// ---------------------------------------------------------------------------
// release 签名材料一律来自环境变量，仓库内不保存任何 keystore / 密码。
// 缺失时 assembleRelease 必须失败（见下方 checkReleaseSigning 任务），
// 绝不静默回退到 debug 签名。
// ---------------------------------------------------------------------------
val releaseKeystorePath = System.getenv("QIDI_ANDROID_KEYSTORE_FILE")
val releaseKeystorePassword = System.getenv("QIDI_ANDROID_KEYSTORE_PASSWORD")
val releaseKeyAlias = System.getenv("QIDI_ANDROID_KEY_ALIAS")
val releaseKeyPassword = System.getenv("QIDI_ANDROID_KEY_PASSWORD")

val missingSigningEnv = mapOf(
    "QIDI_ANDROID_KEYSTORE_FILE" to releaseKeystorePath,
    "QIDI_ANDROID_KEYSTORE_PASSWORD" to releaseKeystorePassword,
    "QIDI_ANDROID_KEY_ALIAS" to releaseKeyAlias,
    "QIDI_ANDROID_KEY_PASSWORD" to releaseKeyPassword
).filterValues { it.isNullOrBlank() }.keys

val releaseKeystoreFile: File? = releaseKeystorePath
    ?.takeIf { it.isNotBlank() }
    ?.let { file(it) }

// 只有「环境变量齐全 + keystore 文件存在」时 release 才具备可签名条件
val releaseSigningReady: Boolean =
    missingSigningEnv.isEmpty() && releaseKeystoreFile != null && releaseKeystoreFile.isFile

// ---------------------------------------------------------------------------
// 版本与 commit 追溯注入（I4-B）。
// 三个值一律来自环境变量，缺省值保证 IDE / 本机直接 `./gradlew assembleDebug` 仍可构建：
//   QIDI_ANDROID_VERSION_CODE  缺省 3
//   QIDI_ANDROID_VERSION_NAME  缺省 0.3.0
//   QIDI_GIT_COMMIT            缺省 unknown（构建入口脚本会自动填 git rev-parse HEAD）
// 非法 versionCode（非正整数）直接失败，避免产出无法升级/回滚的包。
// ---------------------------------------------------------------------------
fun envOrNull(name: String): String? =
    System.getenv(name)?.trim()?.takeIf { it.isNotEmpty() }

val qidiVersionCodeRaw = envOrNull("QIDI_ANDROID_VERSION_CODE")
val qidiVersionCode: Int = qidiVersionCodeRaw
    ?.let {
        it.toIntOrNull() ?: throw GradleException(
            "QIDI_ANDROID_VERSION_CODE 必须是正整数，当前值：\"$it\""
        )
    }
    ?.also { require(it > 0) { "QIDI_ANDROID_VERSION_CODE 必须 > 0，当前值：$it" } }
    ?: 3

val qidiVersionName: String = envOrNull("QIDI_ANDROID_VERSION_NAME") ?: "0.3.0"

val qidiGitCommit: String = envOrNull("QIDI_GIT_COMMIT") ?: "unknown"

// 转义后嵌入 Java 字符串字面量（commit 通常为 hex，这里只是防御性处理）
val qidiGitCommitLiteral: String =
    qidiGitCommit.replace("\\", "\\\\").replace("\"", "\\\"").replace("\n", "")

android {
    namespace = "com.qidicode.remote"
    compileSdk = 35

    defaultConfig {
        applicationId = "com.qidicode.remote"
        minSdk = 24
        targetSdk = 35
        versionCode = qidiVersionCode
        versionName = qidiVersionName

        // 让 APK 可反查构建来源：BuildConfig.GIT_COMMIT（见 tools/deploy/android/build-apk-linux.sh
        // 与 .github/workflows/android-apk.yml 的注入逻辑）
        buildConfigField("String", "GIT_COMMIT", "\"$qidiGitCommitLiteral\"")
    }

    signingConfigs {
        if (releaseSigningReady) {
            create("release") {
                storeFile = releaseKeystoreFile
                storePassword = releaseKeystorePassword
                keyAlias = releaseKeyAlias
                keyPassword = releaseKeyPassword
            }
        }
    }

    buildTypes {
        release {
            // 不混淆/不删减（壳工程体量小，保持可调试可读）
            isMinifyEnabled = false
            proguardFiles(
                getDefaultProguardFile("proguard-android-optimize.txt"),
                "proguard-rules.pro"
            )
            // 未提供签名环境时为 null —— 由此构建出的 APK 不会被当成可分发产物，
            // 且 assembleRelease 已被 checkReleaseSigning 拦住（不会走到这一步）。
            signingConfig = if (releaseSigningReady) signingConfigs.getByName("release") else null
        }
        debug {
            isMinifyEnabled = false
            // 不覆盖 signingConfig：debug 继续使用 AGP 默认的 debug signing
        }
    }

    buildFeatures {
        // MainActivity 依赖 BuildConfig.DEBUG 区分 release/debug 的混合内容策略
        buildConfig = true
    }

    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }

    kotlinOptions {
        jvmTarget = "17"
    }

    // 关键：APK 内 assets 直接引用仓库中的 mobile/ 目录（不拷贝，单一事实源）。
    // 打包后 APK 内的 assets/ 即为 mobile/ 下的文件（index.html / app.js / style.css / README.md）。
    // 注意：srcDir 相对路径以模块目录（android/app/）为基准，故必须用 rootProject 定位仓库根。
    sourceSets {
        getByName("main") {
            assets.srcDir(rootProject.file("../mobile"))
        }
    }
}

// ---------------------------------------------------------------------------
// release 签名前置校验：缺环境变量 / keystore 不存在时给出明确错误并中断构建。
// ---------------------------------------------------------------------------
val checkReleaseSigning by tasks.registering {
    group = "verification"
    description = "校验 release 签名环境变量与 keystore 文件，缺失则中断构建"

    doLast {
        if (missingSigningEnv.isNotEmpty()) {
            throw GradleException(
                "release 签名环境变量缺失：${missingSigningEnv.joinToString(", ")}。" +
                    " 请设置 QIDI_ANDROID_KEYSTORE_FILE / QIDI_ANDROID_KEYSTORE_PASSWORD /" +
                    " QIDI_ANDROID_KEY_ALIAS / QIDI_ANDROID_KEY_PASSWORD 后再执行 release 构建；" +
                    " 本工程不会回退到 debug 签名。"
            )
        }
        val keystore = releaseKeystoreFile
        if (keystore == null || !keystore.isFile) {
            throw GradleException(
                "QIDI_ANDROID_KEYSTORE_FILE 指向的 keystore 文件不存在或不可读：" +
                    "${releaseKeystorePath}。release 构建需要有效的 keystore，不会回退到 debug 签名。"
            )
        }
    }
}

tasks.matching {
    it.name == "assembleRelease" || it.name == "bundleRelease" || it.name == "packageRelease"
}.configureEach {
    dependsOn(checkReleaseSigning)
}

dependencies {
    implementation("androidx.appcompat:appcompat:1.7.0")
    implementation("androidx.webkit:webkit:1.12.1")
    implementation("androidx.activity:activity-ktx:1.9.3")
    implementation("androidx.core:core-ktx:1.15.0")
}