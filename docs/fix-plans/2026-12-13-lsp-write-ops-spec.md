# LSP 写操作能力补齐方案（rename / replace_symbol / call hierarchy）

> 日期：2026-12-13
> 范围：QIDI Code（`G:\qidicode`）
> 目标：对齐 ADM 的 `lsp_rename`、`lsp_replace_symbol`、`lsp_call_hierarchy`，补齐"写操作类 LSP"与"调用层级"。
> 前置：`docs/fix-plans/2026-11-21-lsp-defects-fix.md`（Phase 0，D1 500ms 税/drain 早退）应先落地，否则写操作每次都吃延迟税。

---

## 0. 结论摘要

- **协议层无需自研**：`async-lsp 0.2.4` 已生成 `rename`(gen:53)、`prepare_rename`(54)、`prepare_call_hierarchy`(14)、`incoming_calls`(15)、`outgoing_calls`(16)，均在 Client→Server 块，`impl_server_socket!(ServerSocket)` 已把它们实现在 `ServerSocket` 上。
- **真正的缺口**在三处：① 工具层只能拿到 `Arc<dyn LspBackend>`，而该 trait 无法返回 `WorkspaceEdit`；② 仓库没有 LSP `(line,character)→字节偏移` 的应用器（UTF-16/CRLF/BOM）；③ 写操作需要独立的工具、权限、原子性与边界校验。
- **分期落地**：一期只读（call hierarchy + prepareRename，风险最低）；二期 rename（写）；三期 replace_symbol。

工作量：一期 ≈1 天；二期 ≈3–4 天；三期 ≈1.5–2 天；测试/文档 ≈1–2 天。**合计约 6.5–9 人天。**

---

## 1. 现状（代码实证）

| 事实 | 位置 |
|---|---|
| 操作枚举仅 6 个只读操作 | `cf-tools/src/implementations/lsp/types.rs`（`LspOperation`） |
| 分发路由 match 各操作 | `lsp/dispatch.rs` `dispatch_on_sockets()`（≈372 行） |
| 工具层注入的是 `Arc<dyn LspBackend>` | `cf-agent/src/builder.rs:454` `with_lsp` |
| `LspBackend` 只有 dispatch/drain/notify/read_diagnostics | `lsp/types.rs`（trait） |
| `dispatch` 只返回 `LspToolResult{text,is_error}` | `lsp/types.rs` |
| 真实实现 | `impl super::LspBackend for LspBackendAdapter`（`dispatch.rs:136`） |
| 测试替身实现（会被 trait 变更影响） | `reminders/lsp_diagnostics.rs:163` `RecordingBackend` |
| LSP 工具注册点 | `cf-agent/src/builder.rs:745`（`self.lsp.is_some()` 时注册） |
| `ToolKind::Lsp` 映射（权限名单语义） | `builder.rs:2107` `claude_tool_kind("LSP") → ToolKind::Lsp` |
| `:write` 后缀会抑制默认写工具注入 | `builder.rs:787` `has_write_tool` |
| 诊断闭环 | `dispatch.rs:207` `drain_diagnostics`；`dispatch.rs:217` `notify_file_changed` |
| 客户端能力声明（现只有 definition/references/hover） | `lsp/client.rs` `client_capabilities()` |
| 服务器能力仅被 log，未保存 | `lsp/client.rs:221-228` |

---

## 2. 目标拆解

| 能力 | 是否需要写盘 | 建议归属 |
|---|---|---|
| `textDocument/prepareRename`（能否改、可改范围） | 否 | 现 `lsp` 工具（只读）新增 operation |
| `callHierarchy`（prepare + incoming/outgoing） | 否 | 现 `lsp` 工具（只读）新增 operation |
| `textDocument/rename` → WorkspaceEdit 应用 | **是** | 新写工具 `rename_symbol` |
| 按符号整段替换 | **是** | 新写工具 `replace_symbol` |

---

## 3. 一期：只读扩展（call hierarchy + prepareRename）

### 3.1 类型
`lsp/types.rs`：
```rust
pub enum LspOperation {
    // ...existing...
    PrepareRename,
    CallHierarchy,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum CallDirection { Incoming, Outgoing }

pub struct LspToolInput {
    // ...existing...
    #[serde(default)] pub direction: Option<CallDirection>,
}
```
`Display` 同步补 `prepareRename` / `callHierarchy`。

