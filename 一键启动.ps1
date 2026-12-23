# ============================================================
#  一键启动：后端 + HTTPS/WSS 代理 + 微信自动回复中转
#
#  严格按依赖顺序启动，上一环未就绪不开下一环：
#    阶段 1：标签「后端」        -> rust_houduan 下「秀构 运行」
#            轮询 http://127.0.0.1:8080/health 返回 200（数据库可用）才继续
#    阶段 2：标签「HTTPS代理」   -> 开发工具 下 开发反代.exe（Rust：5175 HTTPS/WSS + 8883 原生 mqtts）
#            轮询 5175 与 8883 双端口均监听才继续
#    阶段 3：标签「微信自动回复」-> 微信自动回复 下「秀构 运行 -- 中转 env.yml」
#            中转启动即登录 API 并连 MQTT，故放在最后
#
#  已在运行的服务会跳过启动与等待，只在标签里打印提示，不强杀进程。
#  当前终端是 Windows Terminal 时，用 -w 0 在本窗口新建标签（不开新窗口）。
#  否则新开一个 WT 窗口放标签；没装 WT 则退回独立 PowerShell 7 窗口。
#  前端 HBuilderX 运行到 Web（5174）需另行启动，不在本脚本职责内。
# ============================================================

$ErrorActionPreference = 'Stop'

# ---------- 路径与端口 ----------
$项目根目录 = $PSScriptRoot
$后端目录 = Join-Path $项目根目录 'rust_houduan'
$开发工具目录 = Join-Path $项目根目录 '开发工具'
$微信目录 = Join-Path $项目根目录 '微信自动回复'
$代理程序 = Join-Path $开发工具目录 '开发反代.exe'
$证书文件 = Join-Path $开发工具目录 '证书\开发根CA.pem'
$微信环境文件 = Join-Path $微信目录 'env.yml'
$Pwsh路径 = 'C:\Program Files\PowerShell\7\pwsh.exe'
$Wt路径 = Join-Path $env:LOCALAPPDATA 'Microsoft\WindowsApps\wt.exe'
$秀构路径 = Join-Path $env:LOCALAPPDATA 'XiuLang\bin\秀构.exe'
$后端端口 = 8080
$代理端口 = 5175
$原生MQTT端口 = 8883
$窗口名称 = '委托协作'

# ---------- 环境检查 ----------
if ($PSVersionTable.PSVersion.Major -lt 7) {
    throw "本脚本需要 PowerShell 7，当前版本是 $($PSVersionTable.PSVersion)"
}

$必需文件 = @(
    @{ 名称 = 'PowerShell 7'; 路径 = $Pwsh路径 },
    @{ 名称 = '秀构'; 路径 = $秀构路径 },
    @{ 名称 = '开发反代程序'; 路径 = $代理程序 },
    @{ 名称 = '开发根 CA 证书'; 路径 = $证书文件 },
    @{ 名称 = '微信自动回复 env.yml'; 路径 = $微信环境文件 }
)
foreach ($项 in $必需文件) {
    if (-not (Test-Path -LiteralPath $项.路径)) {
        throw "缺少 $($项.名称)：$($项.路径)"
    }
}

# ---------- 辅助函数 ----------
function 获取端口监听进程([int]$端口) {
    $连接 = Get-NetTCPConnection -LocalPort $端口 -State Listen -ErrorAction SilentlyContinue |
        Select-Object -First 1
    if ($null -eq $连接) {
        return $null
    }
    return Get-Process -Id $连接.OwningProcess -ErrorAction SilentlyContinue
}

function 构造标签命令([string]$工作目录, [string]$运行命令, [string]$退出提示) {
    $完整命令 = "Set-Location -LiteralPath '$工作目录'; " +
                "$运行命令; " +
                "Write-Host ''; Write-Host '$退出提示' -ForegroundColor Yellow; " +
                "Read-Host | Out-Null"
    # 用 EncodedCommand 传递，中文路径、引号和分号都不会被命令行拆散
    return [Convert]::ToBase64String([Text.Encoding]::Unicode.GetBytes($完整命令))
}

