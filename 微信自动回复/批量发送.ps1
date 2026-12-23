# 微信批量发送脚本（安全版）
# 调用 CLI：status 校验登录态 -> open 打开一次会话 -> quick 逐条发送
# 特性：随机 10-30s 间隔、连发上限、断点续发、STOP 文件随时终止
# 纯用户态 UI 自动化，无 Hook/注入/内存读写

param(
    [string]$Contact    = "老婆冰冰有理有礼温柔藏于冰",
    [string]$File       = "情话50条.txt",
    [int]$MinInterval   = 10,     # 最小间隔（秒）
    [int]$MaxInterval   = 30,     # 最大间隔（秒）
    [int]$MaxPerRun     = 10,     # 单次运行连续发送上限（防风控）
    [switch]$DryRun,
    [switch]$Reset                 # 重置进度，从头开始
)

$ErrorActionPreference = "Stop"
# 统一 UTF-8，避免读取 CLI 中文输出乱码
[Console]::OutputEncoding = [System.Text.Encoding]::UTF8
$OutputEncoding = [System.Text.Encoding]::UTF8
$ScriptDir = Split-Path -Parent $MyInvocation.MyCommand.Path
$Exe       = Join-Path $ScriptDir "target\release\微信自动回复.exe"
$MsgPath   = Join-Path $ScriptDir $File
$Progress  = Join-Path $ScriptDir ".发送进度"   # 断点：已发送条数
$StopFlag  = Join-Path $ScriptDir "STOP"             # 终止标志：创建此文件即停
$LogFile   = Join-Path $ScriptDir "日志\发送记录.log"
New-Item -ItemType Directory -Force -Path (Split-Path -Parent $LogFile) | Out-Null

# ---------- 日志 ----------
function Log([string]$msg) {
    $line = "[{0}] {1}" -f (Get-Date -Format "HH:mm:ss"), $msg
    Write-Host $line
    Add-Content -LiteralPath $LogFile -Value $line -Encoding UTF8
}
function Fail([string]$msg) { Log "ERROR: $msg"; throw $msg }

# ---------- 前置检查 ----------
if (-not (Test-Path -LiteralPath $Exe))     { Fail "找不到 CLI: $Exe （先 cargo build --release）" }
if (-not (Test-Path -LiteralPath $MsgPath)) { Fail "找不到消息文件: $MsgPath" }

$messages = @(Get-Content -LiteralPath $MsgPath -Encoding UTF8 |
              Where-Object { $_.Trim() -ne "" -and -not $_.Trim().StartsWith("#") })
$total = $messages.Count
if ($total -eq 0) { Fail "消息文件为空" }

# ---------- 断点进度 ----------
$sent = 0
if ($Reset) {
    if (Test-Path -LiteralPath $Progress) { Remove-Item -LiteralPath $Progress -Force }
    if (Test-Path -LiteralPath $StopFlag) { Remove-Item -LiteralPath $StopFlag -Force }
    Log "已重置进度"
} elseif (Test-Path -LiteralPath $Progress) {
    $sent = [int](Get-Content -LiteralPath $Progress -Raw).Trim()
}
if ($sent -ge $total) { Log "全部 $total 条已发送完毕（进度=$sent）。需要重发请加 -Reset"; return }

# 清理上次遗留的 STOP
if (Test-Path -LiteralPath $StopFlag) { Remove-Item -LiteralPath $StopFlag -Force }

# 固定本轮起始索引：循环基准用 $start，$sent 只做累加记录，避免中途改动导致跳条
$start  = $sent
$toSend = [Math]::Min($MaxPerRun, $total - $start)

Log "=== 批量发送启动 ==="
Log "联系人=$Contact  总数=$total  已发送=$sent  本次=$toSend"
Log "间隔=${MinInterval}-${MaxInterval}s随机  真人化输入延时由CLI控制"
Log "终止方式：在目录创建 STOP 文件（或在会话里让我停），脚本在每条发送前检测"
Log "===================="

# ---------- 终止检测函数 ----------
function Test-Stop {
    if (Test-Path -LiteralPath $StopFlag) {
        Log "检测到 STOP 文件，安全停止。"
        Remove-Item -LiteralPath $StopFlag -Force
        return $true
    }
    return $false
}

# ---------- 登录态校验 ----------
function Check-Login {
    $output = & $Exe status 2>&1
    $code = $LASTEXITCODE
    $stateLine = ($output | Where-Object { $_ -like "STATE=*" } | Select-Object -First 1)
    $detailLine = ($output | Where-Object { $_ -like "DETAIL=*" } | Select-Object -First 1)
    if ($code -ne 0) {
        Log "登录态异常（code=$code）: $stateLine $detailLine"
        return $false
    }
    Log "登录态正常: $detailLine"
    return $true
}

if (-not (Check-Login)) { Fail "微信未处于可发送状态，脚本拒绝启动。" }

if ($DryRun) {
    Log "[dry-run] 仅校验状态，不打开会话、不发送。"
    return
}

# ---------- 打开会话（一次） ----------
Log "打开目标会话..."
$openOut = & $Exe open $Contact 2>&1
if ($LASTEXITCODE -ne 0) { Fail "打开会话失败: $openOut" }
Log "会话已打开: $openOut"

# ---------- 倒计时（留中止窗口） ----------
Log "5 秒后开始发送，如需中止请立刻创建 STOP 文件..."
for ($i = 5; $i -ge 1; $i--) {
    if (Test-Stop) { return }
    Write-Host "  $i "
    Start-Sleep -Seconds 1
}

# ---------- 循环发送 ----------
for ($i = 0; $i -lt $toSend; $i++) {
    if (Test-Stop) { return }

    $idx = $start + $i
    $msg = $messages[$idx]

    # 每条发送前强制校验登录态
    if (-not (Check-Login)) {
        Log "第 $($idx+1) 条发送前登录态异常，安全停止。"
        return
    }

    Log "发送第 $($idx+1)/$total 条: $msg"
    $qout = & $Exe quick $msg 2>&1
    if ($LASTEXITCODE -ne 0) {
        Log "发送失败: $qout"
        # 失败后检查是否风控导致（常见），无论如何停止本轮
        Fail "第 $($idx+1) 条发送失败，已停止。可能触发风控，请检查微信。"
    }

    $sent = $idx + 1
    Set-Content -LiteralPath $Progress -Value $sent -Encoding ASCII
    Log "已记录进度: $sent/$total"

    if ($i -lt $toSend - 1) {
        $delay = Get-Random -Minimum $MinInterval -Maximum ($MaxInterval + 1)
        Log "随机间隔 ${delay}s ..."
        # 分段 sleep，期间可随时检测 STOP
        for ($s = 0; $s -lt $delay; $s++) {
            if (Test-Stop) { return }
            Start-Sleep -Seconds 1
        }
    }
}

Log "=== 本轮完成：共发送 $toSend 条，累计 $sent/$total ==="
if ($sent -lt $total) {
    Log "还有 $($total - $sent) 条未发。休息至少几分钟后，重新运行本脚本继续（自动续发）。"
}
