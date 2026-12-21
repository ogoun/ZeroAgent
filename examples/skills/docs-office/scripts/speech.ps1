# Windows desktop recognizers only. Never open the microphone.
param([Parameter(Mandatory)][string]$SourceFile, [Parameter(Mandatory)][string]$LanguageTag)
$ErrorActionPreference = 'Stop'
[Console]::OutputEncoding = [System.Text.UTF8Encoding]::new($false)
Add-Type -AssemblyName System.Speech
$recognizer = [System.Speech.Recognition.SpeechRecognitionEngine]::InstalledRecognizers() |
    Where-Object { $_.Culture.Name -eq $LanguageTag } | Select-Object -First 1
if ($null -eq $recognizer) { throw 'Requested Windows desktop speech recognizer is unavailable' }
$engine = [System.Speech.Recognition.SpeechRecognitionEngine]::new($recognizer)
try {
    $engine.LoadGrammar([System.Speech.Recognition.DictationGrammar]::new())
    $engine.SetInputToWaveFile($SourceFile)
    # Keep one audio timeline across pauses between sentences.
    Register-ObjectEvent -InputObject $engine -EventName SpeechRecognized -SourceIdentifier OfficePhrase
    Register-ObjectEvent -InputObject $engine -EventName RecognizeCompleted -SourceIdentifier OfficeEnd
    $engine.RecognizeAsync([System.Speech.Recognition.RecognizeMode]::Multiple)
    while ($true) {
        $next = Wait-Event -Timeout 45
        if ($null -eq $next) { throw 'Recognition timed out' }
        Remove-Event -EventIdentifier $next.EventIdentifier
        if ($next.SourceIdentifier -eq 'OfficeEnd') {
            if ($next.SourceEventArgs.Error -or $next.SourceEventArgs.Cancelled) { throw 'Incomplete recognition' }
            break
        }
        if ($next.SourceIdentifier -ne 'OfficePhrase') { continue }
        $part = $next.SourceEventArgs.Result
        $segment = [ordered]@{
            start_ms = [long]$part.Audio.AudioPosition.TotalMilliseconds
            duration_ms = [long]$part.Audio.Duration.TotalMilliseconds
            confidence = [Math]::Round([double]$part.Confidence, 3)
            text = $part.Text
        }
        [Console]::WriteLine((ConvertTo-Json -Compress -InputObject $segment))
    }
}
finally {
    Unregister-Event -SourceIdentifier OfficePhrase -ErrorAction SilentlyContinue
    Unregister-Event -SourceIdentifier OfficeEnd -ErrorAction SilentlyContinue
    $engine.Dispose()
}
