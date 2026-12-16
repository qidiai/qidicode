#!/usr/bin/env python3
"""QIDI Whisper sidecar — 本机语音转写服务（Voice-1 Workstream A）。

契约（见 docs/mobile/voice1-wechat-audio.md §2）：

* ``POST /transcribe``   body = 原始音频字节，``Content-Type`` = 音频 mime。
  * 请求体上限 25MB，超限 413。
  * 成功 200：``{"text": "...", "language": "zh", "duration": 1.23}``。
  * 失败 400 / 500，返回 JSON ``{"error": ..., "detail": ...}``。
  * 静音 / 无可识别语音：200 + 空 ``text``（不报错）。
* ``GET /health``       健康检查，返回模型与加载状态。

实现要点：

* 只用标准库 ``http.server``，推理在进程内串行（线程锁），避免 CPU 争抢。
* 模型固定 ``small`` / ``cpu`` / ``int8``，后台线程加载，不阻塞端口监听。
* ``vad_filter=True`` 抑制静音幻觉（实测无 VAD 时静音会输出 "You"）。
* 音频只在本机内存与临时文件之间流转，不写库、不上传任何远端。

运行：``python3 transcribe_service.py --host 127.0.0.1 --port 18423``
"""

from __future__ import annotations

import argparse
import json
import logging
import os
import signal
import socket
import sys
import tempfile
import threading
import time
from http import HTTPStatus
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from urllib.parse import urlsplit

__version__ = "1.0.0"

DEFAULT_HOST = "127.0.0.1"
DEFAULT_PORT = 18423
DEFAULT_MODEL = "small"
DEFAULT_DEVICE = "cpu"
DEFAULT_COMPUTE_TYPE = "int8"
DEFAULT_HF_ENDPOINT = "https://hf-mirror.com"

#: 契约硬上限 25MB（可用环境变量下调，不可上调超过契约值）。
MAX_BODY_BYTES = 25 * 1024 * 1024

#: 模型加载最长等待（秒）。Core 侧请求超时 20s，这里默认给足首启动时间。
MODEL_WAIT_SECONDS = 30.0

_LOG = logging.getLogger("qidi-whisper")

# ---------------------------------------------------------------------------
# 全局状态（加载线程写，请求线程读）
# ---------------------------------------------------------------------------

_STATE_LOCK = threading.Lock()
_STATE = {
    "status": "loading",  # loading | ok | error
    "model": DEFAULT_MODEL,
    "device": DEFAULT_DEVICE,
    "compute_type": DEFAULT_COMPUTE_TYPE,
    "error": None,
    "started_at": time.time(),
    "loaded_at": None,
}

_MODEL_READY = threading.Event()
_MODEL = None  # faster_whisper.WhisperModel

#: 推理串行锁：faster-whisper / ctranslate2 单实例并发不做保护，必须外部串行化。
_INFER_LOCK = threading.Lock()

#: Content-Type -> 临时文件后缀。后缀只作 ffmpeg 探测提示，真实格式由内容决定。
_MIME_SUFFIX = {
    "audio/webm": ".webm",
    "audio/ogg": ".ogg",
    "audio/mp4": ".m4a",
    "audio/x-m4a": ".m4a",
    "audio/m4a": ".m4a",
    "audio/aac": ".aac",
    "audio/mpeg": ".mp3",
    "audio/mp3": ".mp3",
    "audio/wav": ".wav",
    "audio/x-wav": ".wav",
    "audio/wave": ".wav",
    "audio/flac": ".flac",
    "audio/x-flac": ".flac",
    "audio/opus": ".opus",
    "audio/amr": ".amr",
    "audio/3gpp": ".3gp",
    "video/webm": ".webm",
    "video/mp4": ".mp4",
    "application/octet-stream": ".bin",
}

#: 允许的上传类型前缀（拒绝明显不是音频的请求体，直接 400 而不是让 ffmpeg 报错）。
_ALLOWED_MIME_PREFIXES = ("audio/", "video/", "application/octet-stream")


class TranscribeError(Exception):
    """转写失败，``status`` 决定 HTTP 状态码。"""

    def __init__(self, status: int, code: str, detail: str) -> None:
        super().__init__(detail)
        self.status = status
        self.code = code
        self.detail = detail


