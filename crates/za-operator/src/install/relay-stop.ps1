$ErrorActionPreference='Stop'
$exe=Join-Path $HOME 'ZeroAgent-Relay\bfg.exe'
try { $task=Get-ScheduledTask -TaskName 'ZeroAgent-Relay' -ErrorAction SilentlyContinue; if ($task) { if ($task.Actions.Count -ne 1 -or $task.Actions[0].Execute -ne $exe) { exit 1 }; Stop-ScheduledTask -TaskName 'ZeroAgent-Relay'; Unregister-ScheduledTask -TaskName 'ZeroAgent-Relay' -Confirm:$false }; exit 0 } catch {exit 1}