### 3.2 分发
`lsp/dispatch.rs` `dispatch_on_sockets()` 增加：
```rust
LspOperation::PrepareRename => dispatch_prepare_rename(input, &mut socket).await,
LspOperation::CallHierarchy => dispatch_call_hierarchy(input, &mut socket).await,
```
- `dispatch_prepare_rename`：`require_position()` → `socket.prepare_rename(PrepareRenameParams{ text_document_position, work_done_progress_params, partial_result_params })`。
  - 处理 4 种返回：`Range` / `RangeWithPlaceholder` / `DefaultBehavior` / `None`（None → 返回"该符号不可重命名"）。
- `dispatch_call_hierarchy`：先 `socket.prepare_call_hierarchy(CallHierarchyPrepareParams{...})` 取 `Vec<CallHierarchyItem>`（保留 `data`），再按 `direction` 调 `socket.incoming_calls(...)` / `socket.outgoing_calls(...)`，格式化为带层级的文本（深度/条数上限，例如 3 层/200 条）。

### 3.3 工具描述
`qidi_build/lsp/mod.rs` 的 `description_template` 补两个 operation 说明。

### 3.4 验收
- 用 pyright（`~/.qidi/lsp.json`，本次已建）对 `_lsptest` 项目实测：`prepareRename` 返回可改范围；`callHierarchy` 能列出 `describe→balance` 之类调用关系。
- `cargo test -p cf-tools --lib lsp::` 全绿；不改 trait、不写盘。

### 3.5 一期实施结果（2026-12-14）

已实现：

- `LspOperation::{PrepareRename, CallHierarchy}` 与 `CallDirection`；
- `prepareRename` 四态输出；`callHierarchy` 支持 incoming/outgoing，默认 incoming；
- 有界 BFS：深度 3、全局 200 节点、50 次请求，按 `(uri, range)` 去重防环，保留 `data`；
- 客户端声明 `rename.prepare_support` 与 `call_hierarchy`；
- mock LSP 覆盖四态、incoming/outgoing、缺省方向、空结果与循环；
- `cargo test -p cf-tools --lib lsp::`：39 passed / 0 failed / 1 ignored（既有真实 tsserver E2E）。

未验证/限制：

- pyright + `_lsptest` 真实 E2E 未执行（`_lsptest` 仍不存在）；真实 server 的 capability 与返回形态仅由 mock 覆盖。
- `prepareCallHierarchy` 若返回多个根，当前只取第一个；未做多根合并或显式提示。
- 到达第 3 层时统一标注“已截断”，即使该层节点实际是叶子；属于保守提示，不额外发请求。
- server capabilities 尚未保存/门控；二期写操作前再补。

---

## 4. 二期：WorkspaceEdit 应用器（核心，新文件）

新建 `cf-tools/src/implementations/lsp/workspace_edit.rs`。

### 4.1 与协议解耦的内部结构
```rust
pub struct WorkspaceEditPlan { pub files: Vec<FileEditPlan> }
pub struct FileEditPlan { pub path: PathBuf, pub edits: Vec<TextEditSpec> }
pub struct TextEditSpec { pub start: Position, pub end: Position, pub new_text: String } // Position{line,character} 0-based UTF-16
pub struct ApplyReport { pub files: Vec<String>, pub changed_edits: usize }
pub enum ApplyError { OutsideWorkspace(String), OutOfBounds(String), Overlap(String), BadEncoding(String), Io(String) }
```

### 4.2 关键算法（必须正确）
1. **路径边界**：`path.canonicalize()` 后必须 `starts_with(root.canonicalize())`；拒绝 workspace 外、拒绝符号链接逃逸。
2. **读取与编码**：按字节读取；检测 UTF-8 BOM（保留）；非 UTF-8 直接拒绝（BadEncoding），不做有损替换。
3. **换行处理**：识别 `\r\n`、`\n`、`\r` 三种行尾，建立"行号→行起始字节偏移"；LSP 的 `character` 以 **UTF-16 code unit** 计，不含行尾。
4. **位置换算**：`(line, char)` → 字节偏移：行起始 + 遍历该行 `encode_utf16()` 得到 `char` 个 code unit 对应的字节位置；越界报 `OutOfBounds`。
5. **校验**：`start<=end`、同一文件编辑不重叠；越界/重叠报错。
6. **应用**：按起始位置**倒序**替换，避免偏移漂移。
7. **写盘**：保留原 BOM 与换行风格；先全部校验通过再写；任一文件写失败则用内存备份**回滚**已写文件（原子性）。
8. **返回** `ApplyReport`。

