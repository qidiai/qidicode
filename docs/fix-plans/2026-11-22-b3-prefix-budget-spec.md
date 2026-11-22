# B3 规格：前缀预算单测（2026-11-22）

> 上位方案：`docs/fix-plans/2026-11-22-orchestra-structuring-upgrade.md` U3-1。竞品范式：ADM `TestPrefixBudget`（`doc/admAgent-server.md:18`——用生产 `buildTools` + `prompt.Build` 实测、不烧模型调用；其实测整包 19.0k→9.2k tok）。
> 目标：给“系统提示 + 工具 schema”的总量上一道**确定性单测闸门**——超常量即红，把“提示词无声膨胀烧 token”变成 CI 可见的失败。

## 一、渲染入口定位（双审计已实证，实现席开工前复核）

- 主装配：`crates/codegen/cf-agent/src/prompt/`（`template.rs`：XOR 混淆嵌入模板 + `scripts/encrypt_templates.py` 预生成；`context.rs`：动态上下文；`builder.rs` 附近组装）。
- 工具 schema 序列化端：`crates/codegen/cf-tools/src/registry/`（schema 渲染）——**具体函数待实现席第一步行号核取**。
- 本单测落 **cf-agent 包**（`cargo test -p cf-agent`），不在 cf-shell。

## 二、规格必答三问（双审计点名，本节即答案）

### Q1 计量范围圈定

进计量的（“前缀”定义，v1）：
1. **系统提示模板渲染产物**——生产模板 + 标准 fixtures 渲染后的完整文本；
2. **工具 schema JSON**——标准投影下全部工具的 schema 序列化总长；
3. 二者之和 = `prefix_tokens`。

不进计量的（v1 明确排除，理由记录在案）：
- 会话历史（不是前缀，且每轮变化）；
- MCP 动态 server 的工具（配置相关无常量基准——阈值绑定标准投影，见 Q2）；
- 项目级 AGENTS.md/技能清单注入段（项目相关，纳入“投影”概念另行观测，见 §五-2）。

### Q2 工具投影绑定

工具面随 agent 预设/capability_mode/MCP 配置变化——**阈值必须绑定一个标准投影**，否则无常量基准。v1 绑定：**默认主会话工具集**（`default_qidi_build_toolset()` 或等价生产路径，实现席核取哪个是“主会话默认”的真值源）+ 无 MCP server + 默认 capability。测试里显式渲染该投影；MCP 启用场景超阈值是**预期**，在测试文档字符串里写明“本闸门只守标准投影的地板”。

### Q3 动态段处理

模板含日期/环境快照等动态段，直接渲染则输出非确定性 → 阈值天然 flaky。v1 方案：**fixture 冻结**——渲染入口若已支持注入 env/date（`context.rs` 核取），测试注入固定 fixtures；若不支持，**测试内对动态段做占位符归一化**（把日期/路径/版本号替换为固定串再计量），并在注释里声明“归一化只用于本测试，不进生产路径”。禁止为了让测试好写而改生产渲染语义。

## 三、单测形态（生产范式平移）

```rust
// crates/codegen/cf-agent/src/prompt/ 或 tests/ 下
#[test]
fn prefix_budget_within_limit() {
    let tools = build_standard_tool_projection();      // 生产函数，非手抄
    let prompt = render_prompt_with_fixtures(...);     // 生产渲染 + fixtures/归一化
    let schema_tokens = estimate_tokens(&serialize_tools(&tools)); // 现成估算器
    let prompt_tokens = estimate_tokens(&prompt);
    let total = prompt_tokens + schema_tokens;
    assert!(total <= PREFIX_BUDGET_TOKENS,
        "prefix budget exceeded: {total} > {PREFIX_BUDGET_TOKENS} (prompt={prompt_tokens}, schemas={schema_tokens})");
}
```

**硬性纪律**：
1. **估算函数必须用现成 `cf-token-estimation`**（R-007：禁止另写估算；该 crate 字节口径、30 测试含回归锁）；
2. 工具投影必须走**生产构造函数**（ADM 范式的核心：`buildTools` 不是手抄清单——手抄清单会与生产漂移，§8 有前车之鉴）；
3. 失败消息必须给出分项数字（prompt/schemas/total），便于超线时直接定位是哪半涨了；
4. 阈值是 `const`，附测量出处注释。

## 四、阈值定值流程（先测后定，不拍脑袋）

1. 实现席第一跑：把 assert 换成 `println!` 输出实际 total（或直接跑一个探针测试）；
2. 以实测值为基线，定 `PREFIX_BUDGET_TOKENS = ceil(实测 × 1.1 / 500) * 500`（10% 余量、取整到 500），注释记明“基线实测于 YYYY-MM-DD = N”；
3. 用户 11-22 拍板问过“先拍保守值（如 12k）还是实测后定”——**按本规格走实测后定**（12k 无依据，可能一上线就红或永绿）。

## 五、不在本规格范围（记录防蔓延）

1. 三态分配审计（U3-2）是文档活动，产出审计清单+人工审，**不挂 cargo 门禁**——本规格只做单测；
2. 项目 AGENTS.md/技能清单注入的计量（“投影”概念）——v1 只观测不定阈值：测试里可顺带打印该项目注入段 token 数供后续决策，不进 assert；
3. 会话历史/输出压缩（入口压缩规则）——另一议题（竞品 ADM 的 head/tail 25 行策略），待本闸门建成后再评估。

## 六、门禁与验收

- `cargo test -p cf-agent prefix_budget` 绿（阈值内）；
- **反向验证**：实现席必须演示一次“把阈值临时调到低于实测值 → 测试红且错误消息含分项数字”，证明闸门真的会响（防“永绿假闸”）；
- `cargo check --workspace` 0 errors；
- 不增 cf-agent 既有失败（跑 `cargo test -p cf-agent` 全量对照）；
- 回执按 `docs/orchestra/回执规范.md`（六态 + 可验证物 + 未验证项）。

## 七、工作量与派工

预计 0.5–1 天（入口核取 + fixtures/归一化 + 阈值定值 + 反向验证）。派工单必须带：本规格全文路径、输出纪律（大文件 `sed -n`、命令输出 `tail -20`）、禁 commit、回执规范。
