param([string]$Msi)
$ErrorActionPreference = 'Stop'
. (Join-Path $PSScriptRoot 'ExternalBinaries.ps1')

foreach ($id in @('yt-dlp', 'yt-dlp-bundled', 'libmpv-wrapper', 'libmpv', 'webview2')) {
    $null = Get-AsterBinaryPin $id
}
$dir = Join-Path ([IO.Path]::GetTempPath()) ('aster-pins-test-' + [guid]::NewGuid().ToString('N'))
$null = New-Item -ItemType Directory -Path $dir
try {
    $fakeManifest = Join-Path $dir 'pins.json'
    foreach ($fixture in @(
        '{}',
        '{"missing":{"version":"1.0","url":"https://example.test/1.0/example.exe","size":1}}',
        '{"missing":{"version":"","url":"https://example.test/1.0/example.exe","size":1,"sha256":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"}}',
        '{"missing":{"version":"1.0","url":"https://example.test/latest/example.exe","size":1,"sha256":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"}}',
        '{"missing":{"version":"1.0","url":"https://example.test/1.0/example.exe","size":"unparseable","sha256":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"}}'
    )) {
        Set-Content -LiteralPath $fakeManifest -Value $fixture -Encoding ascii
        $refused = $false
        try { $null = Get-AsterBinaryPin 'missing' $fakeManifest } catch { $refused = $true }
        if (!$refused) { throw 'A missing version or digest, or a floating release URL, was accepted.' }
    }
    $fake = Join-Path $dir 'payload.txt'
    [IO.File]::WriteAllText($fake, 'original')
    $expectedHash = (Get-FileHash -LiteralPath $fake -Algorithm SHA256).Hash
    if (!(Test-AsterBinaryHash $fake $expectedHash)) { throw 'A valid payload was rejected.' }
    [IO.File]::WriteAllText($fake, 'modified')
    if (Test-AsterBinaryHash $fake $expectedHash) { throw 'A modified payload was accepted.' }

    $command = Get-AsterWebView2Command
    $encoded = ($command -split ' ')[-1]
    $scriptText = [Text.Encoding]::Unicode.GetString([Convert]::FromBase64String($encoded))
    $null = [scriptblock]::Create($scriptText)
    $pin = Get-AsterBinaryPin 'webview2'
    foreach ($expected in @($pin.version, $pin.url, $pin.sha256, [string]$pin.size)) {
        if (!$scriptText.Contains($expected)) { throw 'A pinned WebView2 value is missing from the MSI action.' }
    }
    $package = $scriptText.IndexOf('Start-Process -FilePath $program')
    if ($scriptText.IndexOf('Get-FileHash') -lt 0 -or $scriptText.IndexOf('Get-FileHash') -ge $package) {
        throw 'WebView2 must verify the hash before execution.'
    }
    $small = $scriptText.IndexOf('Start-Process -FilePath $small')
    $signed = $scriptText.IndexOf('Get-AuthenticodeSignature -LiteralPath $small')
    if ($signed -lt 0 -or $signed -ge $small) { throw 'The WebView2 bootstrapper must be verified before execution.' }

    if ($Msi) {
        # Use the same SQL helper as the wrapper, without running Build.ps1 or installing.
        $ast = [Management.Automation.Language.Parser]::ParseFile((Join-Path $PSScriptRoot 'Build.ps1'), [ref]$null, [ref]$null)
        $function = $ast.Find({ param($node) $node -is [Management.Automation.Language.FunctionDefinitionAst] -and $node.Name -eq 'Execute-Sql' }, $true)
        . ([scriptblock]::Create($function.Extent.Text))
        $changed = Join-Path $dir 'changed.msi'
        $checked = Join-Path $dir 'checked.msi'
        $transform = Join-Path $dir 'pin.mst'
        $Msi = (Resolve-Path -LiteralPath $Msi).Path
        Copy-Item -LiteralPath $Msi -Destination $changed
        Copy-Item -LiteralPath $Msi -Destination $checked
        $installer = New-Object -ComObject WindowsInstaller.Installer
        try {
            $db = $installer.OpenDatabase($changed, 1)
            try {
                $record = $installer.CreateRecord(1)
                try {
                    $record.StringData(1) = $command
                    Execute-Sql $db "UPDATE CustomAction SET Target=? WHERE Action='DownloadAndInvokeBootstrapper'" $record
                    $db.Commit()
                } finally { $null = [Runtime.InteropServices.Marshal]::FinalReleaseComObject($record) }
            } finally { $null = [Runtime.InteropServices.Marshal]::FinalReleaseComObject($db) }
            $db = $installer.OpenDatabase($changed, 0)
            try {
                $before = $installer.OpenDatabase($Msi, 0)
                try {
                    if (!$db.GenerateTransform($before,$transform)) { throw 'Empty WebView2 test transform.' }
                    $db.CreateTransformSummaryInfo($before, $transform, 0, 0x922)
                } finally { $null = [Runtime.InteropServices.Marshal]::FinalReleaseComObject($before) }
            } finally { $null = [Runtime.InteropServices.Marshal]::FinalReleaseComObject($db) }
            $db = $installer.OpenDatabase($checked, 1)
            try {
                $db.ApplyTransform($transform,0)
                $view = $db.OpenView("SELECT Target FROM CustomAction WHERE Action='DownloadAndInvokeBootstrapper'")
                try {
                    $view.Execute()
                    $row = $view.Fetch()
                    if (!$row) { throw 'WebView2 action missing after transform.' }
                    try {
                        if ($row.StringData(1) -cne $command) { throw 'WebView2 pin was lost in the MSI transform.' }
                    } finally { $null = [Runtime.InteropServices.Marshal]::FinalReleaseComObject($row) }
                } finally { $view.Close(); $null = [Runtime.InteropServices.Marshal]::FinalReleaseComObject($view) }
            } finally { $null = [Runtime.InteropServices.Marshal]::FinalReleaseComObject($db) }
        } finally { $null = [Runtime.InteropServices.Marshal]::FinalReleaseComObject($installer) }
    }
    'External binary pins verified.'
} finally {
    foreach ($name in @('pins.json','payload.txt','changed.msi','checked.msi','pin.mst')) {
        Remove-Item -LiteralPath (Join-Path $dir $name) -ErrorAction SilentlyContinue
    }
    Remove-Item -LiteralPath $dir -ErrorAction SilentlyContinue
}
