# QIDI Whisper sidecar（本机语音转写）

> 2026-12-16 起 QIDI Core 的手机语音转写已统一到 `cf-voice` 本地 STT 引擎：
> `transcribe_service.py` HTTP 服务仅作为遗留/手工调试保留，Core 不再请求
> `127.0.0.1:18423`。本目录的 venv 与模型缓存仍是默认 faster-whisper 引擎的
> 自动发现来源（`~/.venvs/qidi-whisper`、HF cache）。

手机端「发语音」发来的音频，由 QIDI Core 转给本机的这个 sidecar 做**本地** Whisper 转写，
转写结果作为 user prompt 继续会话。规格见 `docs/mobile/voice1-wechat-audio.md` §2（Workstream A）。

```
手机录音 -> session/prompt content:[{type:"audio", data:base64, mimeType}]
        -> QIDI Core  -> POST http://127.0.0.1:18423/transcribe （原始音频字节）
        -> faster-whisper small / CPU int8
        -> {"text": "...", "language": "zh", "duration": 1.23}
```

## 文件

| 文件 | 作用 |
|---|---|
| `transcribe_service.py` | 标准库 HTTP 服务，唯一入口 |
| `install.sh` | 幂等安装：venv + 固定依赖 + 模型预热 + systemd user unit |
| `qidi-whisper.service` | systemd **user** unit 模板（`@VENV_PY@` / `@SERVICE_DIR@` 由 install.sh 渲染） |
| `fixtures/voice-test.mp3` | 中文测试音频（3.1s，「你好,这是语音输入测试。」）用于自测 |

## 安装

```bash
cd <repo>/tools/deploy/whisper
bash install.sh                 # 全量安装 + 启动 + 健康检查
bash install.sh --no-start      # 只安装，不启动
bash install.sh --force-deps    # 强制重装 Python 依赖
bash install.sh --no-warm       # 跳过模型预热（首请求时才下载模型）
```

`install.sh` 做的事（可重复执行，已有则跳过）：

1. 建 venv `~/.venvs/qidi-whisper`（本机 python3 无 `ensurepip` 时会自动回退
   `--without-pip`，再用系统 pip / `get-pip.py` 补齐 pip）。
2. 安装固定依赖 `faster-whisper==1.2.1` + `av==15.1.0`；版本已匹配则跳过。
3. 预热模型 `small` / `cpu` / `int8`（走 `HF_ENDPOINT=https://hf-mirror.com`，约 240MB）。
4. 渲染并安装 `~/.config/systemd/user/qidi-whisper.service`，`daemon-reload` + `enable`。
5. 默认 `restart` 服务并轮询 `/health`（最多 120s，首次启动可能在下载模型）。

依赖镜像：`QIDI_PYPI_INDEX=https://pypi.tuna.tsinghua.edu.cn/simple bash install.sh`。

## 健康检查

```bash
curl -sS http://127.0.0.1:18423/health
```

```json
{
  "status": "ok",
  "model": "small",
  "device": "cpu",
  "compute_type": "int8",
  "model_loaded": true,
  "error": null,
  "uptime_seconds": 42.5,
  "version": "1.0.0",
  "pid": 12345
}
```

- `status`：`loading`（模型加载中）/ `ok`（可用）/ `error`（加载失败，HTTP 503 + `error` 字段）。
- `GET /` 返回服务自述与当前 body 上限。

## 转写

约定：body 为**原始音频字节**，`Content-Type` 为音频 mime，`Content-Length` 必需（不支持 chunked）。

```bash
# 中文 fixture
curl -sS -X POST --data-binary @fixtures/voice-test.mp3 \
  -H 'Content-Type: audio/mpeg' http://127.0.0.1:18423/transcribe
# -> {"text":"你好,这是语音输入测试。","language":"zh","duration":3.1,"model":"small","elapsed_ms":~2000}

# 手机录音（webm/opus）
curl -sS -X POST --data-binary @voice.webm \
  -H 'Content-Type: audio/webm;codecs=opus' http://127.0.0.1:18423/transcribe
```

响应字段：

| 字段 | 说明 |
|---|---|
| `text` | 转写文本；无语音（静音/空 body）时为 `""` |
| `language` | 识别语言，如 `zh`；无语音时为 `""` |
| `duration` | 音频时长（秒，两位小数） |
| `model` / `elapsed_ms` | 附加信息，客户端可忽略 |

