# ============================================================
#  本地一键启动后端（Windows 开发环境）
#
#  依次做四件事：
#    1. 从 .env 读出 API_BIND 里的端口
#    2. 把占用该端口的进程全部强制结束（不判断是谁占的）
#    3. cargo build 编译当前代码，编译不过就直接退出，不掩盖问题
#    4. 启动程序并轮询 /health，只有 /health 返回 200 才算真的启动成功
#       （/health 内部会执行 SELECT 1，所以它通过也意味着数据库是通的）
#
#  用法：
#    pwsh .\启动后端.ps1                 后台启动，日志写入 target\运行日志\
#    pwsh .\启动后端.ps1 -前台           前台启动，日志直接打在窗口里
#    pwsh .\启动后端.ps1 -模式 api       只跑接口进程，不跑后台 worker
#
#  退出码：0 = /health 已通；1 = 启动失败（失败原因会打印在窗口里）
# ============================================================

[CmdletBinding()]
param(
    [ValidateSet('all', 'api', 'worker')]
    [string]$模式 = 'all',

    # 加上后日志直接打在窗口，方便看编译和运行时输出
    [switch]$前台,

    # 等待 /health 的最长秒数，首次编译后数据库迁移可能稍慢
    [int]$健康检查超时秒 = 40,

    # 只清理端口占用，不编译也不启动。
    # 给「我要自己 cargo run，只是前面被旧进程挡住了」的场景用：
    #   pwsh .\启动后端.ps1 -只清端口; cargo run
    [switch]$只清端口
)

$ErrorActionPreference = 'Stop'

# dotenvy 按进程的当前工作目录找 .env，因此必须先切到脚本所在的项目根目录
Set-Location -LiteralPath $PSScriptRoot

$最大尝试次数 = 2


# 从 .env 的 API_BIND 解析端口；.env 缺失或没写就沿用程序默认的 8080
function 读取监听端口 {
    $绑定 = '127.0.0.1:8080'
    $环境文件 = Join-Path $PSScriptRoot '.env'
    if (Test-Path -LiteralPath $环境文件) {
        $命中行 = Select-String -LiteralPath $环境文件 -Pattern '^\s*API_BIND\s*=' | Select-Object -Last 1
        if ($null -ne $命中行) {
            $原始值 = ($命中行.Line -split '=', 2)[1]
            if ($原始值) {
                # 允许 .env 里写成 API_BIND="0.0.0.0:8080" 这种带引号的形式
                $绑定 = $原始值.Trim().Trim('"').Trim("'")
            }
        }
    }

    $端口 = 0
    if (-not [int]::TryParse(($绑定 -split ':')[-1].Trim(), [ref]$端口)) {
        throw "无法从 API_BIND=$绑定 解析出端口号"
    }
    if ($端口 -lt 1 -or $端口 -gt 65535) {
        throw "API_BIND=$绑定 里的端口超出合法范围"
    }
    return $端口
}


