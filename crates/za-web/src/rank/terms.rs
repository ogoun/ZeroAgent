//! Local scoring shared by metasearch and passage selection. No query expansion
//! leaves the process. A stem groups related forms but never replaces the text.

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::LazyLock;

use rust_stemmers::{Algorithm, Stemmer};
use za_core::text::STOP_WORDS;

static RUSSIAN: LazyLock<Stemmer> = LazyLock::new(|| Stemmer::create(Algorithm::Russian));

// Preserve dotted version numbers, C++ and C#. Split names such as docs.rs.
// Keep short technical terms (Go, IP, ИИ) and numeric version components.
fn tokens(mut text: &str) -> impl Iterator<Item = &str> {
    std::iter::from_fn(move || {
        let start = text.find(char::is_alphanumeric)?;
        text = &text[start..];
        let mut end = text.len();
        for (i, ch) in text.char_indices() {
            if ch.is_alphanumeric() {
                continue;
            }
            if ch == '.'
                && text.as_bytes()[i - 1].is_ascii_digit()
                && text.as_bytes().get(i + 1).is_some_and(u8::is_ascii_digit)
            {
                continue;
            }
            end = i;
            if text[..i].eq_ignore_ascii_case("c") {
                if text[i..].starts_with("++") {
                    end += 2;
                } else if ch == '#' {
                    end += 1;
                }
            }
            break;
        }
        let (token, rest) = text.split_at(end);
        text = rest;
        Some(token)
    })
}

fn useful(word: &str) -> bool {
    (word.chars().nth(1).is_some() || word.as_bytes()[0].is_ascii_digit())
        && !STOP_WORDS.contains(&word)
        && !matches!(
            word,
            "как"
                | "что"
                | "это"
                | "для"
                | "или"
                | "где"
                | "при"
                | "чем"
                | "какие"
                | "какой"
                | "какая"
                | "такое"
                | "когда"
                | "чтобы"
                | "на"
                | "об"
                | "от"
                | "из"
                | "по"
                | "во"
                | "со"
                | "за"
                | "то"
                | "ли"
                | "of"
                | "in"
                | "on"
                | "to"
                | "is"
                | "an"
                | "at"
                | "by"
                | "as"
                | "or"
        )
}

fn key(word: &str) -> Cow<'_, str> {
    // Limit expensive analysis to plausible Russian words. Mixed identifiers,
    // numbers and versions must match literally. Four Cyrillic letters = 8 bytes.
    if !(8..=96).contains(&word.len()) || !word.chars().all(|c| ('а'..='я').contains(&c)) {
        return Cow::Borrowed(word);
    }
    // Snowball keeps the final е in галерея, but removes it in галерее/галереи.
    let stem = if let Some(base) = word.strip_suffix("ея") {
        Cow::Borrowed(base)
    } else {
        RUSSIAN.stem(word)
    };
    if stem.len() < 8 {
        Cow::Borrowed(word)
    } else {
        stem
    }
}

fn fold(word: &str) -> Cow<'_, str> {
    if word.contains('ё') && word.chars().all(|c| matches!(c, 'а'..='я' | 'ё')) {
        Cow::Owned(word.replace('ё', "е"))
    } else {
        Cow::Borrowed(word)
    }
}

pub(crate) fn index_keys(text: &str) -> impl Iterator<Item = String> + '_ {
    let mut seen = BTreeSet::new();
    tokens(text)
        .filter(|word| word.len() <= 96)
        .map(str::to_lowercase)
        .filter(|s| useful(s))
        .map(|s| key(&fold(&s)).into_owned())
        .filter(move |s| seen.insert(s.clone()))
}

#[derive(Default)]
struct Term {
    exact: BTreeSet<String>,
    folded: BTreeSet<String>,
    documents: usize,
}

impl Term {
    fn weight(&self, word: &str, folded: &str) -> usize {
        if self.exact.contains(word) {
            4
        } else if self.folded.contains(folded) {
            3
        } else {
            2
        }
    }
}

