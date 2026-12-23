# 启动中转进程：stdout / stderr 分开落到同目录的 日志/ 下
# 程序本身只管 println!/eprintln!，不写文件；落盘由启动方负责。
$ErrorActionPreference = 'Stop'

$脚本目录 = Split-Path -Parent $MyInvocation.MyCommand.Path
$日志目录 = Join-Path $脚本目录 '日志'
New-Item -ItemType Directory -Force -Path $日志目录 | Out-Null

$标准输出 = Join-Path $日志目录 '中转运行.log'
$标准错误 = Join-Path $日志目录 '中转运行.err.log'

# 发布后 exe 与脚本同目录；开发期回退到 cargo 的 target 目录
$可执行文件 = Join-Path $脚本目录 '微信自动回复.exe'
if (-not (Test-Path -LiteralPath $可执行文件)) {
    $可执行文件 = 'C:/Users/cq/cargo-target-wechat/debug/微信自动回复.exe'
}
if (-not (Test-Path -LiteralPath $可执行文件)) {
    throw "找不到中转 exe：$可执行文件"
}

# 中转有单实例锁，两个实例会互相把对方从 broker 踢下来。
# 按进程名判断即可，不要比路径——Get-Process.Path 是反斜杠，字面量是正斜杠，比较会失配。
$已运行 = Get-Process -Name '微信自动回复' -ErrorAction SilentlyContinue
if ($已运行) {
    Write-Host "[跳过] 中转已在运行 PID=$($已运行.Id -join ',')；要重启先在控制台点「关闭中转」" -ForegroundColor Yellow
    exit 1
}

# Start-Process 的 -RedirectStandardOutput/Error 是覆盖写，不是追加。
# 先把上一轮日志归档，避免历史被抹掉。
function 归档([string]$路径) {
    if (Test-Path -LiteralPath $路径) {
        $戳 = Get-Date -Format 'yyyyMMdd-HHmmss'
        $目标 = Join-Path $日志目录 ("归档-" + $戳 + "-" + (Split-Path -Leaf $路径))
        Move-Item -LiteralPath $路径 -Destination $目标
        Write-Host "  归档: $目标"
    }
}
归档 $标准输出
归档 $标准错误

# Start-Process 不允许 stdout 和 stderr 指向同一个文件，必须分开
$进程 = Start-Process -FilePath $可执行文件 `
    -ArgumentList '中转', 'env.yml' `
    -WorkingDirectory $脚本目录 `
    -RedirectStandardOutput $标准输出 `
    -RedirectStandardError $标准错误 `
    -PassThru -WindowStyle Hidden

Write-Host "[启动] 中转 PID=$($进程.Id)" -ForegroundColor Green
Write-Host "  输出日志: $标准输出"
Write-Host "  错误日志: $标准错误"
Write-Host "  实时跟踪: Get-Content -LiteralPath '$标准错误' -Wait -Tail 30"