# 结束所有监听该端口的进程，并确认端口真正释放
function 清空端口([int]$端口) {
    $占用连接 = Get-NetTCPConnection -LocalPort $端口 -State Listen -ErrorAction SilentlyContinue
    if (-not $占用连接) {
        Write-Host "[端口] $端口 当前空闲"
        return
    }

    $进程号列表 = $占用连接 | Select-Object -ExpandProperty OwningProcess -Unique
    foreach ($进程号 in $进程号列表) {
        $进程 = Get-Process -Id $进程号 -ErrorAction SilentlyContinue
        if (-not $进程) {
            # 进程可能刚好自己退出了，跳过
            continue
        }

        $路径 = $进程.Path
        if (-not $路径) {
            $路径 = '(无法读取路径，可能是系统进程或高权限进程)'
        }
        Write-Host "[端口] 强制结束占用 $端口 的进程：PID=$进程号 名称=$($进程.ProcessName)" -ForegroundColor Yellow
        Write-Host "       路径：$路径"

        # 系统关键进程杀不掉是正常的，交给后面的端口释放检查来判定
        Stop-Process -Id $进程号 -Force -ErrorAction SilentlyContinue
    }

    # 进程退出到端口真正释放之间有短暂延迟，必须等到没有 Listen 才能启动
    for ($第几次 = 1; $第几次 -le 20; $第几次++) {
        Start-Sleep -Milliseconds 250
        $还在占用 = Get-NetTCPConnection -LocalPort $端口 -State Listen -ErrorAction SilentlyContinue
        if (-not $还在占用) {
            Write-Host "[端口] $端口 已释放"
            return
        }
    }

    # 走到这里说明杀不掉（多为系统进程或需要管理员权限的进程）
    $残留 = Get-NetTCPConnection -LocalPort $端口 -State Listen -ErrorAction SilentlyContinue |
        Select-Object -ExpandProperty OwningProcess -Unique
    throw "端口 $端口 仍被占用，占用进程 PID：$($残留 -join ', ')。请用管理员权限运行本脚本，或手动结束该进程。"
}


