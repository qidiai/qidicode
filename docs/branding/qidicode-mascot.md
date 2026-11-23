# QIDICode 吉祥物：小启 · 终端鲸灵

> 版本：v1.0（2026-11-23）  
> 角色：小启 / Xiao Qi  
> 物种：终端鲸灵（数字鲸鱼精灵）  
> 定位：QIDICode 的友好、聪明、有行动力的品牌角色

## 1. 设计起点

用户希望参考“大鲸鱼”和“阶跃娘”两类形象，建立 QIDICode 自己的生动角色。

本次只提取这两类形象的**视觉方法**，不复制任何具体角色：

- **鲸鱼轮廓的亲和力**：圆润、 bulky、可靠，容易让人放下戒心。
- **拟人角色的表现力**：通过眼睛、表情、服装和动作承载性格，便于做表情包、贴纸与动态内容。

公开检索显示，DeepSeek 的“鲸鱼娘”属于社区二创，并非官方吉祥物；“阶跃娘”没有检索到可靠的一手视觉规范。因此本方案没有使用任何外部角色图片，也没有沿用其轮廓、配色或服装比例。

QIDICode 自身已有清晰的品牌基础：

- 终端 Logo 本身是圆润的鲸鱼/海豚剪影。
- 默认界面采用中性深灰底与 TokyoNight 蓝、青、紫强调色。
- 产品性格是精确、可靠、跨平台，同时保留命令行工具的轻快感。

小启的设计把这些已有特征“养”成了一个角色，而不是另起一套无关的 IP。

## 2. 角色概念

**一句话设定：**

> 小启是一条住在终端里的鲸灵。她把混乱的需求吞进肚子里，吐出清晰的代码、可靠的提交和一点点快乐的蓝光。

### 核心识别点

| 识别点 | 设计说明 | 品牌含义 |
|---|---|---|
| 鲸鱼兜帽 | 深蓝圆润轮廓，延续 QIDI 原有鲸鱼 Logo | 亲和、可靠、品牌连续性 |
| 蓝青鲸尾 | 从背部伸出，尾尖带流动高光 | 在代码与数据的海洋中推进 |
| 紫色光标发夹 | 竖直的命令提示符光标形状 | 输入、执行、创造 |
| 终端外套 | 炭灰短外套、青色滚边、胸口 `>_` 终端扣 | 专业但不死板 |
| 代码气泡 | 思考时喷出 `{ }`、`>_`、`</>` 等符号 | 把抽象计算变成可见的活力 |
| 星形瞳孔 | 仅在“完成/提交成功”状态出现 | 高光时刻与成就感 |

### 性格

- **好奇**：遇到新代码库会先兴奋地转一圈。
- **精确**：不喜欢含糊的答案，但会把复杂问题讲得很直白。
- **沉着**：报错时不慌，先定位，再修复。
- **调皮**：偶尔用一个小玩笑缓解紧张，但从不拿用户的开销开玩笑。
- **有行动力**：不只是给建议，会真正把任务推进到下一步。

### 语言风格

- 日常：“收到，我来 dive into code.”
- 思考：“让我先潜下去看看这层依赖。”
- 成功：“搞定，干净提交。”
- 报错：“这里有个小漩涡，我绕一下。”

## 3. 色彩系统

颜色继承默认终端的 TokyoNight 风格，保证角色与产品界面放在一起时不违和。

| 名称 | 色值 | 主要用途 |
|---|---|---|
| Ink | `#141414` | 轮廓、靴子、终端面板 |
| Background | `#0E1118` | 主视觉背景 |
| Panel | `#171C28` | 卡片、设定图底板 |
| Blue | `#7AA2F7` | 鲸尾、头发、主强调色 |
| Cyan | `#7DCFFF` | 眼睛、高光、执行状态 |
| Violet | `#BB9AF7` | 光标发夹、思考状态 |
| Teal | `#1ABC9C` | 成功、执行完成 |
| Magenta | `#F7768E` | 腮红、警告与少量表情点缀 |
| Ivory | `#F5F5F5` | 内搭、鲸腹、反白版本 |

机器可读版本：`crates/codegen/cf-pager/assets/mascot/palette.json`。

## 4. 表情系统

