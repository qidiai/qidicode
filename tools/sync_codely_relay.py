#!/usr/bin/env python3
# -*- coding: utf-8 -*-
"""
sync_codely_relay.py -- 一键同步云端中继 (codely-relay-server, luyou.qidiai.ltd:8443)
的模型到 QIDI Code 的 default_models.json。

与 sync_codely_222.py (局域网 192.168.1.222) 对应，本脚本面向云端中继：
  - 拉取 https://luyou.qidiai.ltd:8443/v1/models (Bearer: $CODELY_PROXY_API_KEY)
  - 每个模型生成一条目录条目：
      id          唯一目录键，形如 "relay-<owner>-<slug 净化>" (避免跨 owner 重名冲突)
      model       路由 slug，原样使用中继返回的 id (API 请求时发送)
      name        展示名 "<Pretty> (<Owner>)"，保证跨渠道唯一
      group       渠道商标签 = 上游 owner (owned_by)，供 /model 选择器「按渠道商」折叠
      base_url    https://luyou.qidiai.ltd:8443/v1
      env_key     CODELY_PROXY_API_KEY
      api_backend chat_completions / auth_scheme bearer / supported_in_api true
  - 同时给现有非中继条目按 base_url 启发式补 group (xAI/Anthropic/OpenAI/Moonshot/CodeLy LAN 222)
  - 幂等：重跑会先移除旧的 "relay-" 条目再按最新清单重建
  - 写文件前自动备份到 <file>.bak-<timestamp>

用法:
  python sync_codely_relay.py                # 同步 default_models.json
  python sync_codely_relay.py --dry-run      # 只预览，不写文件
  python sync_codely_relay.py --endpoint https://host:port   # 自定义端点
  python sync_codely_relay.py --no-group-existing           # 不给现有条目补 group

依赖:仅 Python 3.11+ 标准库 (urllib 拉取, json 处理, 无第三方)。
"""
from __future__ import annotations

import argparse
import json
import os
import re
import shutil
import sys
import time
import urllib.request

DEFAULT_ENDPOINT = "https://luyou.qidiai.ltd:8443"
REPO_ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
DEFAULT_MODELS_JSON = os.path.join(REPO_ROOT, "crates", "codegen", "cf-models", "default_models.json")
API_KEY_ENV = "CODELY_PROXY_API_KEY"
ID_PREFIX = "relay-"
DEFAULT_CTX = 128000

# 上游 owner -> 渠道商展示标签
OWNER_LABELS = {
    "codely-pool": "CodeLy Pool",
    "amd": "AMD",
    "apigoto": "ApiGoto",
    "modelscope": "ModelScope",
    "kimi-ai": "Kimi",
    "intern": "Intern",
    "agnes": "Agnes",
    "sensenova": "SenseNova",
    "r4": "R4",
    "opencode": "OpenCode",
    "antling": "AntLing",
    "unisound": "UniSound",
    "openrouter": "OpenRouter",
    "stepplan": "StepPlan",
    "52duck": "52Duck",
    "npu": "NPU",
    "smtell": "SmTelL",
}

# 现有条目 base_url -> group 标签
EXISTING_GROUP_BY_URL = [
    ("192.168.1.222", "CodeLy LAN 222"),
    ("anthropic.com", "Anthropic"),
    ("openai.com", "OpenAI"),
    ("moonshot.cn", "Moonshot"),
]


def log(msg: str) -> None:
    print(msg, flush=True)


def backup(path: str) -> str:
    dst = f"{path}.bak-{time.strftime('%Y%m%d-%H%M%S')}"
    shutil.copy2(path, dst)
    return dst


def fetch_models(endpoint: str, api_key: str) -> list[dict]:
    url = f"{endpoint.rstrip('/')}/v1/models"
    req = urllib.request.Request(url, headers={"Authorization": f"Bearer {api_key}"})
    with urllib.request.urlopen(req, timeout=30) as resp:
        data = json.loads(resp.read().decode("utf-8"))
    return data.get("data", [])


_ACRONYMS = {
    "glm": "GLM", "gpt": "GPT", "ai": "AI", "vl": "VL", "k3": "K3",
    "k2": "K2", "v3": "V3", "v4": "V4", "v5": "V5", "cpu": "CPU", "npu": "NPU",
    "asr": "ASR", "tts": "TTS", "ocr": "OCR", "api": "API", "llm": "LLM",
    "deepseek": "DeepSeek", "kimi": "Kimi", "qwen": "Qwen", "minimax": "MiniMax",
    "codely": "CodeLy", "grok": "Grok", "claude": "Claude", "gemini": "Gemini",
    "doubao": "Doubao", "ernie": "ERNIE", "longcat": "LongCat", "intern": "Intern",
    "agnes": "Agnes", "ming": "Ming", "ling": "Ling", "mimo": "MiMo",
    "minicpm": "MiniCPM", "gemma": "Gemma", "mistral": "Mistral",
    "nemotron": "Nemotron", "exo": "Exo", "u1": "U1", "u2": "U2", "d3": "D3",
    "m3": "M3", "m1": "M1", "m2": "M2", "r4": "R4", "s1": "S1", "s2": "S2",
    "a3b": "A3B", "a4b": "A4B", "a17b": "A17B", "a22b": "A22B", "a10b": "A10B",
    "pt": "PT", "hy": "Hy", "sol": "Sol", "max": "Max",
}


