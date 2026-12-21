//! CAP-005. Сопоставляем только цитаты одинаковой формы с разных страниц.
//! Условия и смысл высказываний из названий полей не выводим.
use jiff::civil::Date;
use regex::Regex;
use std::collections::BTreeMap;
use std::sync::LazyLock;

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Kind {
    Number,
    Calendar,
    Flag,
    Version,
}

impl Kind {
    fn description(self) -> &'static str {
        match self {
            Self::Number => "разные числа",
            Self::Calendar => "разные даты",
            Self::Flag => "противоположные значения",
            Self::Version => "разные версии",
        }
    }
}

#[derive(PartialEq, Eq, PartialOrd, Ord)]
struct Subject {
    kind: Kind,
    left: String,
    right: String,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Value {
    Plain(i128),
    Switch { on: bool, negated: bool },
}

impl Value {
    fn agrees(self, other: Self) -> Option<bool> {
        match (self, other) {
            (Self::Plain(a), Self::Plain(b)) => Some(a == b),
            (Self::Switch { on: a, negated: x }, Self::Switch { on: b, negated: y }) => {
                // «Не отключён» сопоставимо с «отключён», но не с «включён».
                (a == b || (!x && !y)).then_some(self == other)
            }
            _ => None,
        }
    }
}

struct Statement {
    value: Value,
    line: usize,
}

#[derive(Default)]
pub(super) struct Facts(BTreeMap<Subject, BTreeMap<String, Option<Statement>>>);

fn parse(quote: &str) -> Option<(Subject, Value)> {
    let (kind, (left, right), value) = if let Some((label, version)) = version(quote) {
        (Kind::Version, label, Value::Plain(version))
    } else if let Some((label, date)) = calendar(quote) {
        (Kind::Calendar, label, Value::Plain(date))
    } else if let Some((label, flag)) = flag(quote) {
        (Kind::Flag, label, flag)
    } else if let Some((label, positive)) = predicate(quote) {
        (Kind::Flag, label, positive)
    } else if let Some((label, amount)) = measure(quote) {
        (Kind::Number, label, Value::Plain(amount))
    } else {
        return None;
    };
    let subject = Subject {
        kind,
        left: left.into(),
        right: right.into(),
    };
    Some((subject, value))
}

pub(super) fn compare(claim: &str, quote: &str) -> Option<bool> {
    let (a, x) = parse(claim)?;
    let (b, y) = parse(quote)?;
    if a != b {
        return None;
    }
    x.agrees(y)
}

impl Facts {
    pub(super) fn record(&mut self, quote: &str, url: &str, line: usize) {
        let Some((subject, value)) = parse(quote) else {
            return;
        };
        // Если на странице несколько значений, выбор зависит от контекста.
        self.0
            .entry(subject)
            .or_default()
            .entry(url.to_owned())
            .and_modify(|prior| {
                if prior.as_ref().is_some_and(|p| p.value != value) {
                    *prior = None;
                }
            })
            .or_insert(Some(Statement { value, line }));
    }

