//! Календарное время отделено от планировщика и монотонных часов ожидания.
use super::{Catchup, Error, Rule};
use crate::interactive::copy;
use jiff::{Timestamp, tz::TimeZone};

fn field(text: &str, min: u8, max: u8) -> Result<u64, Error> {
    let bad = || Error::Invalid(copy("Invalid cron field", "неверное поле cron"));
    let num = |s: &str| {
        s.parse::<u8>()
            .ok()
            .filter(|n| (min..=max).contains(n))
            .ok_or_else(bad)
    };
    let mut bits = 0;
    for piece in text.split(',') {
        let (part, step) = if let Some((part, step)) = piece.split_once('/') {
            (
                part,
                step.parse::<u8>()
                    .ok()
                    .filter(|n| *n != 0)
                    .ok_or_else(bad)?,
            )
        } else {
            (piece, 1)
        };
        let (a, b) = if part == "*" {
            (min, max)
        } else if let Some((a, b)) = part.split_once('-') {
            (num(a)?, num(b)?)
        } else if step == 1 {
            (num(part)?, num(part)?)
        } else {
            return Err(bad());
        };
        if a > b {
            return Err(bad());
        }
        for v in (a..=b).step_by(step.into()) {
            bits |= 1u64 << v;
        }
    }
    Ok(bits)
}

fn cron(expr: &str, after: i64, tz: &TimeZone, backward: bool) -> Result<i64, Error> {
    let parts = expr.split_whitespace().collect::<Vec<_>>();
    let [min, hour, day, month, wd] = parts.as_slice() else {
        return Err(Error::Invalid(copy(
            "Cron requires five fields",
            "cron требует пять полей",
        )));
    };
    let (minutes, hours, days, months, week) = (
        field(min, 0, 59)?,
        field(hour, 0, 23)?,
        field(day, 1, 31)?,
        field(month, 1, 12)?,
        field(wd, 0, 7)?,
    );
    let week = week | ((week >> 7) & 1);
    let has = |bits: u64, n: i8| bits & (1u64 << n) != 0;
    let mut date = tz.to_datetime(Timestamp::from_second(after)?).date();
    for _ in 0..=366 * 8 {
        let dom = has(days, date.day());
        let dow = has(week, date.weekday().to_sunday_zero_offset());
        let matches = if day.starts_with('*') || wd.starts_with('*') {
            dom && dow
        } else {
            dom || dow
        };
        if matches && has(months, date.month()) {
            for i in 0..24 {
                let h = if backward { 23 - i } else { i };
                if !has(hours, h) {
                    continue;
                }
                for j in 0..60 {
                    let m = if backward { 59 - j } else { j };
                    if !has(minutes, m) {
                        continue;
                    }
                    let dt = date.at(h, m, 0, 0);
                    // Первое вхождение повторённой минуты. Пропущенная не переносится.
                    let t = tz.to_ambiguous_timestamp(dt).earlier()?;
                    if (if backward {
                        t.as_second() <= after
                    } else {
                        t.as_second() > after
                    }) && tz.to_datetime(t) == dt
                    {
                        return Ok(t.as_second());
                    }
                }
            }
        }
        date = if backward {
            date.yesterday()?
        } else {
            date.tomorrow()?
        };
    }
    Err(Error::Invalid(copy(
        "Impossible cron date",
        "невозможная календарная дата cron",
    )))
}

impl Rule {
    pub(super) fn next(&self, after: i64, tz: &TimeZone) -> Result<Option<i64>, Error> {
        let t = match self {
            Self::Change(change) => return Ok(change.next(after)),
            Self::Every(seconds) | Self::Monitor(seconds) if *seconds >= 60 => {
                after.checked_add(*seconds).ok_or(Error::Invalid(copy(
                    "Interval too long",
                    "слишком большой интервал",
                )))?
            }
            Self::Every(_) | Self::Monitor(_) => {
                return Err(Error::Invalid(copy(
                    "Minimum interval is 60 seconds",
                    "минимальный интервал 60 секунд",
                )));
            }
            Self::Cron(expr) => cron(expr, after, tz, false)?,
            Self::At(t) if *t > after => *t,
            Self::At(_) => return Ok(None),
        };
        Timestamp::from_second(t)?;
        Ok(Some(t))
    }
}

/// Вызывается только при first <= now. «all» отдаёт один слот, остальные остаются в БД.
pub(super) fn due(
    rule: &Rule,
    tz: &TimeZone,
    first: i64,
    now: i64,
    mode: Catchup,
) -> Result<(Option<i64>, Option<i64>), Error> {
    let selected = if mode == Catchup::All {
        first
    } else {
        match rule {
            Rule::Every(s) | Rule::Monitor(s) if *s >= 60 => now - (now - first) % s,
            Rule::Cron(expr) => cron(expr, now, tz, true)?,
            _ => first,
        }
    };
    let window = match mode {
        Catchup::All => i64::MAX,
        Catchup::Latest => 7 * 86400,
        Catchup::Skip => 59,
    };
    Ok((
        (now - selected <= window).then_some(selected),
        rule.next(selected, tz)?,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    fn at(s: &str) -> i64 {
        s.parse::<Timestamp>().unwrap().as_second()
    }
    fn cron(s: &str) -> Rule {
        Rule::Cron(s.into())
    }
    #[test]
    fn new_york_gap_skipped_and_fold_runs_once() {
        let tz = TimeZone::get("America/New_York").unwrap();
        let next = |rule: Rule, after: &str| rule.next(at(after), &tz).unwrap().unwrap();
        assert_eq!(
            next(cron("30 2 * * *"), "2026-03-07T07:30:00Z"),
            at("2026-03-09T06:30:00Z")
        );
        let autumn = cron("30 1 * * *");
        assert_eq!(
            next(autumn.clone(), "2026-11-01T04:30:00Z"),
            at("2026-11-01T05:30:00Z")
        );
        assert_eq!(
            next(autumn, "2026-11-01T05:30:00Z"),
            at("2026-11-02T06:30:00Z")
        );
    }
    #[test]
    fn validation_and_weekdays() {
        let utc = TimeZone::UTC;
        for raw in [
            "* * * *",
            "*/0 * * * *",
            "0 24 * * *",
            "0 0 31 2 *",
            "0 0 0 1 1",
            "* * * * 8",
            "5-3 1 * * *",
        ] {
            assert!(cron(raw).next(0, &utc).is_err(), "{raw}");
        }
        let after = at("2026-12-18T10:45:00Z");
        assert_eq!(
            cron("*/15 9,10 * * 1-5").next(after, &utc).unwrap(),
            Some(at("2026-12-21T09:00:00Z"))
        );
    }
    #[test]
    fn recovery_modes_and_phase() {
        let tz = TimeZone::UTC;
        let rule = Rule::Every(300);
        let choose = |m| due(&rule, &tz, 100, 1090, m).unwrap();
        assert_eq!(choose(Catchup::Latest), (Some(1000), Some(1300)));
        assert_eq!(choose(Catchup::All), (Some(100), Some(400)));
        assert_eq!(choose(Catchup::Skip), (None, Some(1300)));
        assert_eq!(
            due(&rule, &tz, 100, 1010, Catchup::Skip).unwrap(),
            (Some(1000), Some(1300))
        );
        assert_eq!(
            due(&Rule::At(100), &tz, 100, 800000, Catchup::Latest).unwrap(),
            (None, None)
        );
        assert_eq!(
            due(&Rule::At(100), &tz, 100, 800000, Catchup::All).unwrap(),
            (Some(100), None)
        );
    }
}
