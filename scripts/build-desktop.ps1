[CmdletBinding()]
param([switch]$Test)
$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
$framework = Join-Path $env:SystemRoot 'Microsoft.NET\Framework64\v4.0.30319'
$compiler = Join-Path $framework 'csc.exe'
$source = Join-Path $root 'desktop\windows'
$out = Join-Path $root 'target\desktop'
$null = New-Item -ItemType Directory -Force -Path $out
$oldTemp = $env:TEMP
$oldTmp = $env:TMP
try {
    $env:TEMP = $out
    $env:TMP = $out
    $common = @('/nologo', '/platform:x64', '/optimize+', '/warnaserror+', '/codepage:65001',
        '/r:System.Drawing.dll', '/r:System.Windows.Forms.dll',
        "/r:$framework\WPF\UIAutomationClient.dll", "/r:$framework\WPF\UIAutomationTypes.dll",
        "/r:$framework\WPF\WindowsBase.dll", "$source\Window.cs", "$source\Snapshot.cs", "$source\Helper.cs")
    $app = Join-Path $out 'za-desktop-helper.exe'
    & $compiler /target:winexe "/out:$app" @common
    if ($LASTEXITCODE -ne 0) { throw 'Desktop helper build failed' }
    Write-Output $app
    if ($Test) {
        $tests = Join-Path $out 'desktop-tests.exe'
        & $compiler /target:exe /main:ZeroAgent.Desktop.Tests "/out:$tests" @common "$source\Tests.cs"
        if ($LASTEXITCODE -ne 0) { throw 'Test build failed' }
        & $tests
        if ($LASTEXITCODE -ne 0) { throw 'Desktop helper tests failed' }
    }
} finally {
    $env:TEMP = $oldTemp
    $env:TMP = $oldTmp
}