支持的 `Content-Type`：`audio/*`、`video/*`、`application/octet-stream`（按内容探测真实格式）。
`audio/webm;codecs=opus`、`audio/mp4`、`audio/ogg`、`audio/wav`、`audio/mpeg` 等均实测可用。

错误响应一律是 JSON，便于 Core 侧报错：

| 状态 | `error` | 触发条件 |
|---|---|---|
| 400 | `unsupported_media_type` | `Content-Type` 不是 audio/video/octet-stream |
| 400 | `decode_failed` | body 不是可解码音频（损坏数据） |
| 400 | `truncated_body` / `bad_length` / `chunked_not_supported` | 请求体不完整或头部异常 |
| 411 | `length_required` | 缺少 `Content-Length` |
| 413 | `payload_too_large` | body > 25MB（服务端不读 body，直接断开） |
| 500 | `transcribe_failed` / `internal_error` | 推理内部错误 |
| 503 | `model_not_ready` | 模型加载中（等待 30s 仍未就绪）或加载失败 |

边界行为（实测）：

- 上限是**包含**边界：body 正好 25MB（26214400 字节）会被接收并尝试解码；25MB+1 字节即 413。
- 413 时服务端**不读 body**，直接回 `Connection: close`，不会把超大请求拉进内存。
- 静音 / 纯噪声：200 + `"text":""`、`"language":""`（不猜语言，避免调用方误判）；
  `duration` 仍是真实音频时长。
- 零字节 body：200 + 空 `text`（不报错）。
- 推理不并发：多个请求排队执行（线程锁），响应按到达顺序依次返回。

## 配置

| 环境变量 | 默认值 | 说明 |
|---|---|---|
| `QIDI_WHISPER_HOST` / `--host` | `127.0.0.1` | 监听地址（**不要改 0.0.0.0**，见隐私） |
| `QIDI_WHISPER_PORT` / `--port` | `18423` | 监听端口（Core 默认同值） |
| `QIDI_WHISPER_MODEL` / `--model` | `small` | 模型尺寸 |
| `QIDI_WHISPER_DEVICE` / `--device` | `cpu` | 推理设备 |
| `QIDI_WHISPER_COMPUTE_TYPE` / `--compute-type` | `int8` | 量化类型 |
| `QIDI_WHISPER_CPU_THREADS` / `--cpu-threads` | `4` | 推理线程数 |
| `QIDI_WHISPER_MAX_BYTES` | `26214400` | body 上限，**只能下调**（契约上限 25MB） |
| `QIDI_WHISPER_LOG_LEVEL` | `INFO` | 日志级别 |
| `QIDI_WHISPER_DOWNLOAD_ROOT` / `--download-root` | HF cache | 模型缓存目录 |
| `QIDI_WHISPER_TMPDIR` | `%t/qidi-whisper`（unit 内设置） | 语音临时文件目录；不可写时自动回退系统临时目录 |
| `HF_ENDPOINT` | `https://hf-mirror.com` | 模型下载镜像（unit 内已设置） |

改端口要同时改 unit 的 `ExecStart --port`（unit 里硬编码 18423，与 Core 契约一致）。

手工前台运行（调试用）：

```bash
HF_ENDPOINT=https://hf-mirror.com ~/.venvs/qidi-whisper/bin/python \
  tools/deploy/whisper/transcribe_service.py --host 127.0.0.1 --port 18423
```

## 隐私说明

- **音频不出本机**：`/transcribe` 只接受 `127.0.0.1` 连接；服务不向任何远端上传音频，
  不做任何统计上报（`HF_HUB_DISABLE_TELEMETRY=1`）。
- **唯一的出网流量是首次下载模型权重**（huggingface / hf-mirror），此后完全离线可用。
- **音频落地仅限临时文件**：每次请求写入临时目录下随机名文件（0600），推理结束（含异常路径）
  立即 `unlink`。unit 里用 `RuntimeDirectory=qidi-whisper` + `QIDI_WHISPER_TMPDIR=%t/qidi-whisper`
  把它钉在**本用户私有 tmpfs**（`/run/user/<uid>/qidi-whisper`，0700，内存盘、随服务停止清空），
  不落在共享的 `/tmp`。
