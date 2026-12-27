$ErrorActionPreference='Stop'
$folder=Join-Path $HOME 'ZeroAgent-Relay'
$exe=Join-Path $folder 'bfg.exe'
$action=New-ScheduledTaskAction -Execute $exe -WorkingDirectory $folder -Argument 'relay serve-ui --config relay.json'
$principal=New-ScheduledTaskPrincipal -UserId ([Security.Principal.WindowsIdentity]::GetCurrent().Name) -LogonType S4U
$opts=New-ScheduledTaskSettingsSet -ExecutionTimeLimit ([timespan]::Zero) -RestartCount 5 -RestartInterval (New-TimeSpan -Minutes 1) -AllowStartIfOnBatteries -DontStopIfGoingOnBatteries
try { Register-ScheduledTask -TaskName 'ZeroAgent-Relay' -Action $action -Trigger (New-ScheduledTaskTrigger -AtStartup) -Principal $principal -Settings $opts -ErrorAction Stop | Out-Null; Start-ScheduledTask -TaskName 'ZeroAgent-Relay'; Start-Sleep -Seconds 2; if ((Get-ScheduledTask -TaskName 'ZeroAgent-Relay').State -ne 'Running') { exit 1 }; exit 0 } catch {exit 1}