    pub(super) fn differences(&self) -> Vec<(usize, usize, &'static str)> {
        let mut rows = Vec::new();
        for (subject, sources) in &self.0 {
            let mut quoted: Vec<_> = sources.values().flatten().collect();
            quoted.sort_unstable_by_key(|s| s.line);
            // Сравниваем с первой строкой каждой сопоставимой группы. Так
            // отрицание в первой строке не скроет конфликт следующих двух.
            let mut anchors: Vec<&Statement> = Vec::new();
            for other in quoted {
                let mut covered = false;
                for first in &anchors {
                    if let Some(same) = first.value.agrees(other.value) {
                        covered |= same || matches!(other.value, Value::Plain(_));
                        if !same {
                            rows.push((first.line, other.line, subject.kind.description()));
                        }
                    }
                }
                if !covered {
                    anchors.push(other);
                }
            }
        }
        rows.sort_unstable();
        rows
    }
}

// Только явно подписанные версии с тремя компонентами. Суффиксы,
// сборки и сокращённые записи не сравниваем.
fn version(text: &str) -> Option<((&str, &str), i128)> {
    let (label, raw) = text.strip_suffix('.').unwrap_or(text).rsplit_once(' ')?;
    if !matches!(
        label
            .trim_end_matches(':')
            .split_whitespace()
            .next_back()?
            .to_lowercase()
            .as_str(),
        "version" | "версия"
    ) {
        return None;
    }
    let mut parts = raw.strip_prefix('v').unwrap_or(raw).split('.');
    let mut encoded = 0i128;
    for _ in 0..3 {
        let part = parts.next()?;
        if (part.len() > 1 && part.starts_with('0')) || !part.bytes().all(|c| c.is_ascii_digit()) {
            return None;
        }
        encoded = (encoded << 32) + i128::from(part.parse::<u32>().ok()?);
    }
    parts.next().is_none().then_some(((label, ""), encoded))
}

// 03/04/2026 может обозначать и 3 апреля, и 4 марта. Время, периоды,
// неверные календарные даты и числа без названия поля пропускаем.
fn calendar(text: &str) -> Option<((&str, &str), i128)> {
    static DATE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(concat!(
            r"^([^0-9]* )(?:([0-9]{4}-[0-9]{2}-[0-9]{2}|[0-9]{2}\.[0-9]{2}\.[0-9]{4})",
            r"|([0-9]{1,2}) ([а-я]+) ([0-9]{4})(?: г| года)?)\.?$"
        ))
        .unwrap()
    });
    let groups = DATE.captures(text)?;
    let field = groups.get(1)?.as_str().trim_end();
    let left = field
        .strip_suffix(':')
        .or_else(|| field.strip_suffix(" —"))
        .unwrap_or(field);
    if !left.chars().any(char::is_alphabetic) || left.chars().any(char::is_numeric) {
        return None;
    }
    let (year, month, day) = if let Some(raw) = groups.get(2) {
        let raw = raw.as_str();
        if raw.contains('-') {
            (&raw[..4], raw[5..7].parse().ok()?, &raw[8..])
        } else {
            (&raw[6..], raw[3..5].parse().ok()?, &raw[..2])
        }
    } else {
        const MONTHS: [&str; 12] = [
            "января",
            "февраля",
            "марта",
            "апреля",
            "мая",
            "июня",
            "июля",
            "августа",
            "сентября",
            "октября",
            "ноября",
            "декабря",
        ];
        let month = MONTHS.iter().position(|m| *m == &groups[4])? + 1;
        (&groups[5], i8::try_from(month).ok()?, &groups[3])
    };
    let date = Date::new(year.parse().ok()?, month, day.parse().ok()?).ok()?;
    if date.year() <= 0 {
        return None;
    }
    let stamp =
        i128::from(date.year()) * 10000 + i128::from(date.month()) * 100 + i128::from(date.day());
    Some(((left, ""), stamp))
}

// Разрешение, доступность и включение независимы. У каждой пары свой ключ.
// Не меняем регистр или написание самого названия.
fn switch(word: &str, negated: bool) -> Option<(&'static str, Value)> {
    let (key, on) = match word {
        "available" => ("available", true),
        "unavailable" => ("available", false),
        "allowed" | "permitted" => ("allowed", true),
        "forbidden" | "prohibited" => ("allowed", false),
        "доступен" | "доступна" | "доступно" => ("доступно", true),
        "недоступен" | "недоступна" | "недоступно" => {
            ("доступно", false)
        }
        "разрешён" | "разрешен" | "разрешена" | "разрешено" => {
            ("разрешено", true)
        }
        "запрещён" | "запрещен" | "запрещена" | "запрещено" => {
            ("разрешено", false)
        }
        "enabled" => ("enabled", true),
        "disabled" => ("enabled", false),
        "включён" | "включен" | "включена" | "включено" => {
            ("включено", true)
        }
        "отключён" | "отключен" | "отключена" | "отключено" | "выключён" | "выключен"
        | "выключена" | "выключено" => ("включено", false),
        _ => return None,
    };
    Some((key, Value::Switch { on, negated }))
}

// Для остальных сказуемых сверяем добавление или снятие явного отрицания.
// Например, «не запрещено» не эквивалентно «разрешено».
fn predicate(text: &str) -> Option<((&str, &str), Value)> {
    let (raw, verb) = text.strip_suffix('.').unwrap_or(text).rsplit_once(' ')?;
    if switch(verb, false).is_none()
        && !matches!(
            verb,
            "supported" | "required" | "поддерживается" | "требуется"
        )
    {
        return None;
    }
    let (prefix, subject) = if verb.is_ascii() {
        let prefix = raw.strip_suffix(" not").unwrap_or(raw);
        let subject = prefix
            .strip_suffix(" is")
            .or_else(|| prefix.strip_suffix(" are"))?;
        (prefix, subject)
    } else {
        let prefix = raw.strip_suffix(" не").unwrap_or(raw);
        (prefix, prefix)
    };
    if subject.len() > 96
        || subject.split(' ').count() > 4
        || !subject.chars().any(char::is_alphabetic)
        || subject.split(' ').any(|w| {
            w.is_empty()
                || matches!(
                    w.to_lowercase().as_str(),
                    "не" | "нет" | "ни" | "если" | "not" | "no" | "if"
                )
                || !w.chars().all(|c| c.is_alphanumeric() || c == '-')
        })
    {
        return None;
    }
    if let Some((key, value)) = switch(verb, prefix != raw) {
        return Some(((subject, key), value));
    }
    Some(((prefix, verb), Value::Plain(i128::from(prefix == raw))))
}