function 启动独立窗口([string]$工作目录, [string]$编码命令) {
    $参数 = "-NoProfile -ExecutionPolicy Bypass -EncodedCommand $编码命令"
    return Start-Process -FilePath $Pwsh路径 -ArgumentList $参数 `
        -WorkingDirectory $工作目录 -PassThru
}

function 打开标签([string]$标题, [string]$编码命令) {
    # WT_SESSION 由 Windows Terminal 注入；用 & 直接调用 wt.exe，不要用 Start-Process，
    # 否则子进程脱离当前终端会话，-w 0 会失效并新开窗口。
    $窗口参数 = if ($在本终端开标签) { @('-w', '0') } else { @('-w', $窗口名称) }
    $参数 = $窗口参数 + @('new-tab', '--title', $标题, $Pwsh路径, '-NoProfile', '-EncodedCommand', $编码命令)
    & $Wt路径 @参数
}

function 等待后端就绪([int]$端口, [int]$超时秒 = 90) {
    $截止时间 = (Get-Date).AddSeconds($超时秒)
    while ((Get-Date) -lt $截止时间) {
        try {
            $响应 = Invoke-WebRequest -Uri "http://127.0.0.1:$端口/health" `
                -TimeoutSec 2 -UseBasicParsing
            if ($响应.StatusCode -eq 200) {
                return $true
            }
        } catch {
            # 后端尚未监听或数据库迁移未完成，继续等待
        }
        Start-Sleep -Milliseconds 500
    }
    return $false
}

function 等待端口就绪([int[]]$端口列表, [int]$超时秒 = 20) {
    $截止时间 = (Get-Date).AddSeconds($超时秒)
    while ((Get-Date) -lt $截止时间) {
        $全部就绪 = $true
        foreach ($端口 in $端口列表) {
            if ($null -eq (Get-NetTCPConnection -LocalPort $端口 -State Listen -ErrorAction SilentlyContinue)) {
                $全部就绪 = $false
                break
            }
        }
        if ($全部就绪) { return $true }
        Start-Sleep -Milliseconds 300
    }
    return $false
}

# ---------- 端口与单实例检查 ----------
Write-Host ""
Write-Host "====== 一键启动：委托协作 ======" -ForegroundColor Cyan

