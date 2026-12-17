# Only for freshly built packages on disposable Windows and Linux runners.
$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $true
$dir = Join-Path $PSScriptRoot '../target/packages'
$pattern = if ($IsWindows) { 'Kitweft-windows-*-preview.zip' } else { 'Kitweft-linux-*-preview.tar.gz' }
$packages = @(Get-ChildItem $dir -Filter $pattern -File)
if ($packages.Count -ne 1) { throw 'Expected one native archive' }
$archive = $packages[0].FullName
$hash = (Get-FileHash $archive -Algorithm SHA256).Hash.ToLowerInvariant()
$installer = Join-Path $dir $(if ($IsWindows) { 'kitweft-install.exe' } else { 'kitweft-install' })
$root = [System.IO.Directory]::CreateTempSubdirectory("kitweft-").FullName
$project = New-Item -ItemType Directory -Path "$root/project" -Force
$prefix = Join-Path $root 'installation'
& $installer --prefix $prefix install $archive --sha256 $hash
& $installer --prefix $prefix verify
$program = if ($IsWindows) { 'Kitweft.exe' } else { 'Kitweft/kitweft-desktop' }
$env:HOME = $env:USERPROFILE = $root
$app = Start-Process "$prefix/current/$program" -WorkingDirectory $project.FullName -ArgumentList '.' -PassThru -NoNewWindow
try {
    $seen = 0
    for ($i = 0; $i -lt 100; $i++) {
        if ($app.WaitForExit(300)) { throw "Kitweft exited early ($($app.ExitCode))" }
        $app.Refresh()
        if ($IsWindows) {
            $visible = $app.MainWindowHandle -ne 0 -and $app.MainWindowTitle -eq 'Kitweft' -and $app.Responding
        } else {
            # This Xvfb display is private to this step.
            $PSNativeCommandUseErrorActionPreference = $false
            $info = xwininfo -name Kitweft 2>$null
            $visible = $LASTEXITCODE -eq 0 -and ($info -match 'Map State: IsViewable')
            $PSNativeCommandUseErrorActionPreference = $true
        }
        $seen = if ($visible) { $seen + 1 } else { 0 }
        if ($seen -ge 7) {
            Write-Host 'PASS installed Kitweft window'
            return
        }
    }
    throw 'No Kitweft window appeared within 30 seconds'
} finally {
    if (!$app.HasExited) { $app.Kill(); $app.WaitForExit() }
    Remove-Item -LiteralPath $root -Recurse -Force
}
