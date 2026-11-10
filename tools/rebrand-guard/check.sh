#!/usr/bin/env bash
#
# rebrand-guard — rebrand 残留 CI 护栏（T-0111，2026-11-09）
#
# 用途：扫描 crates/ 下 Rust 源码**加上非 rs 的用户可见面（*.md / *.ps1 / *.sh，
#       T-0116 扩面）**中的 rebrand 残留模式，减去「排除清单」（本文件 EXCLUSIONS
#       数组，逐条带理由），仍有剩余命中 => exit 1（CI 红）。
#
# 跑法：
#   bash tools/rebrand-guard/check.sh                    # 仓库根自动定位
#   REBRAND_GUARD_ROOT=crates/codegen/cf-mcp bash ...    # 局部自测（变异证明用）
# 判决：EXIT=0 绿 / EXIT=1 红（护栏红=CI 红）
#
# 威胁模型（勿误读为「全仓无残留」）：
#   * `Usage: grok`、`grok mcp` 两类是**零容忍**模式：除下方 F01（负向断言本体，
#     改了反而是 bug）这一条显式登记外，任何文件再出现即红。
#   * **命令行示例族（T-0113 扩面，T-0114 再加 plugin 族）**：`grok -p` / `grok --trust` / `grok workspace` /
#     `grok dashboard` / `grok sessions` / `grok agent` / `grok plugin`（`grok mcp` 原本就在零容忍里）。
#     这些是真实 CLI 的调用形态，实况命令名是 `qidi`——出现即残留或误报，命中即红。
#   * **H 组是「待清理登记」，不是合法豁免**：T-0113 的改动边界是 `cf-shell`（该 crate 内
#     的命令行示例残留已直接改成 `qidi`）；T-0114 的边界是 cf-pager-bin/main.rs、cf-update/auto_update.rs、cf-pager/plugin_cmd.rs（三个文件的命令行示例已全量改 `qidi`，原 H-P0 两条豁免按生命周期删除），其它 crate 的现存命中按文件登记在 H 组以免误红。
#     后续任务清理一条删一条，**新代码一律不得加入 H 组**；T-0114 已修掉 H-P0 两处**用户可见文案**
#     （真缺陷，原为最高优先级），剩余条目为 doc/行注释与测试标签。H 组的 LINE_RE 只覆盖 T-0113
#     新增族，**不含 `grok mcp`**（后者维持零容忍，不因 H 组获得豁免）。
#   * **非 rs 面（T-0116 扩面）**：`cf-shell/README.md` 被 `cf-shell/src/builtin.rs`
#     的 `BUNDLED_FILES` 用 `include_str!` **整篇嵌进发布二进制**，安装脚本家族的
#     `Write-Host`/`echo` 直达用户终端，所以扫描 glob 从 `*.rs` 扩到
#     `*.rs *.md *.ps1 *.sh`。代价与配套：历史记录（`CHANGELOG.md`、`changelogs/`、
#     changelog 的 `*.json`）按「历史不改写」整族排除（X01）；扩面暴露的**边界外
#     既存命中**登记在 I01（契约类）与 H-doc（待清理，只减不加）。
#   * `supergrok` 族按「已清算文件」豁免（上游档位下发值 / 遥测事件契约 / 历史注释，
#     逐组理由见 A~E 组）。**清单外的文件命中即红**；清单只能缩短不能加长——新代码
#     要引入该族字面量应先改文案/改命名，而不是往清单里加文件。
#   * 排除项按「整行小写后做 ERE 匹配」实现，rg 与 grep 两条扫描分支语义一致。
#
# 变异证明（R-031/R-037：不能变红的护栏等于没有）：见
# docs/orchestra/回执/T-0111.md（①基线绿 ②种 `Usage: grok` 变红 ③种排除类串仍绿）。
# **扫描逻辑每次变动都必须重跑这三式**（R-031）：T-0113 扩命令行示例族后已重跑（种子分别
# 用 `grok -p`/`grok sessions` 变红、H 组文件内种 `grok dashboard` 仍绿），见
# docs/orchestra/回执/T-0113.md；T-0114 给 PATTERN 加 \b 族（plugin）后重跑三式（在未登记文件种 `grok plugin install` 变红、种 `supergrok_heavy` 仍绿），见 docs/orchestra/回执/T-0114.md。
# T-0116 把扫描 glob 从 *.rs 扩到 *.rs/*.md/*.ps1/*.sh 后重跑三式：在未排除的
# cf-shell/README.md 里种 `grok login` 变红；在未排除的 cf-pager/scripts/install.ps1 里种
# `grok -p` 变红（I01 只豁免 `grok login`，故这一枚同时证明 .ps1 面确实在扫）；在整族排除的
# cf-shell/changelogs/*.md 里种同一串 `grok login` 仍绿（证明 X01 生效而非扫描面失效）。
# 纪律：退出码一律经重定向取（check.sh > log 2>&1; echo $?），用管道会把 $? 变成下游命令的
# 退出码 => 假绿；种子串含反斜杠时按 R-039 用 chr(92) 构造，否则  被折叠成退格符同样假绿。
#
# 依赖：rg（优先）或 GNU grep（回落分支）。CI ubuntu runner 两者皆可。

