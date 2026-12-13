# 代码图索引去重与 container 出栈修复

日期：2026-12-13
状态：点名案例已修复；`mod tests` 边界漂移残留，待另开 P2
优先级：P1（精度缺陷；省 token 主收益不受影响，但精确导航前必须修）

## 背景

`code-intel` 子代理实测 `symbol_outline` 时发现：

- 某文件返回 188 条符号，但唯一 `(name, line)` 只有 113 条，75 组重复；
- `mod.rs:54` 的一行空 `impl` 闭合后，后续 67/80/120/194/452 行的顶层定义被错误标成该 impl 的成员；
- 位置行号本身正确，重复与归属错误来自工具侧。

### 实测复核（2026-12-13，新进程 code-intel）

目标文件：`crates/codegen/cf-tools/src/implementations/qidi_build/symbols/mod.rs`

- `symbol_outline limit=300` 自报 **188 symbols**，逐行统计也是 188；
- 唯一 `(name,line)` = **113**，重复组 = **75**，每组恰好 2 行；
- 75 个重复全部是**嵌套 `fn`**：impl 内方法 62 个 + `mod tests` 内 fn 13 个；顶层 `fn` 和嵌套 `struct/const/type/mod` 不重复；
- 第 54 行 `impl cf_tool_runtime::ToolOutput for SymbolToolOutput {}` 后，67/80/120/194/452 等 **11 行**的 container 全部被错标成该空 impl；
- 另有 784–892、915–933 两段 container 漂移（`mod tests` 闭合后仍粘滞）。

## 根因

### 1. 索引写入未去重

`crates/codegen/cf-codebase-graph/src/manager/builder.rs:471-487`

Tree-sitter query 的多个 pattern 会命中同一个定义，代码对每个 match 直接 `definitions.push(...)`，没有按 `(name, line)` 去重。重复发生在索引写入侧，不是 `render_outline`。

### 2. 一行空容器被误判为外层

`crates/codegen/cf-tools/src/implementations/symbols/infer.rs:160-164`

`find_container_label` 先判断当前行是否以 `impl` / `trait` / `mod` 开头，再统计大括号。遇到：

```rust
impl Foo {}
```

`depth` 仍为 0，于是返回 `impl Foo` 作为后续定义的容器；实际上这一行的 `{` 和 `}` 已经抵消，不包含任何后续定义。`mod foo;` 也有同类误判。

## 修复

### A. 索引写入去重

在 `builder.rs` 的 query 扫描结果写入 `FileSymbols` 之前，对 `definitions` 和 `references` 按 `(name, line)` 排序并去重：

```rust
definitions.sort_unstable_by(|a, b| (a.line, &a.name).cmp(&(b.line, &b.name)));
definitions.dedup_by(|a, b| a.line == b.line && a.name == b.name);
```

同样处理 `references`。去重放在单文件结果落地前，避免污染索引、`symbol_find` 与 `symbol_outline`。

### B. container 只在净开括号时成立

在 `infer.rs` 增加净括号判断：只有当前行 `{` 数量大于 `}` 数量时，才把它当作容器开头。可新增：

```rust
fn line_has_unmatched_open_brace(line: &str) -> bool {
    let opens = line.chars().filter(|c| *c == '{').count();
    let closes = line.chars().filter(|c| *c == '}').count();
    opens > closes
}
```

`container_label_from_line` 或 `find_container_label` 在返回 label 前要求该条件成立。保留现有“注释/属性不打开容器”的规则。

## 测试

1. `infer.rs`：新增一行空 `impl Foo {}`，其后放顶层 `pub fn top()`；断言 `find_container_label` 返回 `None`。
2. `infer.rs`：`mod foo;` 不产生容器 label。
3. `builder.rs`：构造会触发重复 query 匹配的源文件，断言 `definitions` 中 `(name, line)` 唯一。
4. 集成：对实测文件重跑 `symbol_outline`，确认总行数等于唯一记录数；检查 67/80/120/194/452 行的 container 为文件 stem。
5. 回归：`cargo test -p cf-codebase-graph --lib`、`cargo test -p cf-tools --lib symbols`。

## 验收

- `symbol_outline` 不再输出同名同行重复行；
- 一行空 `impl` / `mod foo;` 不再污染后续顶层定义的 container；
- 现有 symbols / graph 测试全绿；
- 不改变 `symbol_references` / `symbol_implementations` 的近似语义。

## 验收结果（2026-12-13）

已由唯一编码手实施，并由指挥官独立复跑：

- `cf-codebase-graph`：55 passed / 0 failed（含去重反空转测试）；
- `cf-tools infer`：12 passed / 0 failed；
- `cf-tools symbols`：53 passed / 0 failed；
- `cf-workspace symbol_backend`：11 passed / 0 failed；
- 全新临时 git 工作区 + 全新索引，`symbol_outline mod.rs`：
  - 返回 **113** 行、唯一 **113**、重复组 **0**；
  - 67/80/120/194/452 行 container 全部为 `mod`（正确）。

**残留（不假装全绿）**：`mod tests` 在 907 行闭合后，915/918/921/925/929/933 六行仍被标成 `mod tests`。新根因是 `find_container_label` 的向上大括号扫描把测试字符串字面量里的 `{}` 也计入 depth，导致闭合边界错位。该项应另开 P2：把扫描改成字符串/注释感知，或直接使用 tree-sitter AST 求容器。

## 附加观察（建议另开 P2，不纳入本次验收）

`symbol_references "SymbolOutlineTool"` 只报 **2** 个引用位点，而 `grep` 至少有 **14** 个非定义位点（含 `cf-agent/src/builder.rs:758`、`cf-shell/src/agent/subagent/mod.rs:1800`、同文件多处构造/测试）。该工具本身标 `[approximate]`，但 2 vs 14 的漏报幅度已不适合用于判断引用面。建议单开一项：查 references 索引的采集范围（是否只覆盖部分 query / 命名空间），或在结果中明确报“仅命中 X 个近似位点，不代表完整引用集”。

## 非目标

- 不实现语义级调用图；
- 不改 `symbol_outline` 的表格格式；
- 不处理 LSP 写操作（见 `2026-12-13-lsp-write-ops-spec.md`）。
