# 会话、恢复、worktree 与撤销

## 1. 会话存储

会话保存在 `~/.qidi/sessions/`（按工作区组织）。每个会话目录包含 `summary.json`（标题/摘要、模型 ID、时间戳、消息计数、fork 父引用）、`updates.jsonl`（驱动 `/resume` 与恢复的权威日志）以及 `chat_history.jsonl`、`compaction_checkpoints/`、`subagents/` 等文件。

## 2. 查看、搜索与导出

```bash
qidi sessions list -n 20
qidi sessions search "<关键词>"
qidi sessions delete <会话ID>
qidi export <会话ID>
```

隐藏非交互任务会话（仍可按 ID 恢复和搜索）：

```bash
qidi sessions hide --headless
qidi sessions hide --headless --all-workspaces --dry-run
```

## 3. 恢复与继续

TUI 内：`/resume` 打开会话选择器（支持标题与内容搜索）；`/new`（别名 `/clear`）开始新会话；`/fork [--worktree|--no-worktree] [指令]` 分叉；`/rename <标题>` 重命名。

命令行：

```bash
qidi --resume <会话ID>
qidi --resume
qidi --continue
```

- `qidi --resume` 不带 ID 时恢复当前目录最近会话；`qidi --continue` 继续当前工作目录最近会话。
- `--fork-session` 恢复时创建新会话 ID，不改写原会话。
- `--session-id <UUID>` 为**新**会话指定 ID；只有与 `--resume`/`--continue` 和 `--fork-session` 同用时才为分叉会话命名。

## 4. Git worktree

```bash
qidi --worktree
qidi --worktree <名称>
qidi --worktree <名称> --worktree-ref <分支或提交>
qidi worktree
```

恢复会话时可检出原会话提交：

```bash
qidi --resume <会话ID> --restore-code
```

`/fork --worktree` 把分叉会话放到新 worktree；不指定 `--worktree`/`--no-worktree` 时会询问。

## 5. 撤销修改

TUI 内执行 `/rewind` 打开回退选择器，把文件恢复到对话中较早的时点。重要改动前建议先做一次 git 提交。

## 6. 会话丢失排查

```bash
ls -la ~/.qidi/sessions
qidi sessions list -n 50
qidi sessions search "<你记得的关键词>"
```

`qidi doctor --offline` 的 `E. Sessions & history` 显示 `sessions_dir` 是否存在、会话数、最近会话与数据库日志可读性；路径不对时检查 `QIDI_HOME`。