### 4.3 通知与诊断
应用成功后，对每个改动文件：
```rust
backend.notify_file_changed(&path, &new_content).await;
```
随后 `drain_diagnostics(timeout)`，把新增 ERROR/WARNING 附在工具输出末尾（自纠闭环）。
> 待确认：`manager.notify_file_changed` 对"未打开文档"的行为；若不会自动 didOpen，则先 open 再 notify（参考 `read_diagnostics` 的 open 路径）。

### 4.4 单测（纯函数，无 LSP）
- ASCII / 中文 / emoji 的 UTF-16 偏移；
- `\n` / `\r\n` / `\r`；
- 带/不带 BOM；
- 同文件多编辑倒序、重叠拒绝、越界拒绝；
- workspace 外路径、符号链接逃逸拒绝；
- 写入失败回滚。

---

## 5. 二期：rename_symbol 写工具

### 5.1 先扩展 LspBackend（带默认实现，避免破测试替身）
`lsp/types.rs`：
```rust
#[async_trait]
pub trait LspBackend {
    // ...existing...
    /// Returns None when the server produced no edit; Err for unsupported/failed.
    async fn rename_edit(
        &self, _file: &Path, _line: u32, _character: u32, _new_name: &str,
    ) -> Result<Option<WorkspaceEditPlan>, String> {
        Err("rename is not supported by this LSP backend".into())
    }
}
```
- 默认实现保证 `RecordingBackend` 等测试替身无需改动。
- `LspBackendAdapter` 实现：`socket_for_file` → `RenameParams` → `timed_request(socket.rename(params))` → `WorkspaceEditPlan::from_lsp`。
- 能力门控：保存 `InitializeResult.capabilities.rename_provider`，为 `None` 时直接返回可读错误。

### 5.2 新工具
`qidi_build/rename_symbol/mod.rs`：
```rust
pub struct RenameSymbolTool;  // id: qidi_build:rename_symbol（不要以 :write 结尾）
```
- Args：`file_path, line, character, new_name`。
- `capabilities()`：`is_read_only: false`，`tool_scope: Some(ToolScope::Write)`。
- `ToolKind`：`Edit`（**不要用 Lsp**，否则"允许 LSP"会连带授权写操作）。
- `run()`：
  1. 取 `Arc<dyn LspBackend>`（同 `lsp` 工具的 `shared_resources` 方式）；
  2. 可选先 `prepare_rename` 校验；
  3. `rename_edit(...)` → `WorkspaceEditPlan`；
  4. `apply_workspace_edit(root, plan)`；
  5. 逐文件 `notify_file_changed` + `drain_diagnostics`；
  6. 输出：改动文件列表 + 编辑数 + 新诊断。
- 权限：走现有写操作审批；建议**新增独立开关** `QIDI_LSP_WRITE` / `[features] lsp_write`，默认 false，与只读 `lsp_tools` 分离。

### 5.3 注册
`cf-agent/src/builder.rs:745` 附近：
```rust
if self.lsp.is_some() {
    tool_config.tools.push(LspTool);
    if self.lsp_write_enabled {           // 新 gate，默认 false
        tool_config.tools.push(RenameSymbolTool);
        // 三期：tool_config.tools.push(ReplaceSymbolTool);
    }
}
```
> 注意 `builder.rs:787`：新工具 id 不要 `ends_with(":write")`，避免抑制默认 OpenCodeWriteTool。

### 5.4 验收
- 判别用例（同名诱饵）：`models.format_amount` 改名后，`legacy.format_amount` 不动；
- 多文件（3+）一次改全，无残留引用；
- 越界/符号链接编辑被拒；
- 写失败可回滚；
- 无 rename 能力的 server 给出可读错误；
- 单测 + mock 集成测试全绿。

---

## 6. 三期：replace_symbol

### 6.1 trait 扩展（同样带默认实现）
```rust
async fn symbol_locations(&self, _symbol: &str, _file: Option<&Path>)
    -> Result<Vec<SymbolLocation>, String>
{ Err("symbol range is not supported".into()) }
```
`SymbolLocation { path, range }`。
实现：单文件用 `document_symbol`；跨仓用 `workspace_symbol` + `definition` 收敛到定义 range。

