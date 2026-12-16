# UX-2.1 — 语音麦克风权限引导

- 日期：2026-12-05
- 状态：Implemented（权限说明/运行时授权/设置跳转已完成）
- 目标：点击语音输入时，如缺少麦克风权限，App 内弹出说明与操作，不要求用户自己去系统里找。
- 非目标：修改语音识别逻辑、图片、后台保活。

## 1. 行为

1. Manifest 增加 `RECORD_AUDIO`。
2. `startVoiceRecognition()` 先检查权限：
   - 已授予 → 直接调起识别器。
   - 未授予 → 弹 App 内 AlertDialog：
     - 标题：“需要麦克风权限”
     - 正文：“用于把你说的话转成文字。不会保存或上传录音。”
     -  positive：“允许并继续” → 请求运行时权限
     - negative：“取消” → 回调页面“未授予麦克风权限”
3. 权限请求结果：
   -  granted → 继续调起识别器。
   - denied → 弹设置引导 AlertDialog：
     - 标题：“麦克风权限未开启”
     - 正文：“请在系统设置中允许 QIDI 使用麦克风，然后返回重试。”
     - positive：“去设置” → `Settings.ACTION_APPLICATION_DETAILS_SETTINGS`
     - negative：“取消” → 回调页面错误。
4. 用户从设置返回后，下次点击麦克风重新检查权限。
5. 防止连点重复弹窗；Activity 销毁时 dismiss。

## 2. 改动范围

- `android/app/src/main/java/com/qidicode/remote/MainActivity.kt`
- `android/app/src/main/AndroidManifest.xml`
- `android/README.md`

不改 `mobile/`、Rust、后台服务。

## 3. 验收

- [ ] `assembleDebug` / `lintDebug` 通过。
- [ ] 未授权点击麦克风出现 App 内说明弹窗。
- [ ] “允许并继续”触发系统权限请求；授权后调起识别器。
- [ ] 拒绝后出现“去设置”弹窗；点击进入本 App 系统设置页。
- [ ] 取消不崩溃、不卡 recording。
- [ ] 真机实测上述路径。