# ---------------------------------------------------------------------------
# 模型加载
# ---------------------------------------------------------------------------


def _state_snapshot() -> dict:
    with _STATE_LOCK:
        return dict(_STATE)


def _set_state(**kwargs) -> None:
    with _STATE_LOCK:
        _STATE.update(kwargs)


def _normalise_mime(content_type: str) -> str:
    """``audio/webm;codecs=opus`` -> ``audio/webm``。"""
    return (content_type or "").split(";", 1)[0].strip().lower()


def _load_model(args) -> None:
    """后台加载 Whisper 模型；失败时把错误记进状态，``/health`` 变 503。"""
    global _MODEL

    try:
        # 必须在导入/下载前设置镜像，否则 huggingface_hub 走被墙的官方端点。
        os.environ.setdefault("HF_ENDPOINT", DEFAULT_HF_ENDPOINT)

        started = time.time()
        _LOG.info(
            "loading whisper model=%s device=%s compute_type=%s hf_endpoint=%s",
            args.model,
            args.device,
            args.compute_type,
            os.environ.get("HF_ENDPOINT"),
        )

        from faster_whisper import WhisperModel  # 延迟导入：端口先起来

        model = WhisperModel(
            args.model,
            device=args.device,
            compute_type=args.compute_type,
            download_root=args.download_root or None,
            cpu_threads=max(0, args.cpu_threads),
        )

        # 预热：跑一次 1 秒静音，完成 ctranslate2 计算图/线程池初始化，
        # 免得设备上第一个真实请求额外背几百毫秒冷启动。
        try:
            with tempfile.TemporaryDirectory(prefix="qidi-whisper-warm-") as tmp:
                warm_path = os.path.join(tmp, "silence.wav")
                _write_silence_wav(warm_path, seconds=1.0)
                segments, _info = model.transcribe(
                    warm_path, beam_size=1, vad_filter=False
                )
                for _segment in segments:  # 必须消费生成器，推理才会真正执行
                    pass
        except Exception as exc:  # 预热失败不影响服务能力
            _LOG.warning("warmup failed (ignored): %s", exc)

        _MODEL = model
        _set_state(
            status="ok",
            model=args.model,
            device=args.device,
            compute_type=args.compute_type,
            error=None,
            loaded_at=time.time(),
        )
        _LOG.info("model ready in %.2fs", time.time() - started)
    except Exception as exc:  # noqa: BLE001 - 任何加载失败都要能被 /health 读到
        _set_state(status="error", error=f"{type(exc).__name__}: {exc}")
        _LOG.exception("model load failed")
    finally:
        # 无论成败都放行等待者：失败时请求方会拿到明确的 503 而不是干等。
        _MODEL_READY.set()


def _write_silence_wav(path: str, seconds: float = 1.0, sample_rate: int = 16000) -> None:
    """写一个全零 wav，仅用于预热。"""
    import wave

    frames = int(sample_rate * seconds)
    with wave.open(path, "wb") as handle:
        handle.setnchannels(1)
        handle.setsampwidth(2)
        handle.setframerate(sample_rate)
        handle.writeframes(b"\x00\x00" * frames)


# ---------------------------------------------------------------------------
# 转写
# ---------------------------------------------------------------------------


