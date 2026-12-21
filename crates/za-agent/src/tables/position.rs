//! Optional hint for a single explicit line number in a question. This is
//! deliberately a small grammar. On ambiguity leave retrieval to read_table.

fn number(word: &str) -> Option<usize> {
    // Decimal positions and ordinal suffixes (e.g. 21st, 7-я).
    if word.as_bytes().first()?.is_ascii_digit() {
        let (digits, suffix) = word.split_at(word.bytes().take_while(u8::is_ascii_digit).count());
        let n = digits.parse::<usize>().ok()?;
        let ordinal = match (n % 100, n % 10) {
            (11..=13, _) => "th",
            (_, 1) => "st",
            (_, 2) => "nd",
            (_, 3) => "rd",
            _ => "th",
        };
        return (suffix.is_empty() || suffix == ordinal).then_some(n);
    }
    const SMALL: &[&str] = &[
        "zero zeroth ноль нулев",
        "one first один одна перв",
        "two second два две втор",
        "three third три треть трет",
        "four fourth четыре четверт",
        "five fifth пять пят",
        "six sixth шесть шест",
        "seven seventh семь седьм",
        "eight eighth восемь восьм",
        "nine ninth девять девят",
        "ten tenth десять десят",
        "eleven eleventh одиннадцать одиннадцат",
        "twelve twelfth двенадцать двенадцат",
        "thirteen thirteenth тринадцать тринадцат",
        "fourteen fourteenth четырнадцать четырнадцат",
        "fifteen fifteenth пятнадцать пятнадцат",
        "sixteen sixteenth шестнадцать шестнадцат",
        "seventeen seventeenth семнадцать семнадцат",
        "eighteen eighteenth восемнадцать восемнадцат",
        "nineteen nineteenth девятнадцать девятнадцат",
    ];
    const TENS: &[&str] = &[
        "twenty twentieth двадцать двадцат",
        "thirty thirtieth тридцать тридцат",
        "forty fortieth сорок сороков",
        "fifty fiftieth пятьдесят пятидесят",
        "sixty sixtieth шестьдесят шестидесят",
        "seventy seventieth семьдесят семидесят",
        "eighty eightieth восемьдесят восьмидесят",
        "ninety ninetieth девяносто девяност",
    ];
    const HUNDREDS: &[&str] = &[
        "hundred hundredth сто сот",
        "двести двухсот",
        "триста трехсот",
        "четыреста четырехсот",
        "пятьсот пятисот",
        "шестьсот шестисот",
        "семьсот семисот",
        "восемьсот восьмисот",
        "девятьсот девятисот",
    ];
    let stem = ["ая", "яя", "ой", "ей", "ую", "юю", "ья", "ью"]
        .into_iter()
        .find_map(|ending| word.strip_suffix(ending))
        .unwrap_or(word);
    let lookup = |names: &[&str]| names.iter().position(|v| v.split(' ').any(|s| s == stem));
    lookup(SMALL)
        .or_else(|| lookup(TENS).map(|i| (i + 2) * 10))
        .or_else(|| lookup(HUNDREDS).map(|i| (i + 1) * 100))
}

fn compose(words: &[&str]) -> Option<usize> {
    let (hundreds, rest) = match words {
        [digit, "hundred" | "hundredth", rest @ ..] if matches!(number(digit), Some(1..=9)) => {
            (100 * number(digit)?, rest)
        }
        [hundred, rest @ ..]
            if matches!(number(hundred), Some(100..=900)) && number(hundred)? % 100 == 0 =>
        {
            (number(hundred)?, rest)
        }
        _ => (0, words),
    };
    let rest = match rest {
        ["and", r @ ..] if hundreds > 0 && !r.is_empty() => r,
        _ => rest,
    };
    let units = match rest {
        [] => 0,
        [n] => number(n)?,
        [t, u]
            if matches!(number(t), Some(20..=90))
                && number(t)? % 10 == 0
                && matches!(number(u), Some(1..=9)) =>
        {
            number(t)? + number(u)?
        }
        _ => return None,
    };
    (hundreds == 0 || units < 100).then(|| hundreds + units)
}

// A final restriction on what to print can repeat the noun. Require an
// explicit reference to the same kind of line and no trailing selector.
fn repeats_reference(first: &str, rest: &[&str]) -> bool {
    match rest {
        [.., "only" | "just", "this" | "that", noun]
        | [.., "only" | "just", "the", "same", noun] => {
            matches!(first, "line" | "row") && *noun == first
        }
        [.., "только" | "лишь", "эту" | "ту", "строку"]
        | [.., "только" | "лишь", "эту" | "ту", "же", "строку"]
        | [.., "только" | "лишь", "эта" | "та", "строка"] => {
            first.starts_with("строк")
        }
        _ => false,
    }
}