def pretty_name(slug: str) -> str:
    """把中继 slug 转成可读展示名 (去掉 owner 前缀，按 token 美化)。"""
    s = slug
    if "/" in s:  # 去掉 "owner/" 命名空间前缀 (owner 已在 group/后缀里体现)
        s = s.split("/", 1)[1]
    s = s.replace(":free", " free").replace(":", " ")
    tokens = re.split(r"[-_ ]+", s)
    out: list[str] = []
    for t in tokens:
        if not t:
            continue
        low = t.lower()
        if low in _ACRONYMS:
            out.append(_ACRONYMS[low])
        elif re.fullmatch(r"[vV]\d+(\.\d+)*", t):
            out.append(t.upper())
        elif re.fullmatch(r"\d+(\.\d+)*[a-zA-Z]*", t):
            out.append(t)
        else:
            out.append(t[:1].upper() + t[1:])
    return " ".join(out) if out else slug


def sanitize_id(s: str) -> str:
    return re.sub(r"[^A-Za-z0-9]+", "-", s).strip("-")


# 模型族 -> 上下文窗口。slug 里没有 "1m"/"256k" 字样、但上游实际为长上下文的，
# 在这里显式登记，避免被 DEFAULT_CTX 误填成 128K。
CONTEXT_WINDOW_FAMILIES = [
    # Stepfun 全系（Step-3.5/3.7/5、stepfun-ai/*、step-5-ga-alpha*）
    ("step", 1048576),
]


def context_window_for(slug: str) -> int:
    low = slug.lower()
    if "256k" in low:
        return 262144
    if "1m" in low:
        return 1048576
    for prefix, ctx in CONTEXT_WINDOW_FAMILIES:
        if low.startswith(prefix):
            return ctx
    return DEFAULT_CTX


def build_relay_entry(model_id: str, owner: str, endpoint: str) -> dict:
    owner_label = OWNER_LABELS.get(owner, owner.replace("-", " ").title())
    catalog_id = f"{ID_PREFIX}{sanitize_id(owner)}-{sanitize_id(model_id)}"
    pretty = pretty_name(model_id)
    name = f"{pretty} ({owner_label})"
    return {
        "id": catalog_id,
        "model": model_id,
        "name": name,
        "description": f"{pretty} via cloud relay {endpoint} [{owner}]",
        "base_url": f"{endpoint.rstrip('/')}/v1",
        "context_window": context_window_for(model_id),
        "api_backend": "chat_completions",
        "env_key": API_KEY_ENV,
        "auth_scheme": "bearer",
        "supported_in_api": True,
        "group": owner_label,
    }


def group_for_existing(entry: dict) -> str | None:
    """按 base_url 启发式给现有条目补 group；无 base_url 视为 xAI。"""
    if entry.get("group"):
        return None
    base = (entry.get("base_url") or "").lower()
    for needle, label in EXISTING_GROUP_BY_URL:
        if needle in base:
            return label
    if not base:
        return "xAI"
    return None


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--endpoint", default=DEFAULT_ENDPOINT)
    ap.add_argument("--dry-run", action="store_true")
    ap.add_argument("--no-group-existing", action="store_true")
    ap.add_argument("--file", default=DEFAULT_MODELS_JSON)
    args = ap.parse_args()

    api_key = os.environ.get(API_KEY_ENV, "")
    if not api_key:
        log(f"ERROR: env {API_KEY_ENV} not set")
        return 2

    with open(args.file, "r", encoding="utf-8") as f:
        root = json.load(f)

    models = root.get("models", [])
    existing = [m for m in models if not str(m.get("id", "")).startswith(ID_PREFIX)]

    grouped = 0
    if not args.no_group_existing:
        for m in existing:
            g = group_for_existing(m)
            if g:
                m["group"] = g
                grouped += 1

    rows = fetch_models(args.endpoint, api_key)
    relay_entries = [build_relay_entry(r["id"], r.get("owned_by", "unknown"), args.endpoint) for r in rows]

    # 兜底去重：极少数 slug 净化后仍可能碰撞，追加 -2/-3...
    seen: dict[str, int] = {}
    for e in relay_entries:
        base = e["id"]
        if base in seen:
            seen[base] += 1
            e["id"] = f"{base}-{seen[base]}"
        else:
            seen[base] = 1

    ids = [m.get("id") or m.get("model") for m in existing] + [e["id"] for e in relay_entries]
    dup = {i for i in ids if ids.count(i) > 1}
    if dup:
        log(f"ERROR: duplicate catalog id: {sorted(dup)}")
        return 3

    new_models = existing + relay_entries
    log(f"existing entries: {len(existing)} (grouped {grouped})")
    log(f"relay entries: {len(relay_entries)} (from {args.endpoint})")
    owners: dict[str, int] = {}
    for e in relay_entries:
        owners[e["group"]] = owners.get(e["group"], 0) + 1
    for o in sorted(owners):
        log(f"    {o}: {owners[o]}")
    log(f"total models: {len(new_models)}")

    if args.dry_run:
        log("(dry-run, not written)")
        return 0

    root["models"] = new_models
    dst = backup(args.file)
    log(f"backup -> {dst}")
    with open(args.file, "w", encoding="utf-8") as f:
        json.dump(root, f, ensure_ascii=False, indent=2)
        f.write("\n")
    log(f"written {args.file}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
