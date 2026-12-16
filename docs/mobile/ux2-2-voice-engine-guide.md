# UX-2.2 — 系统语音引擎授权引导

- 日期：2026-12-05
- 状态：Frozen interface for implementation
- 目标：系统语音引擎需要授权/隐私协议时，App 先给引导与设置入口，不再只弹系统 toast。
- 非目标：修改系统语音引擎、绕过其授权、更换识别引擎。

## 1. 行为

1. `SharedPreferences("qidi_voice")` 保存 `engine_ready`，默认 false。
2. 麦克风权限已授予后，启动识别器前调用 `maybeShowVoiceEngineGuide()`：
   - `engine_ready=true` → 直接启动。
   - false → 弹 App 内 AlertDialog：
     - 标题：“首次使用语音输入”
     - 正文：“系统语音引擎可能要求登录或授权。点击继续会打开语音输入；若系统提示需要授权，请允许。”
     - positive：“继续语音输入” → 启动识别器
     - neutral：“语音引擎设置” → 打开系统语音引擎的 App 详情设置页
     - negative：“取消” → 回调页面错误
3. 识别成功返回非空文字时，写 `engine_ready=true`，以后不再弹引导。
4. 取消/错误不写 ready，下次点击仍显示引导。
5. `openVoiceEngineSettings()`：
   - 通过 `PackageManager.queryIntentServices(RecognitionService.ACTION_SERVICE)` 解析引擎包名。
   - 有包名 → `Settings.ACTION_APPLICATION_DETAILS_SETTINGS`。
   - 无包名 → `Settings.ACTION_SETTINGS` 并 toast。
6. 防连点；Activity 销毁 dismiss；所有取消/错误路径回调页面，避免麦克风卡死。

## 2. 改动范围

- `MainActivity.kt`
- `android/README.md`

不改 Manifest 权限、mobile/、后台服务。

## 3. 验收

- [ ] `assembleDebug` / `lintDebug` 通过。
- [ ] `engine_ready=false` 时点击麦克风先出现引导弹窗。
- [ ] “继续语音输入”调起系统识别器。
- [ ] “语音引擎设置”打开引擎 App 详情页。
- [ ] 识别成功后 ready=true，后续直接识别。
- [ ] 取消不写 ready，下次仍引导。
- [ ] 真机实测。
