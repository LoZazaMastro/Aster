param([Parameter(Mandatory=$true)][string]$Executable, [string]$Preview, [string]$Msi)
$ErrorActionPreference = 'Stop'
if ([Threading.Thread]::CurrentThread.ApartmentState -ne 'STA') { throw 'Run Windows PowerShell with -STA.' }
Add-Type -AssemblyName PresentationFramework
$path = (Resolve-Path -LiteralPath $Executable).Path
$assembly = [Reflection.Assembly]::LoadFile($path)
$program = $assembly.GetType('Aster.Setup.Program', $true)
$setup = $assembly.GetType('Aster.Setup.SetupWindow', $true)
$hidden = [Reflection.BindingFlags]'NonPublic,Instance'
$static = [Reflection.BindingFlags]'NonPublic,Static'
[string]$folder = Join-Path $env:ProgramFiles 'Aster'
$instance = $setup.GetConstructors($hidden)[0].Invoke(@($folder, $true, $true, $true, $false, $null, $null, $null))
$window = $setup.GetField('Window',$hidden).GetValue($instance)
if ($window.Width -ne 872 -or $window.Height -ne 592 -or $window.FindName('Folder').Text -ne $folder -or !$window.Icon -or !$window.FindName('Eye')) { throw 'Unexpected setup layout.' }
if ($window.Title -ne 'Aster Setup' -or $window.FindName('Primary').Content -ne 'Next' -or $window.FindName('Cancel').Content -ne 'Cancel') { throw 'Expected English setup controls.' }
if ($Preview) {
    $content = $window.Content
    $size = [Windows.Size]::new($window.Width,$window.Height)
    $content.Measure($size); $content.Arrange([Windows.Rect]::new($size)); $content.UpdateLayout()
    $bitmap = [Windows.Media.Imaging.RenderTargetBitmap]::new(2 * $size.Width,2 * $size.Height,192,192,[Windows.Media.PixelFormats]::Pbgra32)
    $bitmap.Render($content)
    $encoder = New-Object Windows.Media.Imaging.PngBitmapEncoder
    $encoder.Frames.Add([Windows.Media.Imaging.BitmapFrame]::Create($bitmap))
    $image = [IO.File]::Create([IO.Path]::GetFullPath($Preview))
    try { $encoder.Save($image) } finally { $image.Dispose() }
}
# A syntactically valid nonce without a waiting setup is not consent.
$orphan = $setup.GetConstructors($hidden)[0].Invoke(@($folder, $true, $true, $true, $true, $null, $null, ('Local\AsterSetupHandOff-' + [Guid]::NewGuid().ToString('N'))))
if ($setup.GetField('accepted',$hidden).GetValue($orphan) -or $setup.GetField('page',$hidden).GetValue($orphan).ToString() -ne 'Welcome') { throw 'Orphaned installer skipped consent.' }
# Exercise hidden WPF controls in reduced motion, without showing or running the installer.
$setup.GetField('motion',$hidden).SetValue($instance,$false)
$go = $setup.GetMethod('Go',$hidden)
# Verify the actual WPF handlers without opening a window, elevating, or starting MSI.
function Invoke-SetupButton($panel, [string]$name) {
    $panel.FindName($name).RaiseEvent([Windows.RoutedEventArgs]::new([Windows.Controls.Primitives.ButtonBase]::ClickEvent))
}
function Assert-SetupPage([string]$name, [string]$action) {
    if ($window.FindName($name).Visibility -ne 'Visible' -or $window.FindName('Primary').Content -ne $action) { throw "Expected $name and $action." }
}
Invoke-SetupButton $window Primary
Assert-SetupPage Terms Accept
if ($window.FindName('Cancel').Content -ne 'Decline' -or $window.FindName('Primary').IsDefault) { throw 'Unexpected terms controls.' }
$go.Invoke($instance,@([int]1))
Assert-SetupPage Terms Accept
Invoke-SetupButton $window Primary
Assert-SetupPage Where Next
Invoke-SetupButton $window Aside
Assert-SetupPage Terms Accept
if ($setup.GetField('accepted',$hidden).GetValue($instance)) { throw 'Returning should reset consent.' }
Invoke-SetupButton $window Aside
Assert-SetupPage Welcome Next
Invoke-SetupButton $window Primary
Invoke-SetupButton $window Primary
Assert-SetupPage Where Next
Invoke-SetupButton $window Primary
Assert-SetupPage Shortcuts Install
if (!$setup.GetField('accepted',$hidden).GetValue($instance) -or $window.FindName('Cancel').Content -ne 'Cancel') { throw 'Missing consent or cancel.' }
$decline = $setup.GetConstructors($hidden)[0].Invoke(@($folder, $true, $true, $true, $false, $null, $null, $null))
$setup.GetField('motion',$hidden).SetValue($decline,$false)
$declineWindow = $setup.GetField('Window',$hidden).GetValue($decline)
Invoke-SetupButton $declineWindow Primary
Invoke-SetupButton $declineWindow Cancel
if ($setup.GetField('accepted',$hidden).GetValue($decline) -or $setup.GetField('working',$hidden).GetValue($decline) -or
    $setup.GetField('ExitCode',$hidden).GetValue($decline) -ne 1602 -or $declineWindow.IsLoaded) { throw 'Decline must leave setup without installing.' }
