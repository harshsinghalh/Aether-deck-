# Run only in an isolated disposable Windows test account.
param([Parameter(Mandatory)][string]$Setup, [int]$Cycles = 50)
$ErrorActionPreference = 'Stop'
$folder = Join-Path $env:RUNNER_TEMP 'AetherDeck QA'
$manifest = Get-Content -LiteralPath ./Windows-payload.sha256
foreach ($pass in 1..3) {
    $install = Start-Process -FilePath $Setup -ArgumentList "/S /D=$folder" -Wait -PassThru
    if ($install.ExitCode -ne 0) { throw "Setup failed on pass $pass" }
    foreach ($entry in $manifest) {
        if ($entry -notmatch '^([a-f0-9]{64})  ([a-z0-9_.-]+)$') { throw 'Invalid file list' }
        $actual = Get-FileHash -LiteralPath (Join-Path $folder $Matches[2]) -Algorithm SHA256
        if ($actual.Hash -ne $Matches[1]) { throw 'Extracted file digest mismatch' }
    }
    Write-Host "Install + file verification $pass passed"
}
$ui = Join-Path $folder 'aether-host-ui.exe'
$hostExe = Join-Path $folder 'aether-host-daemon.exe'
for ($i=1; $i -le $Cycles; $i++) {
    $app = Start-Process -FilePath $ui -PassThru
    if (-not $app.WaitForInputIdle(15000)) { throw "UI not ready at $i" }
    for ($j=0; $j -lt 50; $j++) {
        $app.Refresh()
        if ($app.MainWindowTitle -match 'AetherDeck.*Windows host') { break }
        Start-Sleep -Milliseconds 100
    }
    if ($app.MainWindowTitle -notmatch 'AetherDeck.*Windows host' -or !$app.Responding) {
        throw "Launcher window failed to respond at $i"
    }
    1..4 | ForEach-Object {
        & $hostExe windows | Out-Null
        if ($LASTEXITCODE -ne 0) { throw "Host enumeration failed at $i" }
    }
    if (!$app.CloseMainWindow() -or !$app.WaitForExit(15000) -or $app.ExitCode -ne 0) {
        throw "Launcher shutdown failed at $i"
    }
    $app.Dispose()
    if ($i % 10 -eq 0) { Write-Host "UI launch/close cycles $i, host cycles $($i*4)" }
}
