# Release-owned pins shared by the installer and the Windows build.
$script:AsterExternalBinaryManifest = Join-Path $PSScriptRoot '../external-binaries.json'

function Get-AsterBinaryPin([string]$Id, [string]$Manifest = $script:AsterExternalBinaryManifest) {
    $specs = Get-Content -LiteralPath $Manifest -Raw | ConvertFrom-Json
    $pin = $specs.PSObject.Properties[$Id].Value
    if (!$pin -or $pin.version -cnotmatch '^[0-9][A-Za-z0-9.\-]*$' -or
        $pin.sha256 -cnotmatch '^[a-f0-9]{64}$' -or $pin.sha256 -match '^0+$' -or
        $pin.url -cnotmatch '^https://[a-zA-Z0-9.-]+/[a-zA-Z0-9._/-]+$' -or $pin.url -match '/(?:latest|nightly)/' -or
        ($pin.size -isnot [int] -and $pin.size -isnot [long]) -or $pin.size -le 0) {
        throw "Missing or invalid binary pin: $Id"
    }
    return $pin
}

function Test-AsterBinaryHash([string]$Path, [string]$Sha256) {
    (Test-Path -LiteralPath $Path -PathType Leaf) -and
        (Get-FileHash -LiteralPath $Path -Algorithm SHA256).Hash -ieq $Sha256
}

function Install-AsterMpv([string]$LibraryDir) {
    $updates = foreach ($id in @('libmpv-wrapper', 'libmpv')) {
        $pin = Get-AsterBinaryPin $id
        if ($pin.archive -cnotmatch '^[a-z0-9]+\.(zip|7z)$' -or
            $pin.entry -cnotmatch '^(bin/)?libmpv-(?:wrapper|2)\.dll$' -or
            [IO.Path]::GetFileName($pin.entry) -cne $pin.payload -or
            $pin.payload_sha256 -cnotmatch '^[a-f0-9]{64}$' -or $pin.payload_sha256 -match '^0+$') {
            throw "Invalid DLL release pin: $id"
        }
        if (!(Test-AsterBinaryHash (Join-Path $LibraryDir $pin.payload) $pin.payload_sha256)) { $pin }
    }
    if (!$updates) { return }
    $stage = Join-Path ([IO.Path]::GetTempPath()) ('aster-mpv-' + [guid]::NewGuid().ToString('N'))
    $null = New-Item -Path $stage -ItemType Directory
    try {
        foreach ($pin in $updates) {
            $archive = Join-Path $stage $pin.archive
            Invoke-WebRequest -UseBasicParsing -Uri $pin.url -OutFile $archive -TimeoutSec 300
            if ((Get-Item -LiteralPath $archive).Length -ne $pin.size -or !(Test-AsterBinaryHash $archive $pin.sha256)) {
                throw "Incorrect archive SHA-256 or size for $($pin.payload) $($pin.version)"
            }
            & (Join-Path $env:SystemRoot 'System32/tar.exe') -xf $archive -C $stage $pin.entry
            if ($LASTEXITCODE -ne 0 -or !(Test-AsterBinaryHash (Join-Path $stage $pin.entry) $pin.payload_sha256)) {
                throw "Incorrect DLL SHA-256 for $($pin.payload) $($pin.version)"
            }
        }
        $null = New-Item -ItemType Directory -Force -Path $LibraryDir
        foreach ($pin in $updates) {
            Copy-Item -LiteralPath (Join-Path $stage $pin.entry) -Destination (Join-Path $LibraryDir $pin.payload) -Force
            if (!(Test-AsterBinaryHash (Join-Path $LibraryDir $pin.payload) $pin.payload_sha256)) {
                throw "Incorrect copied DLL SHA-256 for $($pin.payload) $($pin.version)"
            }
        }
    } finally {
        foreach ($pin in $updates) {
            Remove-Item -LiteralPath (Join-Path $stage $pin.archive),(Join-Path $stage $pin.entry) -ErrorAction SilentlyContinue
        }
        Remove-Item -LiteralPath (Join-Path $stage 'bin') -ErrorAction SilentlyContinue
        Remove-Item -LiteralPath $stage -ErrorAction SilentlyContinue
    }
}

