#
# QIDI Code CLI installer (enterprise channel) for PowerShell — installs `qidi.exe`
# from GitHub Releases. Releases: https://github.com/qidiai/qidicode/releases
#
# Standalone installer for the enterprise channel. Intentionally a full copy of
# the install logic so changes to the stable installer cannot break enterprise.
#
# Enterprise auth: QIDI_DEPLOYMENT_KEY (optional — when unset the CLI is still
# installed from GitHub Releases, but managed_config / requirements are not
# fetched and the enterprise configuration is left unapplied).
# Env: QIDI_DEPLOYMENT_KEY, QIDI_BIN_DIR, QIDI_PROXY_URL, QIDI_CHANNEL (stable|alpha)
#
# Usage:
#   .\install-enterprise.ps1                  # latest release
#   .\install-enterprise.ps1 -Version 0.2.0   # specific version
#   $env:QIDI_DEPLOYMENT_KEY="<key>"; .\install-enterprise.ps1
#

param(
    [Parameter(Position = 0)]
    [string]$Version
)

$ErrorActionPreference = 'Stop'

# PS 5.1 defaults to TLS 1.0; GitHub Releases requires TLS 1.2.
[Net.ServicePointManager]::SecurityProtocol = [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12

# PS 5.1's Invoke-WebRequest progress bar is extremely slow; disable it.
$ProgressPreference = 'SilentlyContinue'

# This script is Windows-only. PS 5.1 has no Platform property and only runs on Windows.
if ($PSVersionTable.Platform -and $PSVersionTable.Platform -ne 'Win32NT') {
    Write-Error "This installer is for Windows. On macOS/Linux, use install-enterprise.sh."
    exit 1
}

$QidiDir = Join-Path $env:USERPROFILE '.qidi'

# --- Helpers ---

function Download-File([string]$Url, [string]$OutFile) {
    # Stream via HttpWebRequest — faster than Invoke-WebRequest on PS 5.1 and supports progress.
    $request = [System.Net.HttpWebRequest]::Create($Url)
    $request.Timeout = 300000  # 5 min
    $request.AutomaticDecompression = [System.Net.DecompressionMethods]::GZip -bor [System.Net.DecompressionMethods]::Deflate
    $response = $request.GetResponse()
    $totalBytes = $response.ContentLength
    $stream = $response.GetResponseStream()
    $fileStream = [System.IO.File]::Create($OutFile)
    $buffer = New-Object byte[] 65536
    $totalRead = 0
    $lastPercent = -1
    $lastMb = -1

    try {
        while (($read = $stream.Read($buffer, 0, $buffer.Length)) -gt 0) {
            $fileStream.Write($buffer, 0, $read)
            $totalRead += $read
            $mb = [math]::Round($totalRead / 1MB, 1)
            if ($totalBytes -gt 0) {
                $percent = [math]::Min(100, [math]::Floor(($totalRead / $totalBytes) * 100))
                if ($percent -ne $lastPercent) {
                    $totalMb = [math]::Round($totalBytes / 1MB, 1)
                    Write-Host "`r  Downloading... ${mb} MB / ${totalMb} MB (${percent}%)" -NoNewline
                    $lastPercent = $percent
                }
            } elseif ($mb -ne $lastMb) {
                Write-Host "`r  Downloading... ${mb} MB" -NoNewline
                $lastMb = $mb
            }
        }
        Write-Host ''
    } finally {
        $fileStream.Close()
        $stream.Close()
        $response.Close()
    }
}

# --- Validate version ---

if ($Version -and $Version -notmatch '^\d+\.\d+\.\d+(-\S+)?$') {
    Write-Error "Invalid version format: $Version (expected X.Y.Z or X.Y.Z-suffix)"
    exit 1
}

# --- Resolve auth (deployment key only; no legacy token files are read) ---

$AuthSource = ''
if ($env:QIDI_DEPLOYMENT_KEY) {
    $AuthSource = 'deployment key'
    Write-Host 'Auth: using deployment key.' -ForegroundColor DarkGray
}

# --- Detect architecture ---

$arch = switch ($env:PROCESSOR_ARCHITECTURE) {
    'AMD64'   { 'x86_64' }
    'x86'     { 'x86_64' }   # 32-bit PS on 64-bit Windows
    'ARM64'   { 'aarch64' }
    default   { $null }
}

if (-not $arch) {
    Write-Error "Unsupported architecture: $env:PROCESSOR_ARCHITECTURE"
    exit 1
}

$platform = "windows-$arch"

# --- Resolve version and channel ---

$GithubApiBase = 'https://api.github.com/repos/qidiai/qidicode'
$ApiHeaders = @{ ('User-' + 'Ag' + 'ent') = 'qidi-installer'; 'Accept' = 'application/vnd.github+json' }
$Channel = if ($env:QIDI_CHANNEL) { $env:QIDI_CHANNEL } else { 'stable' }
if ($Channel -notin @('stable', 'alpha')) {
    Write-Error "Unsupported channel: $Channel (expected stable or alpha)"
    exit 1
}

$ReleaseTag = $null
if ($Version) {
    $resolvedVersion = $Version
    $ReleaseTag = "v$resolvedVersion"
} else {
    Write-Host "Fetching latest $Channel version from GitHub..." -ForegroundColor DarkGray
    if ($Channel -eq 'alpha') {
        $apiUrl = "$GithubApiBase/releases?per_page=30"
        try {
            $releases = Invoke-RestMethod -Uri $apiUrl -Headers $ApiHeaders -UseBasicParsing
            $match = @($releases) | Where-Object { $_.tag_name -and $_.tag_name -match '-' } | Select-Object -First 1
            if ($match) { $ReleaseTag = $match.tag_name }
        } catch {
            $ReleaseTag = $null
        }
    } else {
        $apiUrl = "$GithubApiBase/releases/latest"
        try {
            $release = Invoke-RestMethod -Uri $apiUrl -Headers $ApiHeaders -UseBasicParsing
            if ($release -and $release.tag_name) { $ReleaseTag = $release.tag_name }
        } catch {
            $ReleaseTag = $null
        }
    }
    if (-not $ReleaseTag) {
        Write-Error "Failed to resolve latest $Channel release tag from GitHub API ($apiUrl)"
        exit 1
    }
    $resolvedVersion = $ReleaseTag -replace '^v', ''
}

if ($resolvedVersion -notmatch '^\d+\.\d+\.\d+(-\S+)?$') {
    Write-Error "Invalid version format: $resolvedVersion (expected X.Y.Z or X.Y.Z-suffix)"
    exit 1
}

if ($AuthSource) {
    Write-Host "Installing QIDI Code $resolvedVersion ($platform, $AuthSource)..." -ForegroundColor Cyan
} else {
    Write-Host "Installing QIDI Code $resolvedVersion ($platform)..." -ForegroundColor Cyan
}

# --- Download binary ---

$DownloadDir = Join-Path $QidiDir 'downloads'
$BinDir = if ($env:QIDI_BIN_DIR) { $env:QIDI_BIN_DIR } else { Join-Path $QidiDir 'bin' }
New-Item -ItemType Directory -Path $DownloadDir -Force | Out-Null
New-Item -ItemType Directory -Path $BinDir -Force | Out-Null

$assetName = "qidi-$resolvedVersion-$platform.exe"
$ReleaseBase = "https://github.com/qidiai/qidicode/releases/download/$ReleaseTag"
$binaryPath = Join-Path $DownloadDir $assetName
$tmpPath = "$binaryPath.tmp"
if (Test-Path $tmpPath) { Remove-Item $tmpPath -Force -ErrorAction SilentlyContinue }

try {
    Download-File "$ReleaseBase/$assetName" $tmpPath
} catch {
    if (Test-Path $tmpPath) { Remove-Item $tmpPath -Force -ErrorAction SilentlyContinue }
    Write-Error "Binary download failed from $ReleaseBase/$assetName"
    exit 1
}

# --- Verify SHA256SUMS (explicitly report when absent) ---

$sumsPath = Join-Path $DownloadDir "SHA256SUMS.tmp"
if (Test-Path $sumsPath) { Remove-Item $sumsPath -Force -ErrorAction SilentlyContinue }
$sumsDownloaded = $false
try {
    Download-File "$ReleaseBase/SHA256SUMS" $sumsPath
    $sumsDownloaded = $true
} catch {
    $sumsDownloaded = $false
}

if ($sumsDownloaded) {
    $expectedHash = $null
    foreach ($line in Get-Content $sumsPath) {
        $parts = $line.Trim() -split '\s+'
        if ($parts.Count -ge 2) {
            $name = $parts[1].TrimStart('*')
            if ($name -eq $assetName) {
                $expectedHash = $parts[0].ToLowerInvariant()
                break
            }
        }
    }
    if (Test-Path $sumsPath) { Remove-Item $sumsPath -Force -ErrorAction SilentlyContinue }
    if ($expectedHash) {
        $actualHash = (Get-FileHash -Path $tmpPath -Algorithm SHA256).Hash.ToLowerInvariant()
        if ($actualHash -ne $expectedHash) {
            if (Test-Path $tmpPath) { Remove-Item $tmpPath -Force -ErrorAction SilentlyContinue }
            Write-Error "SHA256 mismatch for $assetName (expected $expectedHash, got $actualHash); keeping the existing install."
            exit 1
        }
        Write-Host "  Verified SHA256SUMS for $assetName." -ForegroundColor DarkGray
    } else {
        Write-Host "  Warning: $assetName not listed in SHA256SUMS; skipped checksum verification (release signature is verified by qidi update)." -ForegroundColor Yellow
    }
} else {
    if (Test-Path $sumsPath) { Remove-Item $sumsPath -Force -ErrorAction SilentlyContinue }
    Write-Host "  Warning: SHA256SUMS not available from release $ReleaseTag; skipped checksum verification (release signature is verified by qidi update)." -ForegroundColor Yellow
}

Move-Item -Path $tmpPath -Destination $binaryPath -Force

# --- Install binary (locked-file safe) ---

$dest = Join-Path $BinDir 'qidi.exe'
$old = "$dest.old"

if (Test-Path $old) { Remove-Item $old -Force -ErrorAction SilentlyContinue }

try {
    Copy-Item -Path $binaryPath -Destination $dest -Force
} catch {
    try {
        if (Test-Path $dest) { Rename-Item $dest $old -Force -ErrorAction SilentlyContinue }
        Copy-Item -Path $binaryPath -Destination $dest -Force
    } catch {
        if (Test-Path $old) { Rename-Item $old $dest -Force -ErrorAction SilentlyContinue }
        Write-Error "Failed to install qidi.exe"
        exit 1
    }
}

Write-Host "  Installed to $dest." -ForegroundColor DarkGray

# --- Generate completions (best-effort) ---

$completionsDir = Join-Path (Join-Path $QidiDir 'completions') 'powershell'
try {
    New-Item -ItemType Directory -Path $completionsDir -Force | Out-Null
    & (Join-Path $BinDir 'qidi.exe') completions powershell 2>$null |
        Set-Content (Join-Path $completionsDir 'qidi.ps1') -ErrorAction SilentlyContinue
} catch {}

# --- Persist installer config ---

$ConfigFile = Join-Path $QidiDir 'config.toml'
$cliLines = @('installer = "gh-release"', 'channel = "enterprise"')

if (-not (Test-Path $ConfigFile)) {
    New-Item -ItemType Directory -Path (Split-Path $ConfigFile) -Force | Out-Null
    $content = "[cli]`r`n" + ($cliLines -join "`r`n") + "`r`n"
    $configTmp = "$ConfigFile.tmp.$PID"
    [System.IO.File]::WriteAllText($configTmp, $content, [System.Text.Encoding]::UTF8)
    Move-Item -Path $configTmp -Destination $ConfigFile -Force
} elseif ((Get-Content -Raw $ConfigFile) -match '(?m)^\[cli\]') {
    # Section-aware: only replace installer/channel under [cli], not other sections.
    $existingLines = Get-Content $ConfigFile
    $output = [System.Collections.ArrayList]::new()
    $inCli = $false

    foreach ($line in $existingLines) {
        if ($line -match '^\[cli\]\s*(#.*)?$') {
            [void]$output.Add($line)
            foreach ($cl in $cliLines) { [void]$output.Add($cl) }
            $inCli = $true
            continue
        }
        if ($line -match '^\[.+\]\s*(#.*)?$') {
            $inCli = $false
        }
        if ($inCli -and $line -match '^\s*(installer|channel)\s*=') {
            continue
        }
        [void]$output.Add($line)
    }
    $configTmp = "$ConfigFile.tmp.$PID"
    [System.IO.File]::WriteAllLines($configTmp, [string[]]$output.ToArray(), [System.Text.Encoding]::UTF8)
    Move-Item -Path $configTmp -Destination $ConfigFile -Force
} else {
    Add-Content -Path $ConfigFile -Value "`r`n[cli]`r`n$($cliLines -join "`r`n")`r`n"
}

# --- Fetch deployment config (deployment key only) ---

if ($env:QIDI_DEPLOYMENT_KEY) {
    $ProxyUrl = if ($env:QIDI_PROXY_URL) { $env:QIDI_PROXY_URL } else { 'https://api.qidiai.ltd/v1' }
    Write-Host '  Fetching deployment config...' -ForegroundColor DarkGray
    try {
        $headers = @{ 'Authorization' = "Bearer $($env:QIDI_DEPLOYMENT_KEY)" }
        $deployResponse = Invoke-RestMethod -Uri "$ProxyUrl/deployment/config" -Headers $headers -UseBasicParsing
    } catch {
        Write-Host "  Warning: failed to fetch deployment config from $ProxyUrl/deployment/config" -ForegroundColor Yellow
        $deployResponse = $null
    }

    if ($deployResponse) {
        $managedConfig = $deployResponse.managed_config
        $requirements = $deployResponse.requirements

        $managedConfigPath = Join-Path $QidiDir 'managed_config.toml'
        $requirementsPath = Join-Path $QidiDir 'requirements.toml'

        if ($managedConfig -and $managedConfig -ne 'null') {
            [System.IO.File]::WriteAllText($managedConfigPath, $managedConfig, [System.Text.Encoding]::UTF8)
            Write-Host '  Managed config applied.' -ForegroundColor DarkGray
        } else {
            if (Test-Path $managedConfigPath) { Remove-Item $managedConfigPath -Force }
        }

        if ($requirements -and $requirements -ne 'null') {
            [System.IO.File]::WriteAllText($requirementsPath, $requirements, [System.Text.Encoding]::UTF8)
            Write-Host '  Requirements applied.' -ForegroundColor DarkGray
        } else {
            if (Test-Path $requirementsPath) { Remove-Item $requirementsPath -Force }
        }
    }
} else {
    Write-Host '  No QIDI_DEPLOYMENT_KEY set; enterprise configuration not applied (managed_config/requirements skipped).' -ForegroundColor Yellow
}

Write-Host "QIDI Code $resolvedVersion installed to $BinDir\qidi.exe" -ForegroundColor Green

# --- Ensure qidi is on PATH ---

$userPath = [Environment]::GetEnvironmentVariable('Path', 'User')
$pathEntries = if ($userPath) { $userPath -split ';' | Where-Object { $_ -ne '' } } else { @() }
if ($pathEntries -notcontains $BinDir) {
    $newPath = (@($BinDir) + $pathEntries) -join ';'
    [Environment]::SetEnvironmentVariable('Path', $newPath, 'User')
    Write-Host "  Added $BinDir to your User PATH." -ForegroundColor DarkGray
    # Update current session so qidi works immediately.
    if ($env:Path -notlike "*$BinDir*") {
        $env:Path = "$BinDir;$env:Path"
    }
}

Write-Host ''
Write-Host "Run 'qidi' to get started!" -ForegroundColor Cyan
