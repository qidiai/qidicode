# T-05 · 反馈通道（Issue 模板与入口）

- 依赖：T-03（bug 模板强制要求 doctor 输出）
- 预估：0.5 天
- 分支：`chore/t05-feedback`

## 1. 要解决的问题

仓库当前 **0 个 issue**。这不是"没有 bug"，而是：

1. 没有任何模板 → 用户不知道该填什么，索性不报
2. 没有入口 → 反馈全走私下渠道，无法沉淀、无法回复、无法被其他用户搜到
3. 报上来的信息缺关键字段 → 每轮定位要 5–6 次往返

## 2. 目标（可验收）

1. 三种 Issue 表单：Bug / 功能建议 / 配置求助
2. Bug 表单**必填** `qidi doctor --json` 输出（附 `--offline` 说明）
3. `README.md` 有"反馈"段；`config.yml` 引导安全漏洞走私有渠道
4. 用户 2 分钟内能提交一份可定位的报告

## 3. 前置核实

1. 仓库是否启用 Discussions（决定"用法提问"是否引流到 Discussions 而非 Issue）
2. `SECURITY.md` 现有的漏洞上报渠道（模板里必须指向它，不能让人把漏洞贴成公开 issue）
3. 仓库 `Settings → Features` 中 Issues 是否开启
4. 现有 `CONTRIBUTING.md` 的内容（避免与之重复或冲突）

## 4. 实施步骤

1. 新建 `.github/ISSUE_TEMPLATE/bug.yml`（Issue Forms，YAML 而非 md，便于必填校验）：
   - 必填：QIDI 版本（`qidi version`）、OS + 终端、`qidi doctor --json` 输出（代码块）、复现步骤、期望 vs 实际
   - 必填勾选：已确认不含 API key / 已读 troubleshooting
   - 可选：日志片段（提示用 `qidi doctor` 的日志路径，不要贴整文件）
2. 新建 `.github/ISSUE_TEMPLATE/feature.yml`：场景 / 现状 / 期望 / 是否愿意提 PR
3. 新建 `.github/ISSUE_TEMPLATE/config-help.yml`：目标 / `qidi doctor` 输出 / 已尝试
4. 新建 `.github/ISSUE_TEMPLATE/config.yml`：`blank_issues_enabled: false`，`contact_links` 指向 Discussions（若启用）与 `SECURITY.md`
5. 改 `README.md`：新增「反馈与支持」小节——报 bug 前先跑 `qidi doctor`；安全漏洞走私密渠道；链接三张表单
6. 不引入第三方 bot（无 triage 自动化），保持零维护

## 5. 验收标准

| # | 验收 | 方法 |
|---|---|---|
| E1 | 表单可渲染 | 在 GitHub 上点「New issue」，三张表单均正常显示、必填项生效 |
| E2 | 空 issue 被禁用 | 无法创建空白 issue |
| E3 | 安全引导正确 | `config.yml` 的 contact link 指向 `SECURITY.md` 且可点开 |
| E4 | README 入口存在 | README 有「反馈与支持」段，三个链接可达 |
| E5 | 自测通过 | 用测试身份提交一份 bug 表单，确认 doctor 粘贴段格式可读（提交后关闭） |

## 6. 风险

| 风险 | 处置 |
|---|---|
| 强制粘贴 doctor 输出吓退用户 | 提供一行命令 + `--offline` 变体；并明说"默认已脱敏" |
| 模板字段过多导致放弃提交 | Bug 必填项 ≤6 条，其余选填 |
| Discussions 未启用导致链接 404 | §3.1 核实后再决定是否加该 contact link |

## 7. 交付物

- `.github/ISSUE_TEMPLATE/` 四个文件
- `README.md` 的「反馈与支持」段
- 回执（含 E5 自测截图或文字记录）