function Get-AsterWebView2Command {
    $pin = Get-AsterBinaryPin 'webview2'
    $scriptText = @'
$ErrorActionPreference = 'Stop'
# The progress bar nobody sees makes Windows PowerShell download many times slower.
$ProgressPreference = 'SilentlyContinue'
[Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12
function Test-Runtime {
    # Counts only when the runtime is present, recent enough and signed.
    $appId = '{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}'
    $keys = @(
        "HKLM:\SOFTWARE\WOW6432Node\Microsoft\EdgeUpdate\Clients\$appId",
        "HKLM:\SOFTWARE\Microsoft\EdgeUpdate\Clients\$appId",
        "HKCU:\SOFTWARE\Microsoft\EdgeUpdate\Clients\$appId"
    )
    $roots = @(${env:ProgramFiles(x86)}, $env:ProgramFiles, $env:LOCALAPPDATA) | Where-Object { $_ }
    foreach ($key in $keys) {
        $version = (Get-ItemProperty -LiteralPath $key -Name pv -ErrorAction SilentlyContinue).pv
        if ($version -notmatch '^\d+\.\d+\.\d+\.\d+$' -or [version]$version -lt [version]'{version}') { continue }
        foreach ($root in $roots) {
            $runtime = Join-Path $root "Microsoft\EdgeWebView\Application\$version\msedgewebview2.exe"
            if ((Test-Path -LiteralPath $runtime -PathType Leaf) -and
                (Get-AuthenticodeSignature -LiteralPath $runtime).Status -eq 'Valid') { return $true }
        }
    }
    return $false
}
$directory = Join-Path ([IO.Path]::GetTempPath()) ('aster-webview2-' + [guid]::NewGuid().ToString('N'))
$null = New-Item -ItemType Directory -Path $directory
$program = Join-Path $directory 'MicrosoftEdgeWebView2RuntimeInstallerX64.exe'
try {
    $packageError = $null
    try { Invoke-WebRequest -UseBasicParsing -Uri '{url}' -OutFile $program -TimeoutSec 600 } catch { $packageError = $_ }
    if ($packageError) {
        # Microsoft retires old packages. Its small installer always fetches the current runtime.
        $small = Join-Path $directory 'MicrosoftEdgeWebview2Setup.exe'
        try {
            Invoke-WebRequest -UseBasicParsing -Uri 'https://go.microsoft.com/fwlink/p/?LinkId=2124703' -OutFile $small -TimeoutSec 120
            $signature = Get-AuthenticodeSignature -LiteralPath $small
            if ($signature.Status -ne 'Valid' -or $signature.SignerCertificate.Subject -notmatch 'O=Microsoft Corporation') {
                throw 'WebView2 bootstrapper failed signature verification.'
            }
            $setup = Start-Process -FilePath $small -ArgumentList @('/silent', '/install') -PassThru
            $null = $setup.WaitForExit(1200000)
        } finally { Remove-Item -LiteralPath $small -ErrorAction SilentlyContinue }
        if (!(Test-Runtime)) { throw $packageError }
        return
    }
    if ((Get-Item -LiteralPath $program).Length -ne {size} -or
        (Get-FileHash -LiteralPath $program -Algorithm SHA256).Hash -ine '{sha256}') {
        throw 'WebView2 {version} failed package verification.'
    }
    $result = Start-Process -FilePath $program -ArgumentList @('/silent', '/install') -Wait -PassThru
    if ($result.ExitCode -ne 0) {
        $usable = $false
        # An "already installed" error is useful only when the runtime is present and valid.
        if ($result.ExitCode -in @(-2147219416, -2147219187)) { $usable = Test-Runtime }
        if (!$usable) { throw ('WebView2 {version} installer failed (0x{0:X8}).' -f $result.ExitCode) }
    }
} finally {
    Remove-Item -LiteralPath $program -ErrorAction SilentlyContinue
    Remove-Item -LiteralPath $directory -ErrorAction SilentlyContinue
}
'@
    $scriptText = $scriptText.Replace('{url}', $pin.url).Replace('{sha256}', $pin.sha256).
        Replace('{version}', $pin.version).Replace('{size}', [string]$pin.size)
    $encoded = [Convert]::ToBase64String([Text.Encoding]::Unicode.GetBytes($scriptText))
    return "powershell.exe -NoProfile -NonInteractive -WindowStyle Hidden -EncodedCommand $encoded"
}