def transcribe_bytes(
    body: bytes, content_type: str, max_wait: float = MODEL_WAIT_SECONDS
) -> dict:
    """把音频字节转成 ``{"text", "language", "duration"}``。

    抛 :class:`TranscribeError` 表示失败（调用方映射成 HTTP 错误）。
    """
    if not body:
        # 零字节请求体：当作"没有语音"，返回空文本而不是报错。
        return {"text": "", "language": "", "duration": 0.0}

    mime = _normalise_mime(content_type)
    if mime and not mime.startswith(_ALLOWED_MIME_PREFIXES):
        raise TranscribeError(
            HTTPStatus.BAD_REQUEST,
            "unsupported_media_type",
            f"unsupported Content-Type: {mime}",
        )

    if not _MODEL_READY.is_set():
        _LOG.info("model still loading, request waits up to %.1fs", max_wait)
        _MODEL_READY.wait(max_wait)

    snapshot = _state_snapshot()
    if _MODEL is None:
        detail = snapshot.get("error") or "model not loaded yet"
        raise TranscribeError(HTTPStatus.SERVICE_UNAVAILABLE, "model_not_ready", detail)

    suffix = _MIME_SUFFIX.get(mime, ".bin")
    tmp_dir = _resolve_tmp_dir()
    path = None
    try:
        with tempfile.NamedTemporaryFile(
            prefix="qidi-whisper-", suffix=suffix, dir=tmp_dir, delete=False
        ) as handle:
            handle.write(body)
            path = handle.name

        started = time.time()
        # 串行推理：同一时刻只允许一个 transcribe 在跑。
        with _INFER_LOCK:
            segments, info = _MODEL.transcribe(
                path,
                beam_size=5,
                temperature=0.0,
                vad_filter=True,  # 静音幻觉抑制（实测必需，见 README）
                condition_on_previous_text=False,
            )
            text = "".join(segment.text for segment in segments).strip()
        elapsed = time.time() - started

        duration = float(getattr(info, "duration", 0.0) or 0.0)
        language = getattr(info, "language", "") or ""
        if not text:
            # 无语音（静音/纯噪声）时不要报一个"猜"出来的语言，避免调用方误判。
            language = ""
        _LOG.info(
            "transcribed %d bytes -> %d chars lang=%s dur=%.2fs in %.2fs",
            len(body),
            len(text),
            language or "?",
            duration,
            elapsed,
        )
        return {
            "text": text,
            "language": language,
            "duration": round(duration, 2),
            "model": snapshot.get("model"),
            "elapsed_ms": int(elapsed * 1000),
        }
    except TranscribeError:
        raise
    except Exception as exc:  # noqa: BLE001 - 解码/推理异常统一映射
        # 无法解码（损坏或非音频数据）归为客户端错误 400，其余归 500。
        message = f"{type(exc).__name__}: {exc}"
        status = (
            HTTPStatus.BAD_REQUEST
            if _looks_like_decode_error(message)
            else HTTPStatus.INTERNAL_SERVER_ERROR
        )
        code = "decode_failed" if status == HTTPStatus.BAD_REQUEST else "transcribe_failed"
        _LOG.warning("transcription failed (%s): %s", code, message)
        raise TranscribeError(status, code, message) from exc
    finally:
        if path:
            try:
                os.unlink(path)
            except OSError:
                pass


def _resolve_tmp_dir() -> str | None:
    """选一个可写目录放语音临时文件。

    优先级：``QIDI_WHISPER_TMPDIR``（unit 里的本用户私有 tmpfs）→ ``TMPDIR`` → 系统默认。
    目录不存在或不可写时回退系统默认，避免临时目录配置错误导致 500。
    """
    for env_name in ("QIDI_WHISPER_TMPDIR", "TMPDIR"):
        candidate = os.environ.get(env_name)
        if not candidate:
            continue
        if os.path.isdir(candidate) and os.access(candidate, os.W_OK | os.X_OK):
            return candidate
        _LOG.warning("%s=%s 不可用，回退系统临时目录", env_name, candidate)
    return None


def _looks_like_decode_error(message: str) -> bool:
    lowered = message.lower()
    needles = (
        "invalid data",
        "could not open",
        "failed to open",
        "unknown format",
        "invalid argument",
        "no such file",
        "decode",
        "av.error",
        "invalid frame",
        "end of file",
    )
    return any(needle in lowered for needle in needles)


# ---------------------------------------------------------------------------
# HTTP 层
# ---------------------------------------------------------------------------


