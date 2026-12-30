# Windows node only. One visible, non-elevated boot task for this account.
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
$identity = [Security.Principal.WindowsIdentity]::GetCurrent()
$sid = $identity.User.Value
$name = 'ZeroAgent Operator ' + $sid
$exe = $env:BFG_OPERATOR_EXE
$op = $env:BFG_OPERATOR_ACTION
$description = 'ZeroAgent Operator. Start at boot without granting job permissions.'
function Get-ZeroAgentBootTask {
    $items = @(Get-ScheduledTask -TaskPath '\' | Where-Object { $_.TaskName -eq $name })
    if ($items.Count -eq 0) { return }
    $item = $items[0]
    if ($items.Count -ne 1 -or $item.Description -ne $description -or
        $item.Actions.Count -ne 1 -or $item.Actions[0].Execute -ne $exe -or
        $item.Actions[0].Arguments -cne 'operator run' -or
        $item.Principal.LogonType -ne 'S4U' -or $item.Principal.RunLevel -ne 'Limited' -or
        $item.Triggers.Count -ne 1 -or $item.Triggers[0].CimClass.CimClassName -ne 'MSFT_TaskBootTrigger') {
        throw 'Unexpected task'
    }
    $owner = $item.Principal.UserId
    if ($owner -ne $sid -and $owner -ne $identity.Name -and
        ([Security.Principal.NTAccount]::new($owner)).Translate([Security.Principal.SecurityIdentifier]).Value -ne $sid) {
        throw 'Unexpected owner'
    }
    return $item
}
$existing = Get-ZeroAgentBootTask
if ($op -eq 'install') {
    if ($existing) {
        Write-Output 'exists'
        exit 0
    }
    $op = 'enable'
}
if ($op -eq 'disable') {
    if ($existing) {
        Unregister-ScheduledTask -TaskName $name -TaskPath '\' -Confirm:$false
        if (Get-ZeroAgentBootTask) { throw 'Still registered' }
    }
    Write-Output 'disabled'
    exit 0
}
$created = $false
try {
    if ($op -eq 'enable' -and !$existing) {
        $action = New-ScheduledTaskAction -Execute $exe -Argument 'operator run'
        $trigger = New-ScheduledTaskTrigger -AtStartup
        $user = New-ScheduledTaskPrincipal -UserId $sid -LogonType S4U -RunLevel Limited
        $settings = New-ScheduledTaskSettingsSet -ExecutionTimeLimit ([TimeSpan]::Zero) -AllowStartIfOnBatteries -DontStopIfGoingOnBatteries -MultipleInstances IgnoreNew -RestartCount 3 -RestartInterval (New-TimeSpan -Minutes 1)
        Register-ScheduledTask -TaskName $name -TaskPath '\' -Action $action -Trigger $trigger -Settings $settings -Principal $user -Description $description | Out-Null
        $created = $true
        $existing = Get-ZeroAgentBootTask
    }
    if (!$existing -or !$existing.Settings.Enabled -or !$existing.Triggers[0].Enabled) {
        if ($op -ne 'status') { throw 'Boot task unavailable' }
        Write-Output 'disabled'
        exit 0
    }
    if ($op -eq 'stop' -and $existing.State -eq 'Running') {
        Stop-ScheduledTask -TaskName $name -TaskPath '\'
        for ($count=0; $count -lt 50 -and (Get-ZeroAgentBootTask).State -eq 'Running'; $count++) {
            Start-Sleep -Milliseconds 100
        }
        if ((Get-ZeroAgentBootTask).State -eq 'Running') { throw 'Still running' }
    }
    if ($op -eq 'start') {
        Start-ScheduledTask -TaskName $name -TaskPath '\'
    }
    Write-Output 'enabled'
} catch {
    if ($created -and (Get-ZeroAgentBootTask)) {
        Unregister-ScheduledTask -TaskName $name -TaskPath '\' -Confirm:$false
    }
    throw
}