set -uo pipefail

cd "$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)" || exit 2

ROOT="${REBRAND_GUARD_ROOT:-crates/}"
if [ ! -d "$ROOT" ]; then
  echo "rebrand-guard: scan root '$ROOT' not found (cwd=$(pwd))" >&2
  exit 2
fi

# --- 残留模式（大小写不敏感，整仓扫描）---------------------------------------
# CLI 示例族（T-0113）：`grok <子命令/flag>` 调用形态。`\b` 只让 `-p` 命中独立词尾
# （防 `grok -p…` 误配进更长 token；GNU grep -E 与 rg 都支持 `\b`）。
# `--grok-ws-url/origin` 是有意保留的 visible alias，由 G02 排除，与本族无关。
PATTERN='usage: grok|supergrok|grok mcp|grok (-p\b|--trust\b|workspace\b|dashboard\b|sessions\b|agent\b|plugin\b|login\b|logout\b|setup\b|update\b)'

# --- 排除清单：'PATH_RE@@LINE_RE'，每条上方注释=理由 ---------------------------
# PATH_RE 匹配相对仓库根的扫描路径（反斜杠已归一化为 /），LINE_RE 匹配小写后的行内容。
EXCLUSIONS=(
  # A01 上游订阅档位标识符 / 展示名：JWT claim、proto 枚举、CCP `/settings` 下发的
  #     display name（"SuperGrok"、"SuperGrok Heavy"、supergrok_heavy/supergrok_lite、
  #     SuperGrokPro/GrokPro/SuperGrokLite）。值由服务端所有，改名=门禁静默降级；
  #     映射表与其单测断言必须照实匹配上游字符串。
  'cf-shell/src/tier\.rs@@supergrok'
  'cf-shell/src/agent/mvp_agent/mod\.rs@@supergrok'
  'cf-shell/src/agent/mvp_agent/tests\.rs@@supergrok'
  'cf-shell/src/agent/mvp_agent/agent_ops\.rs@@supergrok'
  'cf-shell/src/agent/subscription_check\.rs@@supergrok'
  'cf-shell/src/auth/meta\.rs@@supergrok'
  'cf-shell/src/auth/model\.rs@@supergrok'
  'cf-shell/src/extensions/billing\.rs@@supergrok'
  # A02 配置字段文档注释：记录 `subscription_tier` 字段的值域（上游下发值枚举示例），
  #     注释即该字段契约文档，删掉反而丢失真值源。
  'cf-config/src/types\.rs@@supergrok'

  # B01 遥测 schema：`SuperGrokUpsell{,Shown,Clicked}` 类型名与
  #     `supergrok_upsell_{shown,clicked}` 事件名是 Mixpanel 面板的既成契约，
  #     改名=历史数据断裂；normalize_tier 的入参字面量是上游档位值（同 A01）。
  'cf-telemetry/src/events\.rs@@supergrok'
  'cf-telemetry/src/client\.rs@@supergrok'

  # C01 pager 付费墙 / 升级流子系统：`Action::OpenSupergrokUrl`、
  #     `open_supergrok_upsell()`、`dispatch_open_supergrok_url()` 等标识符 +
  #     档位测试夹具 + 指称上游 paywall 屏的注释。属 rebrand 时有意保留的既有实现面
  #     （改名牵动 telemetry/路由/PTY 快照，非文案级修复），按文件登记豁免。
  'cf-pager/src/app/dispatch/billing\.rs@@supergrok'
  'cf-pager/src/app/dispatch/router\.rs@@supergrok'
  'cf-pager/src/app/dispatch/prompt\.rs@@supergrok'
  'cf-pager/src/app/dispatch/tests/billing\.rs@@supergrok'
  'cf-pager/src/app/dispatch/tests/voice\.rs@@supergrok'
  'cf-pager/src/app/dispatch/tests/task_result\.rs@@supergrok'
  'cf-pager/src/app/app_view\.rs@@supergrok'
  'cf-pager/src/app/subscription\.rs@@supergrok'
  'cf-pager/src/app/actions\.rs@@supergrok'
  'cf-pager/src/app/event_loop\.rs@@supergrok'
  'cf-pager/src/app/mod\.rs@@supergrok'
  'cf-pager/src/app/agent_view/mod\.rs@@supergrok'
  'cf-pager/src/app/acp_handler/settings\.rs@@supergrok'
  'cf-pager/src/app/acp_handler/tests/settings\.rs@@supergrok'
  'cf-pager/src/views/question_view\.rs@@supergrok'
  'cf-pager/src/slash/mod\.rs@@supergrok'
  'cf-pager/src/slash/registry\.rs@@supergrok'
  'cf-pager/src/scrollback/blocks/credit_limit\.rs@@supergrok'
  'cf-pager/src/voice/mod\.rs@@supergrok'
  'cf-pager-render/src/link_opener\.rs@@supergrok'
  'cf-pager-pty-harness/src/content\.rs@@supergrok'

  # D01 公告解析夹具：payload 由服务端下发，夹具里的 `"Get SuperGrok"` /
  #     `https://x.ai/grok` / "Upgrade to SuperGrok Heavy ..." 是**上游真实下发样本**，
  #     测的是 CTA 解析与渲染，字面量必须照实（任务书「x.ai URL 的公告测试夹具」类）。
  'cf-announcements/src/lib\.rs@@supergrok'
  'cf-pager/src/views/announcements\.rs@@supergrok'

  # E01 PTY e2e 订阅门禁夹具：`SuperGrokPro`/`SuperGrok Pro`/`supergrok_heavy` 与
  #     `https://grok.com/supergrok?referrer=cf-tools` 是 proto 枚举值 / `/user`
  #     实况字符串 / gate_url 下发值的照实断言，改了=门禁测试失真。
  'cf-pager/tests/pty_e2e/subscription_watch_and_gate_verify_pty\.rs@@supergrok'

  # F01 负向断言本体：`!help.contains("Usage: grok")` 与其报错文案/注释（T-0104）
  #     **就是**防止 `--help` 回落成 `grok` 的那道断言，把字面量改成 `qidi` 会让
  #     断言恒真、测试失去意义 => 长期豁免，仅限本文件本模式。
  'cf-pager/src/app/cli\.rs@@usage: grok'

  # G00 上游档位标识符族（**全局**排除，任务书排除清单第 1 条）：`supergrok_heavy` /
  #     `supergrok_lite` / `supergrok heavy` / `SUPERGROK_HEAVY` 与展示名
  #     `GrokPro` / `SuperGrokPro` / `SuperGrokLite` 是 JWT claim、proto 枚举与
  #     CCP 下发值，值由服务端所有——任何文件（含新建文件）照实匹配都不是残留。
  #     注：T-0111 变异证明③实测发现，此族若只按文件豁免，合法的上游档位 id 出现在
  #     清单外文件会把护栏误染成红（排除误杀的反面：豁免半径过大同样失真），
  #     故按**标识符形态**全局排除，而裸 `"SuperGrok"` 这类展示文案仍逐文件受管。
  '.*@@supergrok[ _-]?(heavy|lite)'
  '.*@@grok(pro|lite)'
  # G01 协议 meta 键 `grokShell` 与 `grok_com_*` / `grok-4` 测试夹具、模型 id：
  #     对端协议字段/外部模型 id 由线上契约所有。当前三模式命中面内暂无此类行，
  #     预先登记以免后续补扫同族品牌串时误伤（见任务书排除清单）。
  '.*@@grokshell'
  '.*@@grok_com_'
  '.*@@grok-4'
  # G02 `--grok-ws-url` / `--grok-ws-origin` 是**有意保留的 visible alias**
  #     （迁移容忍，老命令不掉线，见 AGENTS.md §9 rebrand 清算条目），非残留。
  '.*@@--grok-ws-(url|origin)'

  # ================= S01 / H 组：T-0113 命令行示例族 =================
  # 详见头部「威胁模型」：S01 = 模式误报；H = 边界外待清理登记（非合法豁免，只减不加）。
  # S01 误报：`"/tmp/grok sessions/✓ goal/plan.md"` 是**路径夹具**（测 plan.md 路径含
  #     空格 + unicode 的往返），目录名恰好撞上 `grok sessions`，不是命令行示例。
  'cf-shell/src/session/goal_classifier/evidence\.rs@@/tmp/grok sessions'

  # H-P0 已清零（T-0114）：cf-pager-bin/src/main.rs:304/310/367/407 与
  # cf-update/src/auto_update.rs:1749/2113 六处用户可见文案已改成 `qidi`；同两文件其余
  # 命令行示例（main.rs doc 注释 102/243/246/1311/1316/2388/2409）与 cf-pager/src/plugin_cmd.rs
  # 全量 `grok plugin`（含其单测断言）一并改掉，两条文件级豁免按「修完即删」移除。

  # H-plugin 族：T-0114 给 PATTERN 加 `plugin\b` 后暴露的**边界外既存命中**（不是新代码引入，
  #     按 T-0113 先例登记以免误红；清理一条删一条，不得再加）。cf-shell/src/plugin.rs 的 6 处
  #     用户可见 `grok plugin …` 文案 + 同文件 4 处单测断言是真缺陷，留给下一个任务（连带改断言）。
  'cf-shell/src/plugin\.rs@@grok plugin'
  'cf-plugin-marketplace/src/install_resolve\.rs@@grok plugin'
  'cf-agent/src/plugins/discovery\.rs@@grok plugin'

  # H-注释类（doc 注释/行注释/测试标签里的失效命令名，非用户可见；清理一条删一条）：
  'cf-config/src/types\.rs@@grok (-p|--trust|workspace|dashboard|sessions|agent)'
  'cf-http/src/lib\.rs@@grok (-p|--trust|workspace|dashboard|sessions|agent)'
  'cf-telemetry/src/appender\.rs@@grok (-p|--trust|workspace|dashboard|sessions|agent)'
  'cf-workspace/src/hub_auth\.rs@@grok (-p|--trust|workspace|dashboard|sessions|agent)'
  'cf-test-support/src/@@grok (-p|--trust|workspace|dashboard|sessions|agent)'
  'cf-pager/src/headless\.rs@@grok (-p|--trust|workspace|dashboard|sessions|agent)'
  'cf-pager/src/app/event_loop\.rs@@grok (-p|--trust|workspace|dashboard|sessions|agent)'
  'cf-pager/src/app/app_view\.rs@@grok (-p|--trust|workspace|dashboard|sessions|agent)'
  'cf-pager/src/app/actions\.rs@@grok (-p|--trust|workspace|dashboard|sessions|agent)'
  'cf-pager/src/app/dispatch/tests/dashboard\.rs@@grok (-p|--trust|workspace|dashboard|sessions|agent)'
  'cf-pager/src/app/dispatch/session/lifecycle\.rs@@grok (-p|--trust|workspace|dashboard|sessions|agent)'

  # ================= T-0116 扩面（*.md / *.ps1 / *.sh）新增组 =================
  # X01 历史记录面：已发布版本的变更日志是**历史事实**，历史记录不改写——把
  #     CHANGELOG.md 里的 `grok -p` 改成 `qidi -p` 等于伪造当时发布的命令名。
  #     cf-shell/CHANGELOG.md（68 处）与 cf-shell/changelogs/<version>.md（22 个文件
  #     26 处）整族排除；`*.json` 两条为预防性登记（当前扫描面里没有 json changelog，
  #     沿用 G01 的「预先登记以免后续补扫误伤」写法），命中面若出现即由这两条兜住。
  'CHANGELOG\.md@@grok'
  'changelogs/@@grok'
  'CHANGELOG[^/]*\.json@@grok'
  'changelog[^/]*\.json@@grok'

  # I01 安装器脚本族的 `grok login`（**契约类**，非待清理）：托管渠道安装器把上游产物
  #     下载自 grok-build GCS 桶（`${BASE_URL}/grok-<version>-<platform>`）并软链成
  #     `$BIN_DIR/grok` / `grok.exe`（`~/.grok/bin`），注释里的 `grok login` 指的是
  #     **该产物自己的命令名**——本仓 `qidi` 的登录口令是 `qidi login`，但安装器不能把
  #     用户引导去跑一条它并没有放进 PATH 的命令。同族一并原样保留的契约点：`~/.grok`
  #     运行时家目录、`GROK_DEPLOYMENT_KEY`/`GROK_VERSION`/`GROK_*` 环境域、
  #     `https://x.ai/cli/*` 安装 URL、grok-build 桶、`# >>> grok installer >>>` 幂等
  #     标记块（改标记=老用户 shell 配置里的既有块再也匹配不上，会重复追加且无法清理；
  #     cf-update/tests/test_install_sh.rs 也按 marker 断言）、产物文件名
  #     `grok-$platform(.exe)`、补全产物 `grok.bash`/`_grok`/`grok.ps1`、内部标识符
  #     `$GrokDir`/`Read-GrokToken`/`read_grok_token`。用户可见消息里的**产品名**已改
  #     成 QIDI Code，**命令/文件名**按上述理由不动。
  'cf-pager/scripts/install[^/]*\.(sh|ps1)@@grok login'

  # H-doc T-0116 待清理登记（**非合法豁免**）：扩面首次暴露的边界外既存命中，不在
  #     T-0116 的改动清单（README.md + 3 个安装脚本 + 本护栏）内。清理一条删一条，
  #     新代码一律不得加入。npm 包的命令名是否随 `npm/grok` 目录改名一起清算，待指挥官裁决。
  'cf-pager/npm/grok/README\.md@@grok (-p|update)'
  'cf-test-support/README\.md@@grok agent'
  'cf-shell/skills/help/SKILL\.md@@grok setup'
)

