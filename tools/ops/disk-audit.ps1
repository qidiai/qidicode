<#
.SYNOPSIS
  Read-only disk budget audit for the qidicode dev machine (Windows).

.DESCRIPTION
  Reports free space, known hot spots (old qidi.exe backups, update temp files)
  and optionally top-level directory sizes with -Deep.
  Never deletes or moves anything.

.PARAMETER RepoRoot
  Workspace root. Defaults to two levels above this script.

.PARAMETER MinFreeGb
  Warn when a drive has less free space than this. Default: 80 GB.

.PARAMETER Deep
  Also scan target/, target/tmp/ and ~/.cargo/registry recursively. Slow.
#>
param(
    [string]$RepoRoot = (Resolve-Path (Join-Path $PSScriptRoot '..\..')).Path,
    [double]$MinFreeGb = 80,
    [switch]$Deep
)

$ErrorActionPreference = 'Stop'

function Format-Gb([double]$Bytes) {
    if ($Bytes -eq $null) { return '0.0 GB' }
    return ('{0:N1} GB' -f ($Bytes / 1GB))
}

$warn = 0

Write-Host '== Drives =='
$relevantDrives = @()
foreach ($p in @($RepoRoot, $env:USERPROFILE)) {
    if ($p -and (Test-Path $p)) {
        $relevantDrives += (Get-Item $p).PSDrive.Name
    }
}
Get-PSDrive -PSProvider FileSystem | Where-Object { $_.Used -ne $null -and ($_.Used + $_.Free) -gt 0 } | ForEach-Object {
    $freeGb = $_.Free / 1GB
    $totalGb = ($_.Used + $_.Free) / 1GB
    if (($relevantDrives -contains $_.Name) -and ($freeGb -lt $MinFreeGb)) {
        $flag = ' [LOW]'
        $warn++
    } else {
        $flag = ''
    }
    Write-Host ('{0}: free {1:N1} GB / total {2:N1} GB{3}' -f $_.Name, $freeGb, $totalGb, $flag)
}

$release = Join-Path $RepoRoot 'target\release'
if (Test-Path $release) {
    $backups = @(Get-ChildItem -Path $release -Filter 'qidi.exe.*' -File -ErrorAction SilentlyContinue)
    if ($backups.Count -gt 0) {
        $sum = ($backups | Measure-Object Length -Sum).Sum
        Write-Host ('== Old qidi.exe backups: {0} files, {1} (keep <= 2) ==' -f $backups.Count, (Format-Gb $sum))
        $backups | Sort-Object LastWriteTime -Descending | ForEach-Object {
            Write-Host ('  {0}  {1}' -f (Format-Gb $_.Length), $_.Name)
        }
        if ($backups.Count -gt 2) { $warn++ }
    }
}

$worktreeTmp = Join-Path $RepoRoot 'target\tmp'
if (Test-Path $worktreeTmp) {
    $targets = @(Get-ChildItem -Path $worktreeTmp -Directory -ErrorAction SilentlyContinue |
        Where-Object { Test-Path (Join-Path $_.FullName 'target') } |
        ForEach-Object { Join-Path $_.FullName 'target' })
    if ($targets.Count -gt 0) {
        Write-Host ('== Worktree target dirs under target/tmp: {0} (review before removing) ==' -f $targets.Count)
        $targets | ForEach-Object { Write-Host ('  {0}' -f $_) }
    }
}

if ($env:USERPROFILE) {
    $downloads = Join-Path $env:USERPROFILE '.qidi\downloads'
    if (Test-Path $downloads) {
        $tmp = @(Get-ChildItem -Path $downloads -Filter '*.tmp' -File -ErrorAction SilentlyContinue)
        if ($tmp.Count -gt 0) {
            $sum = ($tmp | Measure-Object Length -Sum).Sum
            Write-Host ('== Update temp files: {0} files, {1} (remove only when no qidi update runs) ==' -f $tmp.Count, (Format-Gb $sum))
            $tmp | ForEach-Object { Write-Host ('  {0}  {1}' -f (Format-Gb $_.Length), $_.Name) }
            $warn++
        }
    }
    $log = Join-Path $env:USERPROFILE '.qidi\logs\unified.jsonl'
    if (Test-Path $log) {
        Write-Host ('== unified.jsonl: {0}' -f (Format-Gb (Get-Item $log).Length))
    }
    $cargoRegistry = Join-Path $env:USERPROFILE '.cargo\registry'
    if ($Deep -and (Test-Path $cargoRegistry)) {
        $size = (Get-ChildItem $cargoRegistry -Recurse -File -ErrorAction SilentlyContinue | Measure-Object Length -Sum).Sum
        Write-Host ('== Cargo registry: {0}' -f (Format-Gb $size))
    }
}

if ($Deep) {
    Write-Host '== Deep directory sizes =='
    foreach ($p in @($RepoRoot, (Join-Path $RepoRoot 'target'), (Join-Path $RepoRoot 'target\tmp'))) {
        if (Test-Path $p) {
            $size = (Get-ChildItem $p -Recurse -File -ErrorAction SilentlyContinue | Measure-Object Length -Sum).Sum
            Write-Host ('  {0}  {1}' -f (Format-Gb $size), $p)
        }
    }
}

if ($warn -gt 0) {
    Write-Host ('WARN: {0} budget item(s) need attention' -f $warn)
    exit 1
}
Write-Host 'OK: disk budget looks healthy'
exit 0