$已有后端 = 获取端口监听进程 $后端端口
if ($null -ne $已有后端) {
    try {
        $响应 = Invoke-WebRequest -Uri "http://127.0.0.1:$后端端口/health" `
            -TimeoutSec 2 -UseBasicParsing
        if ($响应.StatusCode -ne 200) {
            throw "健康检查状态码 $($响应.StatusCode)"
        }
        $需要启动后端 = $false
        Write-Host "[后端] 端口 $后端端口 已在运行（PID=$($已有后端.Id)），标签内不再重复启动" -ForegroundColor Yellow
    } catch {
        throw "端口 $后端端口 被 PID=$($已有后端.Id) ($($已有后端.ProcessName)) 占用，但 /health 不通。请先确认该进程，再运行本脚本。"
    }
} else {
    $需要启动后端 = $true
}

$已有代理 = 获取端口监听进程 $代理端口
$已有原生MQTT = 获取端口监听进程 $原生MQTT端口
if ($null -ne $已有代理 -or $null -ne $已有原生MQTT) {
    $需要启动代理 = $false
    $占用说明 = @()
    if ($null -ne $已有代理) { $占用说明 += "$代理端口(PID=$($已有代理.Id))" }
    if ($null -ne $已有原生MQTT) { $占用说明 += "$原生MQTT端口(PID=$($已有原生MQTT.Id))" }
    Write-Host "[代理] 端口 $($占用说明 -join '、') 已被占用，标签内不再重复启动" -ForegroundColor Yellow
} else {
    $需要启动代理 = $true
}

# 中转有单实例锁，两个实例会互踢，必须先判断
$已有微信 = Get-Process -Name '微信自动回复' -ErrorAction SilentlyContinue
if ($已有微信) {
    $需要启动微信 = $false
    Write-Host "[微信] 中转已在运行（PID=$($已有微信.Id -join ',')），标签内不再重复启动" -ForegroundColor Yellow
} else {
    $需要启动微信 = $true
}

# ---------- 构造三个标签卡的命令 ----------
if ($需要启动后端) {
    $后端运行命令 = "& '$秀构路径' 运行"
    $后端退出提示 = '[后端已退出，按回车关闭标签]'
} else {
    $后端运行命令 = "Write-Host '[后端已在其它进程运行，无需重复启动]' -ForegroundColor Yellow"
    $后端退出提示 = '[按回车关闭标签]'
}
$后端编码 = 构造标签命令 $后端目录 $后端运行命令 $后端退出提示

if ($需要启动代理) {
    $代理运行命令 = "& '$代理程序'"
    $代理退出提示 = '[HTTPS 代理已退出，按回车关闭标签]'
} else {
    $代理运行命令 = "Write-Host '[HTTPS 代理已在其它进程运行，无需重复启动]' -ForegroundColor Yellow"
    $代理退出提示 = '[按回车关闭标签]'
}
$代理编码 = 构造标签命令 $开发工具目录 $代理运行命令 $代理退出提示

if ($需要启动微信) {
    $微信运行命令 = "& '$秀构路径' 运行 -- 中转 env.yml"
    $微信退出提示 = '[微信自动回复中转已退出，按回车关闭标签]'
} else {
    $微信运行命令 = "Write-Host '[微信自动回复中转已在其它进程运行，无需重复启动]' -ForegroundColor Yellow"
    $微信退出提示 = '[按回车关闭标签]'
}
$微信编码 = 构造标签命令 $微信目录 $微信运行命令 $微信退出提示

# ---------- 启动终端宿主 ----------
$在本终端开标签 = -not [string]::IsNullOrEmpty($env:WT_SESSION)
$有WT = Test-Path -LiteralPath $Wt路径
$位置说明 = if ($有WT) {
    if ($在本终端开标签) { '当前 Windows Terminal 窗口' } else { "新的 Windows Terminal 窗口（当前终端不是 Windows Terminal，WT_SESSION 为空）" }
} else {
    '独立 PowerShell 7 窗口'
}
Write-Host "[窗口] 标签将打开在：$位置说明" -ForegroundColor Cyan

function 启动服务标签([string]$标题, [string]$工作目录, [string]$编码命令) {
    if ($有WT) {
        打开标签 $标题 $编码命令
    } else {
        $null = 启动独立窗口 $工作目录 $编码命令
    }
}

# ---------- 阶段 1：后端，必须 /health 200 才继续 ----------
启动服务标签 '后端' $后端目录 $后端编码
if ($需要启动后端) {
    Write-Host "[后端] 等待 http://127.0.0.1:$后端端口/health（最长 90 秒）..." -ForegroundColor Cyan
    if (-not (等待后端就绪 -端口 $后端端口)) {
        throw "后端在 90 秒内未就绪，已中止后续启动。请查看「后端」标签卡输出（常见原因：数据库连接失败、编译报错）。"
    }
    Write-Host "[后端] /health 已返回 200，继续启动反代" -ForegroundColor Green
}

# ---------- 阶段 2：反代，5175 与 8883 双端口监听才继续 ----------
启动服务标签 'HTTPS代理' $开发工具目录 $代理编码
if ($需要启动代理) {
    Write-Host "[代理] 等待端口 $代理端口 与 $原生MQTT端口 就绪（最长 20 秒）..." -ForegroundColor Cyan
    if (-not (等待端口就绪 -端口列表 @($代理端口, $原生MQTT端口))) {
        throw "开发反代在 20 秒内未同时监听 $代理端口 与 $原生MQTT端口，已中止后续启动。请查看「HTTPS代理」标签卡输出。"
    }
    Write-Host "[代理] $代理端口 与 $原生MQTT端口 均已监听，继续启动微信中转" -ForegroundColor Green
}

# ---------- 阶段 3：微信自动回复中转 ----------
启动服务标签 '微信自动回复' $微信目录 $微信编码
Write-Host "[标签] 三个标签卡已按「后端 → 反代 → 微信中转」顺序全部打开" -ForegroundColor Green

# ---------- 完成 ----------
Write-Host ""
Write-Host "[完成] 服务地址：" -ForegroundColor Green
Write-Host "  页面   https://192.168.1.105:$代理端口/"
Write-Host "  接口   https://192.168.1.105:$代理端口/api/v1"
Write-Host "  WSS    wss://192.168.1.105:$代理端口/mqtt"
Write-Host "  MQTTS  mqtts://192.168.1.105:$原生MQTT端口"
Write-Host "  前端 HBuilderX 运行到 Web（5174）需另行启动"
Write-Host ""
exit 0