foreach ($desktop in @($true,$false)) {
    foreach ($start in @($true,$false)) {
        $options = $program.GetMethod('Options',$static).Invoke($null,@($folder,$desktop,$start))
        if ($options.Contains('AsterDesktop') -eq $desktop -or $options.Contains('AsterStartMenu') -eq $start -or !$options.Contains("ASTER_INSTALL_DIR=""$folder""")) {
            throw "Incorrect MSI feature selection: $options"
        }
    }
}
$resultTitles = @{ 0 = 'Installation complete'; 3010 = 'Installation complete'; 1602 = 'Installation cancelled'; 1603 = 'Installation failed' }
foreach ($code in @(0,3010,1602,1603)) {
    $setup.GetMethod('Complete',$hidden).Invoke($instance,@([uint32]$code,$null))
    $button = if ($code -in @(0,3010)) { 'Finish' } else { 'Close' }
    if ($window.FindName('StateTitle').Text -ne $resultTitles[$code] -or $window.FindName('Primary').Content -ne $button -or
        $setup.GetField('ExitCode',$hidden).GetValue($instance) -ne $code -or $window.FindName('Progress').Visibility -ne 'Collapsed') { throw 'Installer result display does not match Windows Installer.' }
}
$payload = $assembly.GetManifestResourceStream('Aster.msi')
try {
    if ($Msi) {
        $hash = [Security.Cryptography.SHA256]::Create()
        try { $actual = [BitConverter]::ToString($hash.ComputeHash($payload)).Replace('-','') } finally { $hash.Dispose() }
        if ($actual -ne (Get-FileHash -LiteralPath $Msi -Algorithm SHA256).Hash) { throw 'Embedded MSI differs from the release artifact.' }
        $payload.Position = 0
    }
    if (!$program.GetMethod('Verified',$static).Invoke($null,@($payload))) { throw 'MSI digest mismatch.' }
} finally { $payload.Dispose() }
# Cost the actual transformed package without running its installation sequences.
$root = Join-Path ([IO.Path]::GetTempPath()) ('Aster-setup-verify-' + [guid]::NewGuid().ToString('N'))
$null = New-Item -ItemType Directory -Path $root
$copy = Join-Path $root 'Aster.msi'
$mst = Join-Path $root 'AsterOptions.mst'
try {
    foreach ($pair in @(@('Aster.msi',$copy),@('AsterOptions.mst',$mst))) {
        $inputStream = $assembly.GetManifestResourceStream($pair[0])
        $outputStream = [IO.File]::Create($pair[1])
        try { $inputStream.CopyTo($outputStream) } finally { $inputStream.Dispose(); $outputStream.Dispose() }
    }
    $installer = New-Object -ComObject WindowsInstaller.Installer
    $database = $installer.OpenDatabase($copy,1)
    try {
        $database.ApplyTransform($mst,0)
        $database.Commit()
        . (Join-Path $PSScriptRoot 'ExternalBinaries.ps1')
        $view = $database.OpenView("SELECT Target FROM CustomAction WHERE Action='DownloadAndInvokeBootstrapper'")
        try {
            $null = $view.Execute()
            $record = $view.Fetch()
            if (!$record) { throw 'Missing WebView2 prerequisite.' }
            try {
                if ($record.StringData(1) -cne (Get-AsterWebView2Command)) { throw 'Incorrect WebView2 version or hash in the MSI transform.' }
            } finally { $null = [Runtime.InteropServices.Marshal]::FinalReleaseComObject($record) }
        } finally { $null = $view.Close(); $null = [Runtime.InteropServices.Marshal]::FinalReleaseComObject($view) }
    } finally { $null = [Runtime.InteropServices.Marshal]::FinalReleaseComObject($database) }
    foreach ($desktop in @($true,$false)) {
        foreach ($start in @($true,$false)) {
            $session = $installer.OpenPackage($copy,1)
            try {
                if ($session.Property('ProductLanguage') -ne '1033') { throw 'Expected US English MSI (1033).' }
                $session.Property('INSTALLDIR') = (Join-Path $env:ProgramFiles 'OldAsterFixture')
                $session.Property('ASTER_INSTALL_DIR') = $folder
                if ($session.DoAction('AsterUseChosenFolder') -ne 1 -or $session.Property('INSTALLDIR') -ne $folder) { throw 'Selected folder did not override the previous location.' }
                $session.Property('ADDLOCAL') = 'ALL'
                $removed = @()
                if (!$desktop) { $removed += 'AsterDesktop' }
                if (!$start) { $removed += 'AsterStartMenu' }
                if ($removed.Count) { $session.Property('REMOVE') = ($removed -join ',') }
                foreach ($action in @('CostInitialize','FileCost','CostFinalize')) {
                    if ($session.DoAction($action) -ne 1) { throw "$action failed while costing the isolated copy." }
                }
                $desktopState = $session.FeatureRequestState('AsterDesktop')
                $startState = $session.FeatureRequestState('AsterStartMenu')
                if ($session.FeatureRequestState('MainProgram') -ne 3 -or ($desktopState -eq 3) -ne $desktop -or ($startState -eq 3) -ne $start) {
                    throw "Unexpected MSI plan: desktop=$desktopState, Start=$startState."
                }
            } finally { $null = [Runtime.InteropServices.Marshal]::FinalReleaseComObject($session) }
        }
    }
    $null = [Runtime.InteropServices.Marshal]::FinalReleaseComObject($installer)
} finally {
    [GC]::Collect(); [GC]::WaitForPendingFinalizers()
    if ((Split-Path -Leaf $root) -match '^Aster-setup-verify-[0-9a-f]{32}$') {
        foreach ($file in @($copy,$mst)) { if ([IO.File]::Exists($file)) { [IO.File]::Delete($file) } }
        [IO.Directory]::Delete($root)
    }
}
Write-Output ('Verified embedded MSI, WPF window, four feature choices, success, restart, cancellation and failure. Version ' + $assembly.GetName().Version)