fn flag(text: &str) -> Option<((&str, &str), Value)> {
    let (label, value) = text.strip_suffix('.').unwrap_or(text).split_once(": ")?;
    if !label.chars().any(char::is_alphabetic) || label.contains(':') {
        return None;
    }
    let value = value.to_lowercase();
    if let Some((key, state)) = switch(&value, false) {
        return Some(((label, key), state));
    }
    let (pair, positive) = match value.as_str() {
        "да" => ("да", true),
        "нет" => ("да", false),
        "yes" => ("yes", true),
        "no" => ("yes", false),
        "true" => ("true", true),
        "false" => ("true", false),
        _ => return None,
    };
    Some(((label, pair), Value::Plain(i128::from(positive))))
}

/// Переводим только явно подписанное поле с одной единицей в конце.
/// «В день», диапазоны и условия остаются частью исходного текста.
/// У МБ/ГБ нет однозначного основания, поэтому их не пересчитываем.
fn measure(text: &str) -> Option<((&str, &str), i128)> {
    let raw @ ((left, right), amount) = quantity(text)?;
    let suffix = right.trim_start();
    let unit = suffix.strip_suffix('.').unwrap_or(suffix);
    let (base, scale) = match unit {
        "мс" | "ms" => ("ms", 1),
        "с" | "s" => ("ms", 1000),
        "мм" => ("мм", 1),
        "м" => ("мм", 1000),
        "км" => ("мм", 1_000_000),
        "г" | "g" => ("g", 1),
        "кг" | "kg" => ("g", 1000),
        "%" => ("%", 1),
        _ => return Some(raw),
    };
    let field = left.trim_end();
    let label = [":", " —", " is", " составляет"]
        .into_iter()
        .find_map(|ending| field.strip_suffix(ending))
        .unwrap_or(field);
    if !label.chars().any(char::is_alphabetic) {
        return Some(raw);
    }
    Some(((label, base), amount.checked_mul(scale)?))
}

/// Сравниваем в сотых без округления. Для дробей и знака требуем явную
/// единицу. Три цифры после разделителя могут обозначать тысячи.
pub(super) fn quantity(quote: &str) -> Option<((&str, &str), i128)> {
    let start = quote.find(|c: char| c.is_ascii_digit())?;
    let (prefix, rest) = quote.split_at(start);
    let left = prefix.strip_suffix(['-', '−', '+']).unwrap_or(prefix);
    let split = |c: char| !c.is_ascii_digit();
    let (digits, tail) = rest.split_at(rest.find(split).unwrap_or(rest.len()));
    let mut right = tail;
    let mut amount = i128::from(digits.parse::<u64>().ok()?) * 100;
    if let Some(after) = tail.strip_prefix([',', '.'])
        && after.starts_with(|c: char| c.is_ascii_digit())
    {
        let (fraction, suffix) = after.split_at(after.find(split).unwrap_or(after.len()));
        amount += match fraction.len() {
            1 => fraction.parse::<i128>().ok()? * 10,
            2 => fraction.parse::<i128>().ok()?,
            _ => return None,
        };
        right = suffix;
    }
    if prefix.ends_with(['-', '−']) {
        amount = -amount;
    }
    if right.len() != tail.len() || prefix.len() != left.len() {
        let unit = right
            .split_whitespace()
            .next()?
            .trim_end_matches(['.', ',', ';']);
        if !matches!(
            unit,
            "%" | "‰"
                | "°C"
                | "°F"
                | "руб"
                | "рубля"
                | "рублей"
                | "₽"
                | "USD"
                | "EUR"
                | "кг"
                | "г"
                | "kg"
                | "g"
                | "км"
                | "м"
                | "мм"
                | "ч"
                | "с"
                | "мс"
                | "ms"
                | "s"
                | "МБ"
                | "ГБ"
                | "MB"
                | "GB"
        ) {
            return None;
        }
    }
    if !(left.is_empty() || left.ends_with(' '))
        || !(right.is_empty() || right.starts_with([' ', '%', '‰', '°']) || right == ".")
        || right.contains(char::is_numeric)
        || left.contains(char::is_numeric)
        || !left.chars().chain(right.chars()).any(char::is_alphabetic)
    {
        return None;
    }
    Some(((left, right), amount))
}
