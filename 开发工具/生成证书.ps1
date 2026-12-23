# 生成开发环境统一自签根 CA，以及由它签发的服务器证书。
#
# 设计目标：
#   1. 本机反代（Rust 版，5175 HTTPS/WSS + 8883 原生 mqtts）共用同一张服务器证书，
#      客户端只需信任一份「开发根CA.pem」，即可同时验过 https / wss / mqtts。
#   2. 服务器证书的 SAN 必须包含局域网 IP：手机/客户端按 IP 访问时，TLS 校验只认 IP 备用名。
#      换网卡 IP 后改下面的 $局域网IP 重新运行本脚本，并把新的 开发根CA.pem 重新发给开发客户端。
#   3. 生产环境不用这些证书：宝塔签 Let's Encrypt 证书，客户端完全不带 CA。

$错误处理 = $ErrorActionPreference
$ErrorActionPreference = 'Stop'

$证书目录 = Join-Path $PSScriptRoot '证书'
New-Item -ItemType Directory -Force -Path $证书目录 | Out-Null

$局域网IP = '192.168.1.105'
$密码文本 = 'renwu-xitong'
$起始时间 = [DateTimeOffset]::UtcNow.AddDays(-1)
$结束时间 = [DateTimeOffset]::UtcNow.AddYears(2)

# ---------- 1. 开发根 CA ----------
$CA密钥 = [System.Security.Cryptography.RSA]::Create(2048)
$CA请求 = [System.Security.Cryptography.X509Certificates.CertificateRequest]::new(
    'CN=renwu-xitong-dev-ca, O=renwu-xitong',
    $CA密钥,
    [System.Security.Cryptography.HashAlgorithmName]::SHA256,
    [System.Security.Cryptography.RSASignaturePadding]::Pkcs1
)
$CA请求.CertificateExtensions.Add(
    [System.Security.Cryptography.X509Certificates.X509BasicConstraintsExtension]::new($true, $false, 0, $true)
)
$CA请求.CertificateExtensions.Add(
    [System.Security.Cryptography.X509Certificates.X509KeyUsageExtension]::new(
        [System.Security.Cryptography.X509Certificates.X509KeyUsageFlags]::KeyCertSign -bor
        [System.Security.Cryptography.X509Certificates.X509KeyUsageFlags]::CrlSign,
        $true
    )
)
$CA请求.CertificateExtensions.Add(
    [System.Security.Cryptography.X509Certificates.X509SubjectKeyIdentifierExtension]::new($CA请求.PublicKey, $false)
)
$CA证书 = $CA请求.CreateSelfSigned($起始时间, $结束时间)

# ---------- 2. 由 CA 签发的服务器证书 ----------
$服务器密钥 = [System.Security.Cryptography.RSA]::Create(2048)
$服务器请求 = [System.Security.Cryptography.X509Certificates.CertificateRequest]::new(
    "CN=$局域网IP",
    $服务器密钥,
    [System.Security.Cryptography.HashAlgorithmName]::SHA256,
    [System.Security.Cryptography.RSASignaturePadding]::Pkcs1
)

$备用名 = [System.Security.Cryptography.X509Certificates.SubjectAlternativeNameBuilder]::new()
$备用名.AddIpAddress([System.Net.IPAddress]::Parse($局域网IP))
$备用名.AddIpAddress([System.Net.IPAddress]::Parse('127.0.0.1'))
$备用名.AddDnsName('localhost')
$服务器请求.CertificateExtensions.Add($备用名.Build())

$服务器请求.CertificateExtensions.Add(
    [System.Security.Cryptography.X509Certificates.X509BasicConstraintsExtension]::new($false, $false, 0, $true)
)
$服务器请求.CertificateExtensions.Add(
    [System.Security.Cryptography.X509Certificates.X509KeyUsageExtension]::new(
        [System.Security.Cryptography.X509Certificates.X509KeyUsageFlags]::DigitalSignature -bor
        [System.Security.Cryptography.X509Certificates.X509KeyUsageFlags]::KeyEncipherment,
        $true
    )
)
$用途 = [System.Security.Cryptography.OidCollection]::new()
$用途.Add([System.Security.Cryptography.Oid]::new('1.3.6.1.5.5.7.3.1')) | Out-Null  # serverAuth
$服务器请求.CertificateExtensions.Add(
    [System.Security.Cryptography.X509Certificates.X509EnhancedKeyUsageExtension]::new($用途, $false)
)
$服务器请求.CertificateExtensions.Add(
    [System.Security.Cryptography.X509Certificates.X509SubjectKeyIdentifierExtension]::new($服务器请求.PublicKey, $false)
)
$CA主体密钥标识 = $CA证书.Extensions |
    Where-Object { $_ -is [System.Security.Cryptography.X509Certificates.X509SubjectKeyIdentifierExtension] } |
    Select-Object -First 1
