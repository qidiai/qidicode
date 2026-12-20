# 磁盘预算与清理规范

> 目标：在 C / G 盘各保留 ≥ 80 GB 可用空间，避免 `target/`、旧二进制和临时下载挤爆系统盘。
> 原则：**先审计、后清理；只删明确归属的产物；不递归扫 `sessions/`、`target/tmp/` 用户草稿。**

## 1. 审计入口

| 平台 | 命令 |
|---|---|
| Windows (PowerShell) | `pwsh -File tools/ops/disk-audit.ps1`（加 `-Deep` 递归统计 target/cargo，较慢） |
| Linux / Git Bash | `bash tools/ops/disk-audit.sh`（`AUDIT_DEEP=1` 额外统计 cargo/target 体积） |

脚本只读，输出：

- 各盘可用空间（低于 `MinFreeGb` / `MIN_FREE_GB`，默认 80 GB → `[LOW]` 并 exit 1）
- `target/release/qidi.exe.*` 旧二进制备份数量与体积（超过 2 个 → 告警）
- `target/tmp/*/target` 残留 worktree 构建目录（仅提示，不自动删）
- `~/.qidi/downloads/*.tmp` 更新临时文件（有则告警）
- `~/.qidi/logs/unified.jsonl`、`~/.cargo/registry`、`target/` 体积

## 2. 清理规则

### 允许直接清理（低风险）

1. **旧 exe 备份**：`target/release/qidi.exe.{bak,new,old,pre}-*` 只保留最近 2 个（当前运行版本 + 上一个回滚版本），其余删除。
2. **更新临时文件**：`~/.qidi/downloads/*.tmp`，确认没有 `qidi update` 在跑后再删。
3. **已合并的临时 worktree**：先 `git worktree list`、列出目录内容，再 `git worktree remove <path>`；其 `target/` 一并回收。

### 需要先列内容、再精准清理

4. **cargo 产物**：优先 `cargo clean -p <crate>`；需要按时间清理时用 `cargo sweep --time <days>`（先 `--dry-run`）。
5. **热 target**：`C:\qidi-cfshell-test` 等专用 target 低于约 20 GB 时先清 `incremental/`，不动 `deps/`。
6. **worktree target**：`target/tmp/*/target` 逐个确认归属；`cargo clean` 会销毁整个 `target/`，清理前确认无 cargo 在跑。

### 禁止

- 不在仓库根新建散文件/散目录。
- 不递归删 `target/tmp/`（可能含用户脚本、草稿、沙箱、备份）。
- 不杀未知进程；不清理 `sessions/` 或用户正在用的 worktree。

## 3. 台式机 Linux 额外清单

```bash
df -h
du -xh --max-depth=1 / 2>/dev/null | sort -h | tail -15
journalctl --disk-usage
sudo journalctl --vacuum-size=500M        # 确认后再执行
sudo apt-get clean && sudo apt-get autoremove --purge
docker system df                          # 有 docker 时
docker system prune -a --volumes          # 确认后再执行
du -sh ~/.cargo/registry ~/.cargo/git ~/.cache
```

构建机优先用 `lld` / `mold` 链接器与 `debug=0` 测试 profile，减少 target 体积和重编时间。

## 4. 外接 120 GB USB SSD 使用约定

- **定位**：冷备份 / 归档盘，**不作为活跃 `CARGO_TARGET_DIR`**（USB 延迟、掉线会导致构建损坏且拖慢编译）。
- **建议存放**：Release 资产与 SHA256SUMS、旧版 exe 归档、`docs/fix-plans/evidence/` 大证据、日志归档、私有文档仓库快照。
- **挂载后**：先 `df -h` 确认盘符/挂载点与文件系统；按主题分目录（`qidi/releases/`、`qidi/evidence/`、`qidi/logs/`），不要直接平铺。
- **使用前**：确认无重要数据，必要时先做一次校验/格式化；拔出前卸载（Windows 安全删除硬件 / Linux `sync && umount`）。
