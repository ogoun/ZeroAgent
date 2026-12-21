# The production caller supplies local Windows Update objects.
function Invoke-OperatorSecurityUpdate($session, $batch, $systemInfo) {
    $ErrorActionPreference = 'Stop'
    $ProgressPreference = 'SilentlyContinue'
    $session.ClientApplicationID = 'ZeroAgent Operator'
    $searcher = $session.CreateUpdateSearcher()
    $security = '0fa1201d-4330-4fa8-8ae9-b877473b6441'
    $result = $searcher.Search("IsInstalled=0 and IsHidden=0 and Type='Software' and CategoryIDs contains '$security'")
    if ($result.ResultCode -ne 2) { throw 'incomplete search' }
    foreach ($item in $result.Updates) {
        if (!$item.EulaAccepted -or $item.InstallationBehavior.CanRequestUserInput) { continue }
        if ($item.Categories.CategoryID -notcontains $security) { throw 'unexpected category' }
        [void]$batch.Add($item)
    }
    $installed = 0
    $reboot = [bool]$systemInfo.RebootRequired
    if ($batch.Count -gt 0 -and !$reboot) {
        $download = $session.CreateUpdateDownloader()
        $download.Updates = $batch
        if ($download.Download().ResultCode -ne 2) { throw 'incomplete download' }
        $installer = $session.CreateUpdateInstaller()
        $installer.Updates = $batch
        $installer.AllowSourcePrompts = $false
        if ($installer.IsBusy -or $installer.RebootRequiredBeforeInstallation) { throw 'not ready' }
        $installation = $installer.Install()
        $reboot = [bool]$installation.RebootRequired
        for ($i=0; $i -lt $batch.Count; $i++) {
            if ($installation.GetUpdateResult($i).ResultCode -eq 2) { $installed++ }
        }
    }
    '{0} {1} {2}' -f $installed, [int]$reboot, ($result.Updates.Count - $installed)
}