| 状态 | 画面特征 | 使用场景 |
|---|---|---|
| HAPPY | 圆眼、弯笑、腮红 | 欢迎、日常问候 |
| FOCUS | 内压眉、窄眼、闭嘴 | 正在分析代码 |
| THINK | 单眼闭合、小圆嘴、代码气泡 | 推理、规划、等待 |
| SURPRISE | 大眼、圆嘴 | 意外结果、新发现 |
| OOPS | 闭眼、汗滴、波浪嘴 | 小错误、尴尬但可爱 |
| SHIP IT | 正常眼轮廓 + 星形瞳孔、大笑 | 测试通过、提交成功 |

## 5. 资产清单

所有正式资产位于：

`crates/codegen/cf-pager/assets/mascot/`

| 路径 | 用途 |
|---|---|
| `qidi-mascot-board.png` | 一页总览，用于评审与展示 |
| `character/qidi-xiaoqi-main.svg/.png` | 全身主视觉，1200×1600 |
| `character/qidi-xiaoqi-avatar.svg/.png` | 社区/应用头像，1024×1024 |
| `character/qidi-xiaoqi-expressions.svg/.png` | 六表情设定图，1800×1080 |
| `marks/qidi-whale-mark.svg/.png` | 完整彩色鲸形符号 |
| `marks/qidi-whale-mark-ink.svg/.png` | 深色单色符号，透明底 |
| `marks/qidi-whale-mark-ivory.svg/.png` | 浅色单色符号，透明底 |
| `marks/qidi-lockup.svg/.png` | 符号 + `QIDI CODE` 锁定组合 |
| `favicon/qidi-favicon-master.svg/.png` | 简化 favicon 母版 |
| `favicon/qidi-favicon-32/64/128/256/512.png` | 常用尺寸 favicon |
| `palette.json` | 品牌色与用途说明 |

SVG 为可编辑矢量源；PNG 为已渲染成品。

## 6. 使用规范

### 推荐

- 官网首屏、README 顶部、发布页：使用 `main`。
- 社区头像、机器人账号、欢迎弹窗：使用 `avatar`。
- 文档状态、构建结果、成功提示：从 `expressions` 中取对应表情。
- 应用图标与浏览器 favicon：使用 `favicon` 系列，不要直接缩小完整主视觉。
- 单色印章、贴纸、烫印：使用 `mark-ink` 或 `mark-ivory`。

### 避免

- 不拉伸、不挤压、不任意换比例。
- 不在面部叠加代码纹理、水印或大面积渐变。
- 不把紫色光标发夹去掉；它是角色区别于普通鲸鱼的关键。
- 不把鲸尾画成鱼尾；尾巴应保持粗壮、圆润、向上扬起的动势。
- 不在 32–64 px 场景使用完整表情设定图。
- 不将小启描述为 DeepSeek、StepFun 或任何其他品牌的官方角色。

## 7. AI 绘图复用提示词

如需用其他图像模型继续延展，请使用以下约束保持角色一致：

```text
Original QIDICode mascot Xiao Qi, an adult female digital whale spirit.
Rounded deep-navy whale hood, short ink-blue bob with cyan-blue tips,
bright cyan eyes, violet command-cursor hairpin, charcoal cropped terminal
jacket with cyan piping, modest white high-neck top, dark tailored shorts,
opaque dark leggings, sturdy tech boots, thick blue-to-cyan whale tail.
Friendly, intelligent, playful, fully clothed, non-sexual.
Premium clean anime/game illustration, crisp line art, cel shading,
neutral charcoal terminal background, restrained cyan/violet rim light.
Preserve the whale hood, tail, cursor hairpin and terminal jacket in every view.
No readable text unless explicitly requested, no logo, no watermark,
no extra fingers, no extra limbs, no malformed hands, no existing brand mascot.
```

## 8. 交付与验证

- SVG 已通过 XML 解析校验。
- PNG 已通过 Pillow 完整性校验，尺寸与透明度符合预期。
- 角色主视觉、头像、表情图、鲸形标志与 favicon 已经过独立视觉复核。
- 总览板用于快速评估整套视觉，不替代各独立矢量源。
- 本方案没有复制外部角色图片；参考仅用于提取设计方法。