class WhisperHandler(BaseHTTPRequestHandler):
    server_version = f"qidi-whisper/{__version__}"
    sys_version = ""
    protocol_version = "HTTP/1.1"  # 所有响应都带 Content-Length，可保持长连接
    timeout = 60  # 单连接读写超时，避免半截上传把线程挂死

    # -- 日志 ------------------------------------------------------------

    def log_message(self, fmt: str, *args) -> None:
        _LOG.info("%s %s", self.address_string(), fmt % args)

    # -- 响应工具 --------------------------------------------------------

    def _send_json(self, status: int, payload: dict, close: bool = False) -> None:
        body = json.dumps(payload, ensure_ascii=False).encode("utf-8")
        try:
            self.send_response(status)
            self.send_header("Content-Type", "application/json; charset=utf-8")
            self.send_header("Content-Length", str(len(body)))
            self.send_header("Cache-Control", "no-store")
            if close:
                self.send_header("Connection", "close")
                self.close_connection = True
            self.end_headers()
            if self.command != "HEAD":
                self.wfile.write(body)
        except (BrokenPipeError, ConnectionResetError):
            self.close_connection = True

    def _send_error_json(
        self, status: int, code: str, detail: str, close: bool = False
    ) -> None:
        self._send_json(status, {"error": code, "detail": detail}, close=close)

    def _max_body_bytes(self) -> int:
        raw = os.environ.get("QIDI_WHISPER_MAX_BYTES")
        if raw:
            try:
                value = int(raw)
            except ValueError:
                value = 0
            # 只允许收紧，不允许越过契约上限。
            if 0 < value <= MAX_BODY_BYTES:
                return value
            _LOG.warning(
                "ignoring QIDI_WHISPER_MAX_BYTES=%r (must be 1..%d)", raw, MAX_BODY_BYTES
            )
        return MAX_BODY_BYTES

    # -- 路由 ------------------------------------------------------------

    def do_GET(self) -> None:
        path = urlsplit(self.path).path.rstrip("/") or "/"
        if path in ("/health", "/healthz"):
            snapshot = _state_snapshot()
            status = snapshot["status"]
            payload = {
                "status": status,
                "model": snapshot["model"],
                "device": snapshot["device"],
                "compute_type": snapshot["compute_type"],
                "model_loaded": _MODEL is not None,
                "error": snapshot["error"],
                "uptime_seconds": round(time.time() - snapshot["started_at"], 1),
                "version": __version__,
                "pid": os.getpid(),
            }
            self._send_json(
                HTTPStatus.SERVICE_UNAVAILABLE if status == "error" else HTTPStatus.OK,
                payload,
            )
            return
        if path == "/":
            self._send_json(
                HTTPStatus.OK,
                {
                    "service": "qidi-whisper",
                    "version": __version__,
                    "endpoints": ["GET /health", "POST /transcribe"],
                    "max_body_bytes": self._max_body_bytes(),
                    "model": _state_snapshot()["model"],
                },
            )
            return
        self._send_error_json(
            HTTPStatus.NOT_FOUND, "not_found", f"no route for GET {path}", close=True
        )

    def do_POST(self) -> None:
        path = urlsplit(self.path).path.rstrip("/") or "/"
        if path != "/transcribe":
            self._send_error_json(
                HTTPStatus.NOT_FOUND, "not_found", f"no route for POST {path}", close=True
            )
            return

        limit = self._max_body_bytes()
        raw_length = self.headers.get("Content-Length")
        if raw_length is None:
            if "chunked" in (self.headers.get("Transfer-Encoding") or "").lower():
                self._send_error_json(
                    HTTPStatus.BAD_REQUEST,
                    "chunked_not_supported",
                    "send Content-Length; chunked bodies are not supported",
                    close=True,
                )
                return
            self._send_error_json(
                HTTPStatus.LENGTH_REQUIRED,
                "length_required",
                "missing Content-Length",
                close=True,
            )
            return

        try:
            length = int(raw_length)
        except ValueError:
            self._send_error_json(
                HTTPStatus.BAD_REQUEST, "bad_length", f"bad Content-Length: {raw_length}", close=True
            )
            return
        if length < 0:
            self._send_error_json(
                HTTPStatus.BAD_REQUEST, "bad_length", f"bad Content-Length: {raw_length}", close=True
            )
            return

        if length > limit:
            # 不读超大 body：直接 413 并断开，避免把 25MB+ 拉进内存。
            self._send_error_json(
                HTTPStatus.REQUEST_ENTITY_TOO_LARGE,
                "payload_too_large",
                f"body {length} bytes exceeds limit {limit} bytes",
                close=True,
            )
            return

        body = self._read_exact(length)
        if body is None:
            self._send_error_json(
                HTTPStatus.BAD_REQUEST,
                "truncated_body",
                "request body shorter than Content-Length",
                close=True,
            )
            return

        content_type = self.headers.get("Content-Type") or ""
        try:
            result = transcribe_bytes(body, content_type)
        except TranscribeError as exc:
            self._send_error_json(exc.status, exc.code, exc.detail)
            return
        except Exception as exc:  # noqa: BLE001 - 兜底，绝不返回空 500 页
            _LOG.exception("unhandled error in /transcribe")
            self._send_error_json(
                HTTPStatus.INTERNAL_SERVER_ERROR,
                "internal_error",
                f"{type(exc).__name__}: {exc}",
            )
            return

        self._send_json(HTTPStatus.OK, result)

    # -- 请求体读取 ------------------------------------------------------

    def _read_exact(self, length: int) -> bytes | None:
        """按 Content-Length 精确读取，短读返回 None（不阻塞等后续字节）。"""
        if length == 0:
            return b""
        chunks = bytearray()
        remaining = length
        while remaining > 0:
            try:
                chunk = self.rfile.read(min(65536, remaining))
            except (socket.timeout, TimeoutError):
                _LOG.warning("timeout while reading body (%d bytes missing)", remaining)
                return None
            except (BrokenPipeError, ConnectionResetError):
                return None
            if not chunk:
                return None
            chunks += chunk
            remaining -= len(chunk)
        return bytes(chunks)