# --- 扫描：优先 rg，无 rg 用 grep ---------------------------------------------
scan() {
  if command -v rg >/dev/null 2>&1; then
    # T-0116：非 rs 用户可见面（*.md 文档 / *.ps1 / *.sh 安装脚本）同表扫描
    rg --no-heading -n -i -g '*.rs' -g '*.md' -g '*.ps1' -g '*.sh' -e "$PATTERN" "$ROOT" 2>/dev/null
  else
    grep -rn -i -E --include='*.rs' --include='*.md' --include='*.ps1' --include='*.sh' \
      -e "$PATTERN" "$ROOT" 2>/dev/null
  fi
}

HITS="$(scan)"
TOTAL=0
[ -n "$HITS" ] && TOTAL=$(printf '%s\n' "$HITS" | grep -c '' || true)

RESIDUAL=()
if [ -n "$HITS" ]; then
  while IFS= read -r hit; do
    [ -z "$hit" ] && continue
    path=${hit%%:*}
    rest=${hit#*:}
    lineno=${rest%%:*}
    content=${rest#*:}
    npath=${path//\\//}
    lcontent=$(printf '%s' "$content" | tr '[:upper:]' '[:lower:]')
    keep=1
    for rule in "${EXCLUSIONS[@]}"; do
      pre=${rule%%'@@'*}
      lre=${rule#*'@@'}
      if [[ $npath =~ $pre ]] && [[ $lcontent =~ $lre ]]; then
        keep=0
        break
      fi
    done
    [ "$keep" -eq 1 ] && RESIDUAL+=("$npath:$lineno: $content")
  done <<< "$HITS"
fi

echo "rebrand-guard: root=$ROOT patterns=[$PATTERN]"
echo "rebrand-guard: scanned hits=$TOTAL excluded=$((TOTAL - ${#RESIDUAL[@]})) residual=${#RESIDUAL[@]}"

if [ "${#RESIDUAL[@]}" -gt 0 ]; then
  echo ""
  echo "rebrand-guard: FAIL — 发现未被登记的 rebrand 残留"
  printf '%s\n' "${RESIDUAL[@]}"
  echo ""
  echo "处置：把品牌串改成 qidi 侧文案（推荐），或（仅当它确属合法类，如上游下发值/"
  echo "      协议键/负向断言）在 tools/rebrand-guard/check.sh 的 EXCLUSIONS 里新增"
  echo "      一条**带理由注释**的排除项，并在 MR 里说明理由。"
  exit 1
fi

echo "rebrand-guard: OK"
exit 0
