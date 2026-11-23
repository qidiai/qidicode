# QIDICode 吉祥物：小启 · 橙衣代码少年

> 版本：v2.2（2026-11-23，替代 v1 鲸鱼方向；经主会话视觉审计修订颈肩与手势）
>
> 角色：小启 / Xiao Qi
>
> 定位：爱笑、好奇、充满行动力的 Q 版代码少年
>
> 风格：暖阳户外、圆润亲和、橙紫配色、清爽矢量

## 1. 设计起点

用户提供了一张真人照片作为参考：短发小朋友穿橙色篮球球衣，紫色领口，在绿色稻田里开心比耶。

本方案只提取以下**可迁移的气质与元素**：

- 黑色短发、圆脸、大眼睛。
- 明亮橙色球衣与紫色领口。
- 开朗笑容、比耶手势、略微 dynamic 的站姿。
- 温暖、自然、有生活感的户外氛围。

没有复制照片中人物的精确面貌，也没有把真人照片直接贴入角色资产。小启是原创的卡通形象，不是任何真实人物的肖像复刻。

**明确去除的元素：** 鲸鱼身体、鲸鱼尾巴、鲸鱼兜帽、鱼鳍、海洋、喷水等 v1 元素已全部移除。

## 2. 角色概念

**一句话设定：**

> 小启是一个把写代码当作户外探险的小朋友。遇到复杂问题会先笑一下，再卷起袖子把它拆开。

### 核心识别点

| 识别点 | 设计说明 | 品牌含义 |
|---|---|---|
| 黑色短发 | 蓬松圆润，发尾收短，避免头部包裹感 | 少年感、清爽 |
| 大眼睛与圆脸 | 高光明显，表情放大 | 亲和、可爱 |
| 橙色球衣 | 鲜亮暖橙，白色侧边 | 阳光、行动力 |
| 紫色 V 领 | 与橙色形成柔和对比 | 活力、年轻 |
| 比耶手势 | 靠近脸侧，成为主视觉动作 | 快乐、胜利、打招呼 |
| 篮球 | 球面带 `>_` 代码徽章 | 运动感与 coding 的结合 |
| 代码气泡 | `{ }`、`>_`、`</>` | 轻量技术识别 |

### 性格

- **好奇**：看到新项目就想点进去看看。
- **乐观**：报错不是失败，是线索。
- **直接**：把复杂问题讲成小朋友也能懂的话。
- **有行动力**：先跑起来，再一步步修好。
- **爱分享**：完成时会像比耶一样开心。

### 语言风格

- 日常：“收到，开跑！”
- 思考：“我拆开看看，这里面藏了什么。”
- 成功：“搞定！比个耶。”
- 报错：“小问题，我先定位一下。”

## 3. 色彩系统

新版采用暖阳户外配色，替代 v1 的深色终端配色。

| 名称 | 色值 | 主要用途 |
|---|---|---|
| Ink | `#202433` | 头发、轮廓、短裤、鞋子 |
| Ink Deep | `#111827` | 代码徽章、重色块 |
| Cream | `#FFF8E8` | 主视觉与文档底色 |
| Paper | `#FFFDF7` | 卡片、设定图底板 |
| Orange | `#F97316` | 球衣、主强调色 |
| Orange Light | `#FFB25B` | 球衣高光、阳光 |
| Purple | `#8B5CF6` | 领口、代码光标、次强调色 |
| Purple Light | `#C4B5FD` | 领口高光、装饰 |
| Green | `#6FAE58` | 草地、专注状态 |
| Green Light | `#B7DE8C` | 远景、背景 |
| Skin | `#FFE0C2` | 面部与手部 |
| Cyan | `#67E8F9` | 少量代码符号高光 |
| Pink | `#FB7185` | 腮红、轻微错误表情 |

机器可读版本：`crates/codegen/cf-pager/assets/mascot/palette.json`。

## 4. 表情系统

| 状态 | 画面特征 | 使用场景 |
|---|---|---|
| HAPPY | 大眼、露齿笑、腮红 | 欢迎、日常问候 |
| FOCUS | 内压眉、窄眼、闭嘴 | 正在分析代码 |
| THINK | 单眼闭合、小微笑、代码气泡 | 推理、规划、等待 |
| WOW | 大眼、圆嘴 | 意外结果、新发现 |
| OOPS | 闭眼、汗滴、波浪嘴 | 小错误、尴尬但可爱 |
| YAY! | 正常眼轮廓 + 星形瞳孔、大笑 | 测试通过、任务完成 |