# 启动编译好的可执行文件，返回进程对象供后面检查存活
function 启动后端进程([string]$运行模式) {
    $可执行文件 = Join-Path $PSScriptRoot 'target\debug\renwu-houduan.exe'
    if (-not (Test-Path -LiteralPath $可执行文件)) {
        throw "找不到编译产物：$可执行文件（cargo build 没有生成这个文件？）"
    }
    return Start-Process -FilePath $可执行文件 -ArgumentList $运行模式 `
        -WorkingDirectory $PSScriptRoot -PassThru -WindowStyle Hidden
}


# 轮询 /health：返回 $true 表示接口已经能正常服务
function 等待健康检查([int]$端口, $进程号, [int]$超时秒) {
    $健康地址 = "http://127.0.0.1:$端口/health"
    $截止时间 = (Get-Date).AddSeconds($超时秒)

    while ((Get-Date) -lt $截止时间) {
        # 进程已退出就没必要继续等，直接判失败让上层打印日志
        if ($进程号 -and -not (Get-Process -Id $进程号 -ErrorAction SilentlyContinue)) {
            return $false
        }

        try {
            $响应 = Invoke-WebRequest -Uri $健康地址 -TimeoutSec 2 -UseBasicParsing
            if ($响应.StatusCode -eq 200) {
                return $true
            }
        } catch {
            # 端口还没起来 / 数据库还没连上都会走到这里，属于正常等待过程
        }

        Start-Sleep -Milliseconds 500
    }

    return $false
}


# 启动失败时把日志尾部打出来，免得用户还要自己去找文件
function 打印日志尾部([string]$日志文件, [int]$行数 = 40) {
    if (-not (Test-Path -LiteralPath $日志文件)) {
        Write-Host "[日志] $日志文件 还不存在，程序可能连日志都没来得及写" -ForegroundColor Yellow
        return
    }

    Write-Host ""
    Write-Host "====== 最近 $行数 行日志（$日志文件）======" -ForegroundColor Yellow
    Get-Content -LiteralPath $日志文件 -Tail $行数 -Encoding UTF8 |
        ForEach-Object { Write-Host "  $_" }
    Write-Host "====== 日志结束 ======" -ForegroundColor Yellow
}


# ---------- 只清端口模式：清完就退出，交给调用者自己 cargo run ----------
if ($只清端口) {
    $端口 = 读取监听端口
    清空端口 $端口
    exit 0
}


# ---------- 第 1 步：编译 ----------
Write-Host ""
Write-Host "[编译] cargo build" -ForegroundColor Cyan
& cargo build
if ($LASTEXITCODE -ne 0) {
    Write-Host "[编译] 失败，退出码 $LASTEXITCODE。先修编译错误，强行启动只会跑旧代码。" -ForegroundColor Red
    exit 1
}


# ---------- 第 2 步：前台模式，直接跑，不抢终端做健康检查 ----------
if ($前台) {
    $端口 = 读取监听端口
    清空端口 $端口

    $可执行文件 = Join-Path $PSScriptRoot 'target\debug\renwu-houduan.exe'
    if (-not (Test-Path -LiteralPath $可执行文件)) {
        Write-Host "[启动] 找不到编译产物：$可执行文件" -ForegroundColor Red
        exit 1
    }

    Write-Host ""
    Write-Host "[启动] 前台运行，按 Ctrl+C 结束" -ForegroundColor Cyan
    & $可执行文件 $模式
    exit $LASTEXITCODE
}


# ---------- 第 3 步：后台模式，清端口 → 启动 → 等 /health ----------
$日志目录 = Join-Path $PSScriptRoot 'target\运行日志'
New-Item -ItemType Directory -Force -Path $日志目录 | Out-Null
$日志文件 = Join-Path $日志目录 "后端-$模式.log"
$错误日志文件 = Join-Path $日志目录 "后端-$模式-错误.log"

for ($第几次 = 1; $第几次 -le $最大尝试次数; $第几次++) {
    Write-Host ""
    Write-Host "====== 第 $第几次 次启动（模式=$模式）======" -ForegroundColor Cyan

    $端口 = 读取监听端口
    清空端口 $端口

    # 每次启动在日志里留一条分隔线，方便回溯是哪一次运行
    Add-Content -LiteralPath $日志文件 -Encoding UTF8 `
        -Value "`r`n===== $(Get-Date -Format 'yyyy-MM-dd HH:mm:ss') 启动 模式=$模式 ====="

    # 注意：stdout 和 stderr 不能重定向到同一个文件，Start-Process 会直接报错
    $进程 = Start-Process -FilePath (Join-Path $PSScriptRoot 'target\debug\renwu-houduan.exe') `
        -ArgumentList $模式 -WorkingDirectory $PSScriptRoot `
        -RedirectStandardOutput $日志文件 -RedirectStandardError $错误日志文件 `
        -PassThru -WindowStyle Hidden

    Write-Host "[启动] 已拉起进程 PID=$($进程.Id)，等待 http://127.0.0.1:$端口/health" -ForegroundColor Cyan

    $健康 = 等待健康检查 -端口 $端口 -进程号 $进程.Id -超时秒 $健康检查超时秒
    if ($健康) {
        Write-Host ""
        Write-Host "[成功] 后端已启动：http://127.0.0.1:$端口/health 返回 ok" -ForegroundColor Green
        Write-Host "       PID=$($进程.Id)  日志=$日志文件"
        Write-Host "       跟踪日志：Get-Content -LiteralPath '$日志文件' -Wait -Tail 50"
        exit 0
    }

    # 失败分支：先说明是进程死了还是活着但接口不通，两种原因完全不同
    $还活着 = Get-Process -Id $进程.Id -ErrorAction SilentlyContinue
    if ($还活着) {
        Write-Host "[失败] 进程 PID=$($进程.Id) 还活着，但 $健康检查超时秒 秒内 /health 没有返回 200" -ForegroundColor Red
        Write-Host "       多半是数据库连接或迁移卡住，看下面日志" -ForegroundColor Red
    } else {
        Write-Host "[失败] 进程已退出，启动时报错（常见原因：DATABASE_URL 连不上、MQTT 连不上、JWT_SECRET 缺失、迁移失败）" -ForegroundColor Red
    }
    打印日志尾部 $日志文件
    打印日志尾部 $错误日志文件

    if ($第几次 -lt $最大尝试次数) {
        Write-Host ""
        Write-Host "[重试] 再清一次端口并重新启动" -ForegroundColor Yellow
    }
}

Write-Host ""
Write-Host "[放弃] 连续 $最大尝试次数 次都没起来，上面的日志就是真实原因，需要改配置或代码。" -ForegroundColor Red
exit 1