class WhisperServer(ThreadingHTTPServer):
    daemon_threads = True
    allow_reuse_address = True
    request_queue_size = 16


# ---------------------------------------------------------------------------
# main
# ---------------------------------------------------------------------------


def _parse_args(argv=None):
    parser = argparse.ArgumentParser(
        description="QIDI Whisper sidecar (faster-whisper small / CPU int8)",
    )
    parser.add_argument("--host", default=os.environ.get("QIDI_WHISPER_HOST", DEFAULT_HOST))
    parser.add_argument(
        "--port", type=int, default=int(os.environ.get("QIDI_WHISPER_PORT", DEFAULT_PORT))
    )
    parser.add_argument("--model", default=os.environ.get("QIDI_WHISPER_MODEL", DEFAULT_MODEL))
    parser.add_argument("--device", default=os.environ.get("QIDI_WHISPER_DEVICE", DEFAULT_DEVICE))
    parser.add_argument(
        "--compute-type", default=os.environ.get("QIDI_WHISPER_COMPUTE_TYPE", DEFAULT_COMPUTE_TYPE)
    )
    parser.add_argument(
        "--cpu-threads", type=int, default=int(os.environ.get("QIDI_WHISPER_CPU_THREADS", "4"))
    )
    parser.add_argument(
        "--download-root",
        default=os.environ.get("QIDI_WHISPER_DOWNLOAD_ROOT", ""),
        help="模型缓存目录（默认走 HF cache）",
    )
    parser.add_argument(
        "--log-level", default=os.environ.get("QIDI_WHISPER_LOG_LEVEL", "INFO")
    )
    parser.add_argument("--version", action="store_true", help="打印版本并退出")
    return parser.parse_args(argv)


def main(argv=None) -> int:
    args = _parse_args(argv)
    if args.version:
        print(__version__)
        return 0

    logging.basicConfig(
        level=getattr(logging, str(args.log_level).upper(), logging.INFO),
        format="%(asctime)s %(levelname)s [%(name)s] %(message)s",
        stream=sys.stderr,
    )
    # 镜像必须在模型加载前生效；外部显式设置的值优先。
    os.environ.setdefault("HF_ENDPOINT", DEFAULT_HF_ENDPOINT)

    try:
        server = WhisperServer((args.host, args.port), WhisperHandler)
    except OSError as exc:
        _LOG.error("cannot bind %s:%d — %s", args.host, args.port, exc)
        return 1

    loader = threading.Thread(
        target=_load_model, args=(args,), name="whisper-loader", daemon=True
    )
    loader.start()

    def _shutdown(signum, _frame):
        _LOG.info("received signal %s, shutting down", signum)
        # shutdown() 必须在 serve_forever 之外的线程调用。
        threading.Thread(target=server.shutdown, name="shutdown", daemon=True).start()

    signal.signal(signal.SIGTERM, _shutdown)
    signal.signal(signal.SIGINT, _shutdown)

    _LOG.info(
        "listening on http://%s:%d (model=%s loading in background, version=%s)",
        args.host,
        args.port,
        args.model,
        __version__,
    )
    try:
        server.serve_forever(poll_interval=0.5)
    finally:
        server.server_close()
        _LOG.info("stopped")
    return 0


if __name__ == "__main__":
    sys.exit(main())
