try {
    $ErrorActionPreference='Stop'
    $folder=Join-Path $HOME 'ZeroAgent-Relay'
    $exe=Join-Path $folder 'bfg.exe'
    $next=Join-Path $folder 'bfg.next.exe'
    $old=Join-Path $folder 'bfg.previous.exe'
    $name='ZeroAgent-Relay'
    $task=Get-ScheduledTask -TaskPath '\' -TaskName $name
    if ($task.Actions.Count -ne 1 -or $task.Actions[0].Execute -ne $exe -or $task.Actions[0].WorkingDirectory -ne $folder -or $task.Actions[0].Arguments -ne 'relay serve-ui --config relay.json') {exit 2}
    foreach ($p in @($folder,$exe,$next,(Join-Path $folder 'relay.json'))) {if ((Get-Item -LiteralPath $p -Force).Attributes -band [IO.FileAttributes]::ReparsePoint) {exit 2}}
    if (Test-Path -LiteralPath $old) {exit 2}
    & $next --version | Out-Null
    if ($LASTEXITCODE -ne 0) {exit 2}
    try {
        Stop-ScheduledTask -InputObject $task
        Start-Sleep -Seconds 2
        [IO.File]::Replace($next,$exe,$old)
        Start-ScheduledTask -InputObject $task
        Start-Sleep -Seconds 3
        if ((Get-ScheduledTask -TaskPath '\' -TaskName $name).State -ne 'Running') {throw 'start'}
    } catch {
        if ([IO.File]::Exists($old)) {
            Stop-ScheduledTask -InputObject $task
            Start-Sleep -Seconds 2
            # PowerShell 5.1 converts a null backup path to an invalid empty string.
            # The installer removes the failed candidate after a nonzero exit.
            [IO.File]::Replace($old,$exe,$next)
        }
        Start-ScheduledTask -InputObject $task
        exit 1
    }
    [IO.File]::Delete($old)
    exit 0
} catch { exit 1 }