## 5. 资产清单

所有正式资产位于：

`crates/codegen/cf-pager/assets/mascot/`

| 路径 | 用途 |
|---|---|
| `qidi-mascot-board.png` | 一页总览，用于评审与展示 |
| `index.html` | 可运行互动作品页：表情切换、终端鼓励、色卡复制、资产下载 |
| `character/qidi-xiaoqi-main.svg/.png` | 全身主视觉，1200×1600 |
| `character/qidi-xiaoqi-avatar.svg/.png` | 社区/应用头像，1024×1024 |
| `character/qidi-xiaoqi-expressions.svg/.png` | 六表情设定图，1800×1080 |
| `character/expressions/*.png` | 互动页使用的六张独立表情肖像 |
| `marks/qidi-code-mark.svg/.png` | 彩色代码符号 |
| `marks/qidi-code-mark-ink.svg/.png` | 深色单色符号 |
| `marks/qidi-code-mark-ivory.svg/.png` | 浅色单色符号 |
| `marks/qidi-lockup.svg/.png` | 符号 + `QIDI CODE` 锁定组合 |
| `favicon/qidi-favicon-master.svg/.png` | favicon 母版 |
| `favicon/qidi-favicon-32/64/128/256/512.png` | 常用尺寸 favicon |
| `palette.json` | 品牌色与用途说明 |

SVG 为可编辑矢量源；PNG 为已渲染成品。

## 6. 使用规范

### 推荐

- 官网首屏、README 顶部、发布页：使用 `main`。
- 社区头像、机器人账号、欢迎弹窗：使用 `avatar`。
- 文档状态、构建结果、成功提示：从 `expressions` 中取对应表情。
- 应用图标与浏览器 favicon：使用 `favicon` 系列，不要直接缩小完整主视觉。
- 单色印章、贴纸、烫印：使用 `code-mark-ink` 或 `code-mark-ivory`。

### 避免

- 不拉伸、不挤压、不任意换比例。
- 不在面部叠加代码纹理、水印或大面积渐变。
- 不重新添加鲸鱼尾巴、鲸鱼兜帽、鱼鳍或海洋元素。
- 不把橙色球衣改成与品牌无关的复杂印花。
- 不删掉紫色领口与 `>_` 代码徽章；它们是角色与品牌的连接点。
- 不在 32–64 px 场景使用完整表情设定图。
- 不将小启描述为任何真实人物或其他品牌的官方角色。

## 7. AI 绘图复用提示词

如需用其他图像模型继续延展，请使用以下约束保持角色一致：

```text
Original cute chibi cartoon boy mascot for QIDICode named Xiao Qi.
Short fluffy black hair, large sparkling dark eyes, rounded face, wide joyful
smile, rosy cheeks. Bright orange basketball jersey with purple V-neck trim,
white side panels, dark shorts, white socks, white sneakers with orange and
purple accents. One hand makes a cheerful peace sign near his face; the other
holds a small basketball with a simple code-bracket badge.
Warm sunny outdoor background, soft green field, gentle hills, light bokeh.
Clean modern storybook/3D-cartoon hybrid style, rounded shapes, soft shading,
orange and lavender palette, full body, friendly and age-appropriate.
No whale, no tail, no fins, no ocean, no hood, no exact photographic likeness.
No readable brand text unless explicitly requested, no watermark,
no extra fingers, no extra limbs, no malformed hands.
```

## 8. 交付与验证

- SVG 已通过 XML 解析校验。
- PNG 已通过 Pillow 完整性校验，尺寸与透明度符合预期。
- 主视觉、头像、表情图、代码符号、锁定组合与 favicon 已经过独立视觉复核。
- 已确认整套资产不含鲸鱼、鱼尾、兜帽或海洋元素。
- 主会话视觉审计发现发型仍偏 Bob/头盔感，已缩短两侧发尾并移除灰色头饰状弧线；复检通过。
- 第二轮结构审计补画颈部连接、缩小并重排耳朵、重绘比耶手与持球手，并重新校准六表情头部与肩颈位置；复检通过。
- 总览板用于快速评估整套视觉，不替代各独立矢量源。
- 参考照片仅用于提取姿势、服装色彩与开朗气质，没有复制精确面貌。