$服务器请求.CertificateExtensions.Add(
    [System.Security.Cryptography.X509Certificates.X509AuthorityKeyIdentifierExtension]::CreateFromSubjectKeyIdentifier(
        [Convert]::FromHexString($CA主体密钥标识.SubjectKeyIdentifier)
    )
)

$签名生成器 = [System.Security.Cryptography.X509Certificates.X509SignatureGenerator]::CreateForRSA(
    $CA密钥,
    [System.Security.Cryptography.RSASignaturePadding]::Pkcs1
)
$服务器证书 = $服务器请求.Create(
    $CA证书.SubjectName,
    $签名生成器,
    $起始时间,
    $结束时间,
    [byte[]](1..16)
)

# ---------- 3. 导出 PEM 与兼容文件 ----------
$开发CA路径 = Join-Path $证书目录 '开发根CA.pem'
$开发CA密钥路径 = Join-Path $证书目录 '开发根CA.key.pem'
$服务器证书路径 = Join-Path $证书目录 '服务器证书.pem'
$服务器私钥路径 = Join-Path $证书目录 '服务器私钥.pem'
$cer路径 = Join-Path $证书目录 '自签证书.cer'
$pfx路径 = Join-Path $证书目录 '自签证书.pfx'

[System.IO.File]::WriteAllText($开发CA路径, $CA证书.ExportCertificatePem(), [System.Text.Encoding]::ASCII)
[System.IO.File]::WriteAllText($开发CA密钥路径, $CA密钥.ExportPkcs8PrivateKeyPem(), [System.Text.Encoding]::ASCII)
[System.IO.File]::WriteAllText($服务器证书路径, $服务器证书.ExportCertificatePem(), [System.Text.Encoding]::ASCII)
[System.IO.File]::WriteAllText($服务器私钥路径, $服务器密钥.ExportPkcs8PrivateKeyPem(), [System.Text.Encoding]::ASCII)

# 手机安装 .cer 即安装开发根 CA；.pfx 保留给旧版 JS 代理兼容
[System.IO.File]::WriteAllBytes($cer路径, $CA证书.Export([System.Security.Cryptography.X509Certificates.X509ContentType]::Cert))
$带链证书 = [System.Security.Cryptography.X509Certificates.X509Certificate2]::new($服务器证书)
$带链证书 = [System.Security.Cryptography.X509Certificates.RSACertificateExtensions]::CopyWithPrivateKey($带链证书, $服务器密钥)
$链 = [System.Security.Cryptography.X509Certificates.X509Chain]::new()
$null = $链.Build($服务器证书)
$链集合 = [System.Security.Cryptography.X509Certificates.X509Certificate2Collection]::new()
foreach ($元素 in $链.ChainElements) {
    if ($元素.Certificate.Thumbprint -eq $CA证书.Thumbprint) {
        $链集合.Add([System.Security.Cryptography.X509Certificates.X509Certificate2]::new($元素.Certificate.RawData))
    }
}
$链集合.Add($带链证书)
[System.IO.File]::WriteAllBytes(
    $pfx路径,
    $链集合.Export([System.Security.Cryptography.X509Certificates.X509ContentType]::Pfx, $密码文本)
)

'开发根 CA：' + $开发CA路径
'服务器证书：' + $服务器证书路径 + '（SAN: IP ' + $局域网IP + ', 127.0.0.1, DNS localhost）'
'CA 指纹：' + $CA证书.Thumbprint
'有效期至：' + $服务器证书.NotAfter
$ErrorActionPreference = $错误处理
