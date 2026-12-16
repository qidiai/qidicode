# UX-2.4 — WebChromeClient 文件选择与录音权限

- 日期：2026-12-06
- 状态：Implemented（WebChrome 文件选择/录音权限桥已完成并通过构建 lint）
- 目标：修复真机“图片按钮无反应”和“发语音权限失败”。
- 根因：
  - 文件输入框需要 `WebChromeClient.onShowFileChooser` 转发到系统 `ACTION_GET_CONTENT`。
  - `getUserMedia` 需要 `WebChromeClient.onPermissionRequest` 放行 `RESOURCE_AUDIO_CAPTURE`。

## 1. 行为

1. `MainActivity` 设置 `WebChromeClient`：
   - `onPermissionRequest`：App 已持有 `RECORD_AUDIO` 时 grant `RESOURCE_AUDIO_CAPTURE`，否则 deny；主线程执行。
   - `onShowFileChooser`：启动 `ACTION_GET_CONTENT`，`type="image/*"`，`CATEGORY_OPENABLE`，`EXTRA_ALLOW_MULTIPLE=true`；回调 `ValueCallback<Array<Uri>>`。
2. 文件选择结果：
   - 单选取 `data.data`；
   - 多选取 `data.clipData`；
   - 取消/异常回调 null；
   - 新选择到来时先取消旧 callback，避免泄漏。
3. 不修改 mobile/、Rust、后台服务。
4. README 更新真机验证步骤。

## 2. 验收

- [ ] `assembleDebug` / `lintDebug` 通过。
- [ ] 点击图片按钮打开系统文件选择器。
- [ ] 选择图片后回到 App，附件缩略图出现。
- [ ] 发语音按住录音出现 recording 条，不再报权限失败。
- [ ] 取消文件选择/拒绝权限不崩溃。