- **不落库、不落日志**：日志只记字节数/字符数/语言/耗时，**从不记录音频内容或转写文本**。
- 转写文本会作为 user prompt 进入会话历史——它与其他 prompt 一样受会话存储策略约束。

## 故障排查

| 现象 | 原因 / 处理 |
|---|---|
| `/health` 长期 `loading` | 首次在下载模型。`journalctl --user -u qidi-whisper -f` 看进度；网络受限检查 `HF_ENDPOINT` |
| `/health` 返回 503 `error` | 模型加载失败，`journalctl` 里有 traceback；常见是磁盘不足或模型缓存损坏 |
| `Cannot assign requested address` 启动即退出 | 端口被占：`ss -ltnp \| grep 18423`，或改 `--port`（须与 Core 配置一致） |
| `Model ... requires ... ; installed av version` / 解码报错 | `av` 被升到了 19.x——**19.x 与 faster-whisper 1.2.1 不兼容**，执行 `~/.venvs/qidi-whisper/bin/pip install 'av==15.1.0'`，或 `bash install.sh --force-deps` |
| 静音/噪声返回「You」「Thank you.」等幻觉 | 不应发生：服务已开 `vad_filter=True`（实测无 VAD 时静音会吐出 "You"）。若复现请检查是否被改回 `vad_filter=False` |
| 请求 413 | 录音超过 25MB。手机侧应限制 60s / 25MB |
| 请求 408/超时（Core 侧 20s 超时） | 转写慢于 20s。**本机实测 `small`+int8 ≈1.5x 实时**（3.1s 音频 → 4.6~4.9s），60s 录音约需 90s，会必然超时。处理：调大 Core 侧超时，或换更小模型（`--model base`/`tiny`，未实测） |
| `systemctl --user` 报 `Failed to connect to bus` | 用户 systemd 未运行（SSH 无 linger 的容器）。先 `loginctl enable-linger $USER`，或前台手动运行 |
| 重装后行为没变 | 确认 `systemctl --user restart qidi-whisper`（`install.sh` 会自动 restart；`--no-start` 不会） |
| 服务重启后不自动起来 | `loginctl show-user $USER -p Linger` 应为 `Linger=yes` |

常用排查命令：

```bash
systemctl --user status qidi-whisper --no-pager
systemctl --user cat qidi-whisper
journalctl --user -u qidi-whisper -n 100 --no-pager
ss -ltnp | grep 18423
~/.venvs/qidi-whisper/bin/python -c "import av, faster_whisper; print(av.__version__, faster_whisper.__version__)"
```

## 性能（本机实测，8 核 / load≈3.4）

| 场景 | 结果 |
|---|---|
| 模型加载（缓存命中） | 6.7s（含 1s 静音预热） |
| 3.1s 中文音频，`beam_size=5` | 4.6~4.9s（≈1.5x 实时） |
| 3.1s 中文音频，`beam_size=1` | 4.6s（几乎无差别，瓶颈不在 beam search） |
| 3s 静音（VAD 生效） | 1.9s，`text=""` |
| 3 个并发请求 | 4.7s / 9.2s / 13.7s——**确认串行推理**（线程锁生效） |

> ⚠️ **20s 超时风险**：Core 侧请求超时是 20s，而本机 `small` 约 1.5x 实时 →
> 超过约 13s 的录音就可能超时。长语音需要调大 Core 超时，或改用更小的模型。
> 手机端 60s 上限只能保证体积不爆，不能保证 20s 内转写完。

## 自测（本机实测）

```bash
python3 -m py_compile tools/deploy/whisper/transcribe_service.py
bash -n tools/deploy/whisper/install.sh

# 前台起服务后用 fixture 打一发
curl -sS -X POST --data-binary @tools/deploy/whisper/fixtures/voice-test.mp3 \
  -H 'Content-Type: audio/mpeg' http://127.0.0.1:18423/transcribe
# -> {"text":"你好,这是语音输入测试。", ...}
```

契约验收项（`docs/mobile/voice1-wechat-audio.md` §2）：中文音频含「语音输入测试」、返回 JSON、
静音返回空 `text`、25MB 上限 413、`install.sh` 可重复执行、`systemd` 服务 `active`。
