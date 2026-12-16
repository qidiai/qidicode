# CI 债务棘轮（fmt / clippy / deny）

`ci-ratchet` 把 `ci.yml` 里原本只做 advisory 的三类检查（`cargo fmt --check`、
`cargo clippy --workspace -- -D warnings`、`cargo deny check`）冻结成一份可退化的
基线，防止「反正是 advisory，红了也没人管」继续漂移。原 advisory 步骤仍保留，
但 `ci-ratchet` job（安装 Rust 工具链、不挂 cargo cache）会成为真正的信号。

## 组成

| 文件 | 作用 |
|---|---|
| `check.sh` | **纯 bash + awk + sort，零 Rust 工具链依赖，毫秒级**。把当前清单与 `baseline/*.txt` 做多重集比对：出现基线外的新条目 => exit 1；已有基线项不阻塞；基线条目消失只提示（可删基线行收紧）。 |
| `collect.sh` | 需要完整工具链（cargo / rustfmt / clippy / cargo-deny / python3）。采集当前 `fmt`、`clippy`、`deny` 输出，归一化为排序后的纯文本清单。 |
| `normalize.py` | 由 `collect.sh` 调用的归一化器：把绝对路径、行号、颜色/inclusion graph 等噪声去掉，生成稳定指纹。 |
| `baseline/fmt.txt` | 冻结的 fmt 差异指纹：`fmt\|<相对路径>\|<+/- 差异行 sha256>`。 |
| `baseline/clippy.txt` | 冻结的 clippy 发现：`clippy\|<lint 或错误码>\|<相对路径>\|<折叠空白后的消息>`。 |
| `baseline/deny.txt` | 冻结的 cargo-deny 诊断：`deny\|<code>\|<crate@version 或 ->\|<advisory id / license / 消息>`。 |

基线指纹刻意不含行号与工作区绝对路径，避免无关改动导致基线漂移。

`collect.sh` 采集 clippy 时故意**不带** `-D warnings`：否则首个 crate 的 warning
变成 error 后 cargo 会停止编译依赖它的 crate，实测会被前两个 warning 掩盖掉整个
workspace 其余债务。原 advisory 步骤仍保持 `cargo clippy --workspace -- -D warnings`。

## 本地自检

```bash
bash tools/ci-ratchet/collect.sh target/tmp/ci-ratchet-current
bash tools/ci-ratchet/check.sh target/tmp/ci-ratchet-current
```

`check.sh` 也可指向任意替代基线目录做自测：

```bash
RATCHET_BASELINE_DIR=/path/to/baseline bash tools/ci-ratchet/check.sh /path/to/current
```

`collect.sh` 依赖 `python3`（解析 clippy/deny 的 JSON 输出）；CI 的
`ubuntu-latest` runner 自带。

## 如何合法更新基线

1. **减少（常规、推荐）**：修掉债务后重新采集，把 `baseline/*.txt` 中已不存在的
   行删掉即可。`check.sh` 的 `note — N baseline entry/entries no longer present`
   就是在提醒这类可收紧项；只删行不会触发任何失败。
2. **新增（例外，需要 PR 说明理由）**：基线只允许通过说明清楚的 PR 新增条目，
   例如 Rust stable / cargo-deny 升级带来的新 lint 或 advisory。PR 描述里必须写：
   - 新增了哪几类条目、数量；
   - 为什么不能在同一 PR 修掉（例如上游新 advisory 尚无可用升级版本）；
   - 后续清理跟踪项。
   禁止为了掩盖自己新代码引入的 warning / fmt 差异而改基线。
3. 更新命令（在干净工作区、CI 同款工具链版本下）：

```bash
bash tools/ci-ratchet/collect.sh target/tmp/ci-ratchet-current
# 对照当前清单后手工编辑 baseline/*.txt（保持 LC_ALL=C 排序），再跑：
bash tools/ci-ratchet/check.sh target/tmp/ci-ratchet-current
```

## 工具链版本

`ci-ratchet` job 固定使用与基线生成时一致的 Rust 工具链与 `cargo-deny` 版本，
避免 rolling stable 自动引入新 lint 造成无意义红。升级版本时按上节第 2 条在
同一 PR 里重生成基线并说明理由。

## 变异证明（check.sh 必须真的会红）

```bash
bash tools/ci-ratchet/check.sh <current-dir>          # 不变 => exit 0
# 在 current/<kind>.txt 追加一条基线外条目
bash tools/ci-ratchet/check.sh <current-dir>          # => exit 1，打印 + 新条目
```

CI 侧变异证明：在源码里人为引入一个新 clippy warning 后，`ci-ratchet` job 的
`Check against baseline` 步骤红并打印该条 `clippy|...` 指纹。