/// A specialist feed can return papers about an unrelated subject on a single
/// generic word. For mixed Russian/Latin queries require evidence for at least
/// one Latin term too. Explicit dotted versions must match a whole token.
pub(crate) fn specialist_matches(query: &str) -> impl Fn(&str, usize) -> bool {
    let terms = tokens(query)
        .map(str::to_lowercase)
        .filter(|s| useful(s))
        .collect::<Vec<_>>();
    let mixed = query.contains(|c| matches!(c, 'А'..='я' | 'ё' | 'Ё'));
    let mut names = BTreeSet::new();
    let mut versions = BTreeSet::new();
    let empty = terms.is_empty();
    for word in terms {
        if word.contains('.') {
            versions.insert(word);
        } else if mixed && word.bytes().any(|b| b.is_ascii_alphabetic()) {
            names.insert(word);
        }
    }
    move |text, score| {
        if score == 0 {
            return empty;
        }
        let mut name = names.is_empty();
        let mut version = versions.is_empty();
        if name && version {
            return true;
        }
        for token in tokens(text) {
            let word = token.to_lowercase();
            name |= names.contains(&word);
            version |= versions.contains(&word);
            if name && version {
                return true;
            }
        }
        false
    }
}

/// One vote per query concept per document, using its best match. Frequency
/// is local to this candidate set. Distance counts intervening stop words too.
pub(crate) fn term_scores<'a>(query: &str, texts: impl Iterator<Item = &'a str>) -> Vec<usize> {
    let mut ids = BTreeMap::new();
    let mut terms = Vec::<Term>::new();
    for word in tokens(query).map(str::to_lowercase).filter(|s| useful(s)) {
        let folded = fold(&word);
        let id = *ids.entry(key(&folded).into_owned()).or_insert_with(|| {
            terms.push(Term::default());
            terms.len() - 1
        });
        terms[id].folded.insert(folded.into_owned());
        terms[id].exact.insert(word);
    }
    if terms.is_empty() {
        return vec![0; texts.count()];
    }
    let russian = ids
        .keys()
        .any(|k| k.starts_with(|c| ('а'..='я').contains(&c)));
    let mut matches = Vec::new();
    for text in texts {
        let mut seen = BTreeMap::<usize, usize>::new();
        let mut last = None;
        let mut bonus = 0;
        for (pos, token) in tokens(text).enumerate() {
            let word = token.to_lowercase();
            let folded = fold(&word);
            let stem = if russian {
                key(&folded)
            } else {
                Cow::Borrowed(&*folded)
            };
            let Some(&id) = ids.get(stem.as_ref()) else {
                continue;
            };
            let weight = terms[id].weight(&word, &folded);
            let best = seen.entry(id).or_insert_with(|| {
                terms[id].documents += 1;
                0
            });
            *best = (*best).max(weight);
            if let Some((prev, index)) = last
                && prev != id
            {
                bonus = bonus.max(8usize.saturating_sub(pos - index));
            }
            last = Some((id, pos));
        }
        matches.push((seen, bonus));
    }
    let n = matches.len();
    matches
        .into_iter()
        .map(|(seen, bonus)| {
            bonus
                + seen
                    .into_iter()
                    .map(|(id, weight)| {
                        let ratio = (n + 1) as f64 / (terms[id].documents + 1) as f64;
                        (16 + (8.0 * ratio.log2()).round() as usize) * weight / 4
                    })
                    .sum::<usize>()
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn russian_forms_are_secondary_to_exact_spelling() {
        let scores = term_scores(
            "отчёт",
            ["отчёт", "ОТЧЕТ", "отчёты", "отчитываться"].into_iter(),
        );
        assert!(
            scores[0] > scores[1] && scores[1] > scores[2] && scores[2] > 0,
            "{scores:?}"
        );
        assert_eq!(scores[3], 0);
        for (q, form) in [
            ("галерея", "галерее"),
            ("галерея", "галереи"),
            ("сервер", "серверами"),
            ("обновление", "обновлений"),
            ("поисковый", "поискового"),
            ("библиотека", "библиотекой"),
        ] {
            let scores = term_scores(q, [form, q].into_iter());
            assert!(
                scores[0] > 0 && scores[1] > scores[0],
                "{q} / {form}: {scores:?}"
            );
        }
    }

    #[test]
    fn no_prefix_or_numeric_fuzziness() {
        for (q, wrong) in [
            ("план", "планета"),
            ("плата", "платформа"),
            ("Go", "Google"),
            ("узел2", "узел3"),
            ("C++", "C#"),
            ("v1.2.0", "v1.2.1"),
            ("ИИ", "России"),
            ("16", "16.2"),
            ("1.2", "1.20"),
        ] {
            let scores = term_scores(q, [q, wrong].into_iter());
            assert!(scores[0] > 0 && scores[1] == 0, "{q} / {wrong}: {scores:?}");
        }
    }

    #[test]
    fn repeated_forms_do_not_multiply_votes() {
        let scores = term_scores(
            "сервер серверов",
            ["сервер", "сервер серверов сервера"].into_iter(),
        );
        assert_eq!(scores[0], scores[1]);
    }
}
