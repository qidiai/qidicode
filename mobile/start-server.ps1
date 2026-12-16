# QIDI iPhone 一键启动（Windows）: qidi agent serve + 静态托管 + 打印扫码链接（一次性配对码）
#
# 用法: powershell -File start-server.ps1 [-LinkOnly] [-DeviceName <名称>] [-Secret <密钥>] [-SessionCwd <目录>]
#
#   -LinkOnly    只生成一次性配对码并打印链接，不启动 serve / 静态托管
#   -DeviceName  配对码绑定的设备名（可选）
#
# 链接形态（I4-A4）: qidi://pair#u=<ws 地址>&p=<一次性配对码>&c=<会话目录>&go=1
#   扫码直接唤起已安装的 QIDI App（qidi scheme）；另起一行打印浏览器兜底
#   http://<LAN_IP>:8419/（不含配对码/密钥，需手填三项）。
# 配对码 5 分钟内有效且只能用一次；本脚本从不打印访问密钥（legacy secret 只喂给 serve）。
param(
  [string]$Secret = "",
  [string]$SessionCwd = "",
  [string]$DeviceName = "",
  [switch]$LinkOnly
)
$ErrorActionPreference = "Stop"
$here = Split-Path -Parent $MyInvocation.MyCommand.Path
Set-Location $here

if (-not $Secret) {
  $bytes = New-Object byte[] 16
  [System.Security.Cryptography.RandomNumberGenerator]::Create().GetBytes($bytes)
  $Secret = ($bytes | ForEach-Object { $_.ToString("x2") }) -join ""
}
if (-not $SessionCwd) { $SessionCwd = (Resolve-Path "$here\..").Path }

$WS_PORT = 2419
$WEB_PORT = 8419
$PAIRING_TTL_SECS = 300

# 局域网 IP（取默认路由出口）
$LAN_IP = (Get-NetIPConfiguration | Where-Object { $_.IPv4DefaultGateway } |
  Select-Object -ExpandProperty IPv4Address | Select-Object -First 1).IPAddress
if (-not $LAN_IP) { $LAN_IP = "127.0.0.1" }

# qidi 可执行文件：PATH 或本目录上级的 qidi.exe
$qidi = (Get-Command qidi -ErrorAction SilentlyContinue).Source
if (-not $qidi) { $qidi = (Resolve-Path "$here\..\qidi.exe").Path }

# 用 `qidi agent pairing create --json` 生成一次性配对码，返回 { code, expiresAt, deviceName }。
# 输出契约见 docs/mobile/i4-a2-pairing-keystore.md §1.2：明文码只出现一次。
function New-PairingCode {
  $qidiArgs = @("agent", "pairing", "create", "--json")
  if ($DeviceName) { $qidiArgs += @("--device-name", $DeviceName) }
  $raw = & $qidi @qidiArgs 2>$null
  if ($LASTEXITCODE -ne 0 -or -not $raw) { return $null }
  $jsonLine = ($raw | Where-Object { $_ -match '^\s*\{' } | Select-Object -First 1)
  if (-not $jsonLine) { return $null }
  try { $obj = $jsonLine | ConvertFrom-Json } catch { return $null }
  if (-not $obj -or -not $obj.code) { return $null }
  return $obj
}

function Write-PairingFailureHint {
  Write-Host "请在电脑上手动生成配对码，然后把链接里的 p= 换成新码：" -ForegroundColor Yellow
  if ($DeviceName) {
    Write-Host "  qidi agent pairing create --json --device-name `"$DeviceName`""
  } else {
    Write-Host "  qidi agent pairing create --json"
  }
}

if ($LinkOnly) { Write-Host "==> -LinkOnly：只生成配对码与链接，不启动 serve / 静态托管" }

if (-not $LinkOnly) {
  Write-Host "==> 启动 qidi agent serve (0.0.0.0:$WS_PORT)"
  $env:QIDI_AGENT_SECRET = $Secret
  Start-Process -FilePath $qidi -ArgumentList @("agent","serve","--bind","0.0.0.0:$WS_PORT","--secret",$Secret) `
    -WindowStyle Hidden -RedirectStandardOutput "$env:TEMP\qidi-serve.log" -RedirectStandardError "$env:TEMP\qidi-serve.err.log"

  $python = (Get-Command python -ErrorAction SilentlyContinue).Source
  if (-not $python) { $python = (Get-Command py -ErrorAction SilentlyContinue).Source }
  if (-not $python) { Write-Error "找不到 python。请先安装 Python 3 或改用手机直接打开 index.html（file:// 模式需手填三项）。" ; exit 1 }

  Write-Host "==> 启动静态托管 (0.0.0.0:$WEB_PORT)"
  Start-Process -FilePath $python -ArgumentList @("-m","http.server","$WEB_PORT","--bind","0.0.0.0") `
    -WorkingDirectory $here -WindowStyle Hidden -RedirectStandardOutput "$env:TEMP\qidi-web.log"
}

$pairing = New-PairingCode
if (-not $pairing) {
  Write-Host "错误: 生成配对码失败（$qidi agent pairing create --json）" -ForegroundColor Red
  Write-PairingFailureHint
  if (-not $LinkOnly) { Write-Host "注意: 上面启动的 serve / 静态托管仍在运行，请手动结束 qidi 与 python 进程。" }
  exit 1
}

$enc = [uri]::EscapeDataString
# qidi://pair#... 由 Android 原生层转成页面 hash；浏览器兜底地址另行打印（不含配对码/密钥）。
$link = "qidi://pair#u=$( $enc "ws://${LAN_IP}:${WS_PORT}/ws" )&p=$($pairing.code)&c=$( $enc $SessionCwd )&go=1"
$webUrl = "http://${LAN_IP}:${WEB_PORT}/"

Write-Host ""
Write-Host "=============== 手机扫码即连 ==============="
Write-Host $link
Write-Host "==========================================="
Write-Host "浏览器兜底（未装 App 时用；不含配对码/密钥，需手填三项）: $webUrl"
Write-Host "会话目录: $SessionCwd"
Write-Host "配对码:   $($pairing.code)"
$expires = if ($pairing.expiresAt) { $pairing.expiresAt } else { "未知" }
Write-Host "过期时间: $expires（生成后 $PAIRING_TTL_SECS 秒内有效，单次使用，扫码即消耗）"
Write-Host "配对码只在此处打印一次：不要截图外传，过期/用过请重新运行本脚本。"
Write-Host ""
Write-Host "手机与电脑需在同一局域网；WS 为明文，请勿暴露到公网。"
Write-Host "手机上已装 QIDI App（com.qidicode.remote）→ 直接扫上面的 qidi://pair 二维码，打开即连。"
Write-Host "未装 App → 浏览器打开上面的兜底地址，手填服务器地址/密钥/项目路径。"
Write-Host "访问密钥（legacy secret）只在 serve 侧使用，本脚本不打印它；它仅作逃生口，不要外传。"
if ($LinkOnly) {
  Write-Host "注意: 本模式没有启动任何服务；扫码前请先运行不带 -LinkOnly 的 start-server.ps1。"
} else {
  Write-Host "停止服务: 结束 qidi 与 python 进程即可。"
}
