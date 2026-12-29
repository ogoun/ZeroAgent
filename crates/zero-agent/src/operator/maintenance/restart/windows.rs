//! Match the same Windows source on both sides of the restart. Switching
//! sources alone must never count as a reboot. No PowerShell modules needed.
use super::{Console, Report};
use crate::operator::console::execute_with_timeout;

// Kernel-General 12 records OS startup. The System log may already have
// rotated, in which case pin the WMI boot time for this entire job.
const PROBE: &str = r#"
$stamp=$null
if ($source -ne 'wmi') {
 try {
  $q=[System.Diagnostics.Eventing.Reader.EventLogQuery]::new('System',[System.Diagnostics.Eventing.Reader.PathType]::LogName,"*[System[Provider[@Name='Microsoft-Windows-Kernel-General'] and EventID=12]]")
  $q.ReverseDirection=$true
  $reader=[System.Diagnostics.Eventing.Reader.EventLogReader]::new($q)
  try {
   $event12=$reader.ReadEvent()
   if ($null -ne $event12) {
    try { $stamp='event-'+$event12.TimeCreated.ToUniversalTime().Ticks }
    finally { $event12.Dispose() }
   }
  } finally { $reader.Dispose() }
 } catch {}
}
if (!$stamp -and $source -ne 'event') {
 $os=([wmisearcher]'SELECT LastBootUpTime FROM Win32_OperatingSystem').Get()
 foreach ($row in $os) {
  $dt=[System.Management.ManagementDateTimeConverter]::ToDateTime($row.LastBootUpTime)
  $stamp='wmi-'+$dt.ToUniversalTime().Ticks
 }
}
if (!$stamp) {exit 1}
[Console]::WriteLine('BFG-BOOT='+$stamp)
"#;

fn decode(output: &str, source: &str) -> Option<String> {
    let mut ids = output.lines().filter_map(|line| {
        line.trim_start_matches('\u{feff}')
            .strip_prefix("BFG-BOOT=")
    });
    let id = ids.next()?;
    let kind = origin(id)?;
    (ids.next().is_none() && (source.is_empty() || source == kind)).then(|| id.to_owned())
}

fn origin(id: &str) -> Option<&'static str> {
    let (kind, ticks) = id.split_once('-')?;
    let source = match kind {
        "event" => "event",
        "wmi" => "wmi",
        _ => return None,
    };
    (ticks.len() == 18 && ticks.bytes().all(|b| b.is_ascii_digit()) && !ticks.starts_with('0'))
        .then_some(source)
}

pub(super) async fn boot(cmd: &Console, previous: Option<&str>) -> Option<String> {
    let source = match previous {
        None => "",
        Some(id) => origin(id)?,
    };
    let query = Console {
        stage: None,
        maintenance: None,
        platform: cmd.platform,
        text: format!("$source='{source}'\n{PROBE}"),
    };
    let Report::Command(out) = execute_with_timeout(query, 30).await else {
        return None;
    };
    #[cfg(test)]
    if out.code != 0 || decode(&out.stdout, source).is_none() {
        eprintln!(
            "Windows startup probe code={} truncated={} stdout_len={} stderr_len={}",
            out.code,
            out.truncated,
            out.stdout.len(),
            out.stderr.len()
        );
    }
    if out.code != 0 || out.truncated {
        return None;
    }
    decode(&out.stdout, source)
}

#[test]
fn accepts_one_startup_marker_from_the_original_source() {
    let line = "BFG-BOOT=event-637000000000000000";
    assert!(decode(&format!("banner\r\n\u{feff}{line}\r\n"), "").is_some());
    assert!(decode(line, "event").is_some());
    assert!(decode(line, "wmi").is_none());
    assert!(decode(&format!("{line}\n{line}"), "").is_none());
    assert!(decode("BFG-BOOT=event-123", "").is_none());
    assert!(decode("BFG-BOOT=wmi-637000000000000000", "wmi").is_some());
}