### 6.2 工具
`qidi_build/replace_symbol/mod.rs`，id `qidi_build:replace_symbol`，`ToolScope::Write`，`ToolKind::Edit`。
- Args：`symbol, new_text, file_path?`。
- 解析出唯一 `SymbolLocation`（多命中则要求用户补 `file_path`），构造单个 `TextEditSpec` 覆盖整个 symbol `range`，走同一个 `apply_workspace_edit`。
- **语义要先定清楚**：用 `DocumentSymbol.range`（含装饰器/docstring 与否随 server 不同）；跨 server 不一致时以 definition range 为准，并在输出里回显被替换的原文预览，便于核对。

### 6.3 验收
- 替换整段函数/类后语法正确、测试通过；
- 命中多个同名符号时拒绝并提供候选；
- 输出原文预览与 diff。

---

## 7. 客户端能力与门控

`lsp/client.rs`：
1. `client_capabilities()` 增补（最佳实践，非硬阻塞）：
   ```rust
   text_document.rename = Some(RenameClientCapabilities { prepare_support: Some(true), ..Default::default() });
   workspace.edit = Some(WorkspaceEditClientCapabilities { document_changes: Some(true), ..Default::default() });
   ```
2. 保存 `InitializeResult.capabilities`（至少 `rename_provider`、`call_hierarchy_provider`、`definition_provider`），供门控与友好报错。

---

## 8. 权限与安全（写操作）

- `rename_symbol` / `replace_symbol`：`is_read_only:false` + `ToolScope::Write`，默认弹审批；`--yolo` 需显式白名单。
- `ToolKind` 用 `Edit`；不要把写工具并入 `ToolKind::Lsp`。
- 路径必须落在 workspace 根内且非符号链接逃逸；非 UTF-8/越界/重叠一律拒绝。
- 多文件原子性：先校验后写，失败回滚。
- `documentChanges` 中的 `RenameFile/CreateFile/DeleteFile` **显式拒绝**（本方案不做文件级重命名）。

---

## 9. 测试与门禁

| 层级 | 内容 |
|---|---|
| 纯函数单测 | WorkspaceEdit 应用器（UTF-16/CRLF/BOM/重叠/越界/边界/回滚） |
| 分发单测 | prepareRename 四态、call hierarchy 格式化、capability=unsupported |
| mock 集成 | mock LSP 返回 WorkspaceEdit → 文件真改；rename=None；诊断回灌 |
| 借用测试替身 | `RecordingBackend` 依赖 trait 默认实现保持可编译 |
| E2E | pyright + `_lsptest` 判别用例：真符号改名、诱饵不动、`python -m unittest` 全绿 |
| 门禁 | `cargo test -p cf-tools --lib lsp::`；`cargo check --workspace`；clippy 无新增告警 |

---

## 10. 开关与文档

- 只读：沿用 `QIDI_LSP_TOOLS` / `[features] lsp_tools`。
- 写操作：新增 `QIDI_LSP_WRITE` / `[features] lsp_write`，默认 **false**。
- 文档：`cf-pager/docs/user-guide/05-configuration.md`（lsp 工具 ops + 写操作开关）、`fix-plans` 路线图补本方案链接、工具 `description_template` 更新。

---

## 11. 风险与对策

| 风险 | 对策 |
|---|---|
| UTF-16/CRLF/BOM 换算错 → 改乱文件 | 纯函数 + 属性/边界测试；先校验后写 |
| 多文件半改 | 内存备份 + 失败回滚 |
| server 不支持 rename/callHierarchy | 读取 capabilities 门控 + 可读错误 |
| 权限串权 | 写工具 `ToolKind::Edit` + 独立 `lsp_write` 开关 + 审批 |
| symlink/越界写 | canonicalize + 根目录校验 |
| 500ms 诊断税 | 依赖 Phase 0（D1）修复；写操作单独超时 |
| 未打开文档 didChange 不生效 | 先 didOpen 再 notify（验证 manager 行为） |
| 大文件/大仓 | 编辑数与文件大小上限；超限拒绝 |

---

## 12. 不在本方案范围

- 文件级 `RenameFile/CreateFile/DeleteFile` 编辑；
- code action / quick fix / refactor extract；
- semantic tokens / type hierarchy / inlay hints；
- 多根 workspace 与跨 workspace 编辑。

---

## 13. 交付顺序（建议）

1. **一期**：`PrepareRename` + `CallHierarchy`（只读，1 天，先验证价值）。
2. **二期**：`workspace_edit.rs` 应用器 + `rename_symbol`（含 trait 默认方法、能力门控、原子性；3–4 天）。
3. **三期**：`replace_symbol`（1.5–2 天）。
4. 全程：单测/mock/E2E + 文档。