/// Up to five explicitly numbered consecutive lines. A conjunction does not
/// imply permission to fill gaps. Positions are zero-based, end exclusive.
pub(super) fn window(question: &str) -> Option<(usize, usize)> {
    if question.len() > 2048 {
        return None;
    }
    let lower = question.to_lowercase();
    let (a, b) = lower.split_at(lower.find(|c: char| c.is_ascii_digit())?);
    let mut prefix = a.split_whitespace().rev();
    let mut noun = prefix.next()?;
    if matches!(noun, "from" | "с") {
        noun = prefix.next()?;
    }
    if !matches!(
        noun,
        "lines" | "rows" | "строки" | "строк" | "строках" | "строкам"
    ) || !a.ends_with(char::is_whitespace)
    {
        return None;
    }
    let digits = |s: &str| s.bytes().take_while(u8::is_ascii_digit).count();
    let (first, tail) = b.split_at(digits(b));
    let first = first.parse::<usize>().ok()?;
    let (join, tail) = tail.split_at(tail.find(|c: char| c.is_ascii_digit())?);
    let (last, rest) = tail.split_at(digits(tail));
    let last = last.parse::<usize>().ok()?;
    let span = last.checked_sub(first)?;
    if first == 0
        || !(1..=4).contains(&span)
        || rest.starts_with(char::is_alphanumeric)
        || rest.contains(|c: char| c.is_numeric())
        || lower.split(|c: char| !c.is_alphanumeric()).any(|s| {
            matches!(
                s,
                "end" | "bottom" | "last" | "конца" | "снизу" | "последние"
            )
        })
    {
        return None;
    }
    let spaced = join.starts_with(char::is_whitespace) && join.ends_with(char::is_whitespace);
    let contiguous = match join.trim() {
        "-" | "–" | "—" => true,
        "to" | "through" | "по" => spaced,
        "and" | "и" => spaced && span == 1,
        _ => false,
    };
    contiguous.then_some((first - 1, last))
}

/// Ok(None) leaves ordinary label and identifier matching enabled. Err(())
/// disables the hint entirely, including any numeric label in a range.
pub(super) fn requested(question: &str) -> Result<Option<usize>, ()> {
    if question.len() > 2048 {
        return Err(());
    }
    let lower = question.to_lowercase().replace('ё', "е");
    let words: Vec<_> = lower
        .split(|c: char| !c.is_alphanumeric())
        .filter(|s| !s.is_empty())
        .take(129)
        .collect();
    if words.len() > 128 {
        return Err(());
    }
    let mut nouns = words.iter().enumerate().filter(|(_, s)| {
        matches!(
            **s,
            "line" | "row" | "строка" | "строке" | "строки" | "строку" | "строкой"
        )
    });
    let Some((noun, _)) = nouns.next() else {
        return Ok(None);
    };
    if nouns.next().is_some_and(|(other, _)| {
        other + 1 != words.len() || !repeats_reference(words[noun], &words[noun + 1..])
    }) || words.iter().any(|w| {
        matches!(
            *w,
            "last"
                | "bottom"
                | "end"
                | "конца"
                | "снизу"
                | "тысяча"
                | "тысячи"
                | "thousand"
                | "million"
        )
    }) || lower.contains(['–', '—'])
        || lower.contains(" -")
    {
        return Err(());
    }
    let mut numbers = words
        .iter()
        .enumerate()
        .filter_map(|(i, w)| number(w).map(|_| i));
    let Some(start) = numbers.next() else {
        return Ok(None);
    };
    let end = numbers.next_back().unwrap_or(start) + 1;
    let adjacent = end == noun
        || (end + 1 == noun && matches!(words[end], "я" | "й" | "ю"))
        || start == noun + 1
        || (start == noun + 2 && matches!(words[noun + 1], "number" | "номер"));
    if !adjacent {
        return Ok(None);
    }
    // “Give me one line” and “покажи три строки” are quantities. A
    // position before a noun needs an ordinal ending or an ordinal word.
    if end == noun {
        let last = words[end - 1];
        if !matches!(last, "first" | "second" | "third")
            && !["th", "ая", "яя", "ья", "ой", "ей", "ую", "юю", "ью"]
                .iter()
                .any(|ending| last.ends_with(ending))
            && !(last.as_bytes()[0].is_ascii_digit()
                && ["st", "nd", "rd"]
                    .iter()
                    .any(|ending| last.ends_with(ending)))
        {
            return Err(());
        }
    }
    if end > start + 1 && words.iter().any(|s| s.bytes().any(|b| b.is_ascii_digit())) {
        return Err(());
    }
    compose(&words[start..end])
        .and_then(|n| n.checked_sub(1))
        .map(Some)
        .ok_or(())
}
