# Windows Update contract test. No COM objects, external services or installers.
$ErrorActionPreference = 'Stop'
. (Join-Path $PSScriptRoot '../crates/zero-agent/src/operator/security.ps1')
function New-OperatorTestUpdate([bool]$accepted, [bool]$prompt) {
    [PSCustomObject]@{
        EulaAccepted = $accepted
        InstallationBehavior = [PSCustomObject]@{CanRequestUserInput = $prompt}
        Categories = @([PSCustomObject]@{CategoryID = '0fa1201d-4330-4fa8-8ae9-b877473b6441'})
    }
}
$sample = @((New-OperatorTestUpdate $true $false), (New-OperatorTestUpdate $false $false),
            (New-OperatorTestUpdate $true $true))
$fixture = [PSCustomObject]@{
    ClientApplicationID = ''
    RebootRequired = $false
    ResultCode = 2
    RebootRequiredBeforeInstallation = $false
    IsBusy = $false
    AllowSourcePrompts = $true
    Updates = $null
    Installs = 0
}
foreach ($method in 'CreateUpdateSearcher','CreateUpdateDownloader','CreateUpdateInstaller') {
    Add-Member -InputObject $fixture -MemberType ScriptMethod -Name $method -Value { $this }
}
Add-Member -InputObject $fixture -MemberType ScriptMethod -Name Search -Value {
    param($query)
    if ($query -notmatch 'IsInstalled=0 and IsHidden=0' -or
        $query -notmatch "CategoryIDs contains '0fa1201d-4330-4fa8-8ae9-b877473b6441'") { throw 'filter missing' }
    [PSCustomObject]@{ResultCode = 2; Updates = $sample}
}
Add-Member -InputObject $fixture -MemberType ScriptMethod -Name Download -Value { $this }
Add-Member -InputObject $fixture -MemberType ScriptMethod -Name Install -Value {
    if ($this.Updates.Count -ne 1 -or $this.AllowSourcePrompts) { throw 'incorrect selection' }
    $this.Installs++
    $this.RebootRequired = $true
    $this
}
Add-Member -InputObject $fixture -MemberType ScriptMethod -Name GetUpdateResult -Value { $this }
function Invoke-OperatorTestCase {
    Invoke-OperatorSecurityUpdate $fixture ([System.Collections.ArrayList]::new()) $fixture
}
if ((Invoke-OperatorTestCase) -ne '1 1 2') {throw 'incorrect result'}
if ((Invoke-OperatorTestCase) -ne '0 1 3') {throw 'reboot required'}
$fixture.RebootRequired = $false
$fixture.ResultCode = 3
$rejected = $false
try { $null = Invoke-OperatorTestCase } catch { $rejected = $_.Exception.Message -like '*incomplete download*' }
if (!$rejected -or $fixture.Installs -ne 1) {throw 'unexpected install'}
$sample[0].Categories[0].CategoryID = 'other'
$rejected = $false
try { $null = Invoke-OperatorTestCase } catch { $rejected = $_.Exception.Message -like '*unexpected category*' }
if (!$rejected) {throw 'category was not checked'}
'4 offline checks passed'
