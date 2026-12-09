# 使用微软 Azure Trusted Signing（原 Artifact Signing）对 Windows 二进制与安装包签名。
# 由 Tauri bundle.windows.signCommand 调用：
#   powershell -NoProfile -ExecutionPolicy Bypass -File scripts/sign-windows.ps1 %1
#
# 必需环境变量：
#   AZURE_TENANT_ID        Azure AD 租户 ID（DefaultAzureCredential 自动读取）
#   AZURE_CLIENT_ID        服务主体 App ID（DefaultAzureCredential 自动读取）
#   AZURE_CLIENT_SECRET    服务主体密钥（DefaultAzureCredential 自动读取）
#   AZURE_SIGNING_ENDPOINT Trusted Signing 区域端点，如 https://eus.codesigning.azure.net
#   AZURE_SIGNING_ACCOUNT  Trusted Signing 账户名
#   AZURE_SIGNING_PROFILE  证书配置文件名（Certificate Profile）
#   AZURE_SIGNING_DLIB     Azure.CodeSigning.Dlib.dll 的绝对路径

param(
    [Parameter(Mandatory = $true, Position = 0)]
    [string]$TargetFile
)

$ErrorActionPreference = "Stop"

if (-not (Test-Path -LiteralPath $TargetFile)) {
    throw "待签名文件不存在: $TargetFile"
}

$required = @(
    "AZURE_TENANT_ID",
    "AZURE_CLIENT_ID",
    "AZURE_CLIENT_SECRET",
    "AZURE_SIGNING_ENDPOINT",
    "AZURE_SIGNING_ACCOUNT",
    "AZURE_SIGNING_PROFILE",
    "AZURE_SIGNING_DLIB"
)
foreach ($name in $required) {
    $val = [Environment]::GetEnvironmentVariable($name)
    if ([string]::IsNullOrWhiteSpace($val)) {
        throw "缺少 Azure Trusted Signing 环境变量: $name"
    }
}

$dlib = $env:AZURE_SIGNING_DLIB
if (-not (Test-Path -LiteralPath $dlib)) {
    throw "未找到 Azure.CodeSigning.Dlib.dll: $dlib"
}

function Find-SignTool {
    $cmd = Get-Command signtool.exe -ErrorAction SilentlyContinue
    if ($cmd) { return $cmd.Source }

    $roots = @(
        "${env:ProgramFiles(x86)}\Windows Kits\10\bin",
        "${env:ProgramFiles}\Windows Kits\10\bin"
    )
    foreach ($root in $roots) {
        if (-not (Test-Path -LiteralPath $root)) { continue }
        $found = Get-ChildItem -Path $root -Filter "signtool.exe" -Recurse -ErrorAction SilentlyContinue |
            Where-Object { $_.FullName -match "\\x64\\signtool\.exe$" } |
            Sort-Object FullName -Descending |
            Select-Object -First 1
        if ($found) { return $found.FullName }
    }
    throw "未找到 x64 signtool.exe，请安装 Windows 10/11 SDK"
}

$signtool = Find-SignTool

$meta = @{
    Endpoint               = $env:AZURE_SIGNING_ENDPOINT.TrimEnd("/")
    CodeSigningAccountName = $env:AZURE_SIGNING_ACCOUNT
    CertificateProfileName = $env:AZURE_SIGNING_PROFILE
} | ConvertTo-Json -Compress

$metaPath = Join-Path ([System.IO.Path]::GetTempPath()) ("offload-ts-" + [guid]::NewGuid().ToString("N") + ".json")
try {
    [System.IO.File]::WriteAllText($metaPath, $meta, [System.Text.UTF8Encoding]::new($false))

    $maxAttempts = 3
    for ($attempt = 1; $attempt -le $maxAttempts; $attempt++) {
        Write-Host "Signing ($attempt/$maxAttempts): $TargetFile"
        & $signtool sign /v /fd SHA256 `
            /tr "http://timestamp.acs.microsoft.com" /td SHA256 `
            /dlib $dlib `
            /dmdf $metaPath `
            $TargetFile
        if ($LASTEXITCODE -eq 0) {
            exit 0
        }
        if ($attempt -lt $maxAttempts) {
            $delay = 5 * $attempt
            Write-Warning "signtool 返回退出码 $LASTEXITCODE，${delay}s 后重试..."
            Start-Sleep -Seconds $delay
        }
    }
    throw "Azure Trusted Signing 签名失败（已重试 $maxAttempts 次）: $TargetFile"
}
finally {
    if (Test-Path -LiteralPath $metaPath) {
        Remove-Item -LiteralPath $metaPath -Force -ErrorAction SilentlyContinue
    }
}
