# 准备随包 Python：下载官方 embeddable 版本，并装好微信读取 MCP 需要的核心依赖。
#
# 只装文本中转用得上的两项（pycryptodome、zstandard）。文档解析、图片解码、语音转写
# 这些可选依赖都是上游按需延迟导入的，文本阶段不装，能省下几百 MB 体积。
# 以后要接图片或语音时，再在这里补装对应包即可。
#
# 用法：pwsh -File .\准备随包Python.ps1

$ErrorActionPreference = 'Stop'

$项目目录 = Split-Path -Parent $MyInvocation.MyCommand.Path
$目标目录 = Join-Path $项目目录 '第三方\python'
$版本 = '3.12.8'
$压缩包地址 = "https://www.python.org/ftp/python/$版本/python-$版本-embed-amd64.zip"
$解释器 = Join-Path $目标目录 'python.exe'

if (Test-Path -LiteralPath $解释器) {
    Write-Output "已存在 $解释器，跳过下载。"
} else {
    $临时压缩包 = Join-Path $env:TEMP "python-$版本-embed-amd64.zip"
    Write-Output "下载 $压缩包地址 ..."
    Invoke-WebRequest -Uri $压缩包地址 -OutFile $临时压缩包 -UseBasicParsing
    New-Item -ItemType Directory -Force -Path $目标目录 | Out-Null
    Expand-Archive -LiteralPath $临时压缩包 -DestinationPath $目标目录 -Force
}

# embeddable 版默认不启用 site-packages，不改 _pth 的话装上的包不会被识别
$路径配置文件 = Get-ChildItem -LiteralPath $目标目录 -Filter 'python*._pth' | Select-Object -First 1
$新内容 = @()
foreach ($行 in (Get-Content -LiteralPath $路径配置文件.FullName)) {
    if ($行 -eq '#import site') { $新内容 += 'import site' } else { $新内容 += $行 }
}
if ($新内容 -notcontains 'Lib\site-packages') { $新内容 += 'Lib\site-packages' }
Set-Content -LiteralPath $路径配置文件.FullName -Value $新内容 -Encoding ascii

if (-not (Test-Path -LiteralPath (Join-Path $目标目录 'Lib\site-packages\pip'))) {
    $getpip = Join-Path $env:TEMP 'get-pip.py'
    Write-Output '安装 pip ...'
    Invoke-WebRequest -Uri 'https://bootstrap.pypa.io/get-pip.py' -OutFile $getpip -UseBasicParsing
    & $解释器 $getpip --no-warn-script-location
}

Write-Output '安装核心依赖 pycryptodome、zstandard ...'
& $解释器 -m pip install --no-warn-script-location --disable-pip-version-check pycryptodome zstandard

# 自检：能导入就说明随包环境可用
& $解释器 -c "import Crypto, zstandard; print('随包 Python 就绪:', Crypto.__version__, zstandard.__version__)"
