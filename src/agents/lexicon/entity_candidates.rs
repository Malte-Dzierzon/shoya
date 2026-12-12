//! Title-led multi-word names (`Title + Name`) for the chapter pre-sync.
//!
//! Generic English addresses/titles only — no book-specific names here.
//! A bare trailing word (e.g. the `Justice` in `Miss Justice`) must never
//! reach the Orchestrator as an isolated candidate or glossary term; the
//! full `Title + Name` phrase is the one character entry.

/// Address/title bases recognised as the head of a `Title + Name` phrase.
/// Compared case-insensitively after stripping one trailing `.`.
const TITLE_BASES: &[&str] = &[
    "mr",
    "mrs",
    "ms",
    "miss",
    "madam",
    "sir",
    "lord",
    "lady",
    "duke",
    "count",
    "baron",
    "father",
    "pastor",
    "archbishop",
    "captain",
    "professor",
    "doctor",
    "dr",
];

/// True for a generic English address/title token (`Mr.`, `Miss`, `Lord`, …).
pub fn is_title_token(token: &str) -> bool {
    let base = trim_edge(token).trim_end_matches('.');
    if base.is_empty() {
        return false;
    }
    let lower = base.to_ascii_lowercase();
    TITLE_BASES.contains(&lower.as_str())
}

/// True for a lone ASCII word (the guard only judges those, never phrases).
pub fn is_single_english_word(term: &str) -> bool {
    let term = term.trim();
    term.chars().count() >= 2
        && !term.chars().any(|c| c.is_whitespace())
        && term.chars().all(|c| c.is_ascii_alphabetic())
}

/// Multi-word `Title + Name` phrases in reading order, e.g. `Miss Justice`
/// or `Mr. Hanged Man` (one title head plus 1–3 capitalized followers).
pub fn title_collocations(text: &str) -> Vec<String> {
    let spans = word_spans(text);
    let mut out: Vec<String> = Vec::new();
    let mut i = 0;
    while i < spans.len() {
        if is_title_token(spans[i]) {
            let mut followers: Vec<String> = Vec::new();
            let mut j = i + 1;
            while j < spans.len() && followers.len() < 3 && is_capitalized_word(spans[j]) {
                followers.push(display_name_token(spans[j]).to_string());
                j += 1;
            }
            if !followers.is_empty() {
                let mut phrase = trim_edge(spans[i]).to_string();
                for follower in &followers {
                    phrase.push(' ');
                    phrase.push_str(follower);
                }
                if !out.contains(&phrase) {
                    out.push(phrase);
                }
                i = j;
                continue;
            }
        }
        i += 1;
    }
    out
}

/// Drop lone-word candidates that occur (almost) exclusively right after a
/// title/address, so only the full `Title + Name` phrase is seeded.
pub fn suppress_bare_title_words(text: &str, candidates: &mut Vec<String>) {
    candidates.retain(|candidate| {
        if candidate.trim().contains(char::is_whitespace) {
            return true;
        }
        !is_mostly_title_bound(text, candidate)
    });
}

/// True when `word` appears in `text` only (or mostly) directly after a
/// title/address — the deterministic `upsert_glossary_term` guard condition.
pub fn is_mostly_title_bound(text: &str, word: &str) -> bool {
    let word = word.trim();
    if !is_single_english_word(word) || is_title_token(word) {
        return false;
    }
    let (total, bound) = title_bound_stats(text, word);
    total > 0 && bound * 2 >= total
}

/// Longest-match-first filter: sort `items` by key length (desc) and drop an
/// entry whose every occurrence in `haystack_lower` is already covered by a
/// longer kept entry. Entries with no exact occurrence are kept (they may
/// have matched through inflection tolerance upstream).
pub fn longest_match_filter<T>(
    items: Vec<T>,
    key: impl Fn(&T) -> &str,
    haystack_lower: &str,
) -> Vec<T> {
    let mut order: Vec<usize> = (0..items.len()).collect();
    order.sort_by(|&a, &b| {
        key(&items[b])
            .trim()
            .chars()
            .count()
            .cmp(&key(&items[a]).trim().chars().count())
    });
    let mut slots: Vec<Option<T>> = items.into_iter().map(Some).collect();
    let mut covered: Vec<(usize, usize)> = Vec::new();
    let mut out = Vec::with_capacity(slots.len());
    for idx in order {
        let Some(slot) = slots[idx].as_ref() else {
            continue;
        };
        let occ = occurrences(haystack_lower, key(slot));
        if occ.is_empty() {
            if let Some(item) = slots[idx].take() {
                out.push(item);
            }
        } else if occ.iter().all(|range| {
            covered
                .iter()
                .any(|keep| keep.0 <= range.0 && range.1 <= keep.1)
        }) {
            slots[idx].take();
        } else {
            covered.extend(occ);
            if let Some(item) = slots[idx].take() {
                out.push(item);
            }
        }
    }
    out
}

fn title_bound_stats(text: &str, word: &str) -> (usize, usize) {
    let want = word.to_ascii_lowercase();
    let spans = word_spans(text);
    let mut total = 0;
    let mut bound = 0;
    for (i, span) in spans.iter().enumerate() {
        if plain_word(span) != want {
            continue;
        }
        total += 1;
        if i > 0 && is_title_token(spans[i - 1]) {
            bound += 1;
        }
    }
    (total, bound)
}

fn occurrences(haystack_lower: &str, needle: &str) -> Vec<(usize, usize)> {
    let needle = needle.trim().to_lowercase();
    if needle.is_empty() {
        return Vec::new();
    }
    let mut out = Vec::new();
    let mut from = 0;
    while let Some(pos) = haystack_lower[from..].find(&needle) {
        let start = from + pos;
        let end = start + needle.len();
        out.push((start, end));
        from = end.max(from + 1);
    }
    out
}

/// Raw word spans (letters/digits plus `'`, `-`, `.` so `Mr.` stays whole).
fn word_spans(text: &str) -> Vec<&str> {
    let mut spans = Vec::new();
    let mut start: Option<usize> = None;
    for (i, ch) in text.char_indices() {
        if ch.is_alphanumeric() || matches!(ch, '\'' | '’' | '-' | '.') {
            if start.is_none() {
                start = Some(i);
            }
        } else if let Some(begin) = start.take() {
            spans.push(&text[begin..i]);
        }
    }
    if let Some(begin) = start {
        spans.push(&text[begin..]);
    }
    spans
}

/// Edge quotes/brackets/punctuation stripped from candidate tokens.
const TRIM_EDGE: &[char] = &[
    '"', '\u{2018}', '\u{2019}', '\u{201C}', '\u{201D}', '\u{00AB}', '\u{00BB}', '(', ')', '[',
    ']', '{', '}', '<', '>', ',', ';', ':', '!', '?', '…', '—', '–',
];

fn trim_edge(token: &str) -> &str {
    token.trim_matches(|c: char| c.is_whitespace() || TRIM_EDGE.contains(&c))
}

/// Display form of a name follower: edge quotes/brackets off, sentence-final
/// `.` stripped (titles keep theirs via [`trim_edge`] in the caller).
fn display_name_token(raw: &str) -> &str {
    trim_edge(raw).trim_matches('.')
}

fn is_capitalized_word(raw: &str) -> bool {
    if is_title_token(raw) {
        return false;
    }
    let token = display_name_token(raw);
    token.chars().count() >= 2
        && token
            .chars()
            .next()
            .is_some_and(|first| first.is_ascii_uppercase())
}

/// Lowercased comparison form of one token (genitive tail stripped).
fn plain_word(raw: &str) -> String {
    let lower = display_name_token(raw).to_ascii_lowercase();
    lower
        .strip_suffix("'s")
        .or_else(|| lower.strip_suffix("’s"))
        .unwrap_or(&lower)
        .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn miss_justice_is_one_phrase_and_bare_justice_is_suppressed() {
        let text = "Miss Justice entered the hall. Everyone bowed to Miss Justice.";
        let phrases = title_collocations(text);
        assert!(
            phrases.contains(&"Miss Justice".to_string()),
            "phrases: {phrases:?}"
        );
        let mut candidates = vec!["Miss".to_string(), "Justice".to_string()];
        suppress_bare_title_words(text, &mut candidates);
        assert!(
            !candidates.iter().any(|c| c == "Justice"),
            "bare Justice must go: {candidates:?}"
        );
    }

    #[test]
    fn mr_hanged_man_is_one_phrase() {
        let text = "Mr. Hanged Man tipped his hat to Mr. Hanged Man.";
        let phrases = title_collocations(text);
        assert!(
            phrases.contains(&"Mr. Hanged Man".to_string()),
            "phrases: {phrases:?}"
        );
        let mut candidates = vec!["Hanged".to_string(), "Man".to_string()];
        suppress_bare_title_words(text, &mut candidates);
        assert!(
            !candidates.iter().any(|c| c == "Hanged"),
            "bare Hanged must go: {candidates:?}"
        );
    }

    #[test]
    fn standalone_everyday_word_is_not_title_bound() {
        assert!(!is_mostly_title_bound(
            "Justice is a virtue. Justice matters to all.",
            "Justice"
        ));
        assert!(is_mostly_title_bound(
            "Miss Justice smiled. Miss Justice left.",
            "Justice"
        ));
    }

    #[test]
    fn longest_match_drops_covered_justice() {
        let chunk = "miss justice entered the hall.";
        let kept = longest_match_filter(
            vec!["Justice".to_string(), "Miss Justice".to_string()],
            |s| s,
            chunk,
        );
        assert_eq!(kept, vec!["Miss Justice".to_string()]);
    }

    #[test]
    fn longest_match_keeps_standalone_justice_elsewhere() {
        let chunk = "miss justice nodded. justice is a virtue.";
        let kept = longest_match_filter(
            vec!["Justice".to_string(), "Miss Justice".to_string()],
            |s| s,
            chunk,
        );
        assert!(kept.contains(&"Miss Justice".to_string()));
        assert!(kept.contains(&"Justice".to_string()));
    }
    #[test]
    fn mr_fool_is_one_phrase_and_bare_fool_is_suppressed() {
        let text = "Mr. Fool tipped his hat. Everyone stared at Mr. Fool.";
        let phrases = title_collocations(text);
        assert!(
            phrases.contains(&"Mr. Fool".to_string()),
            "phrases: {phrases:?}"
        );
        let mut candidates = vec!["Fool".to_string(), "Mr. Fool".to_string()];
        suppress_bare_title_words(text, &mut candidates);
        assert!(
            !candidates.iter().any(|c| c == "Fool"),
            "bare Fool must go: {candidates:?}"
        );
        assert!(is_mostly_title_bound(text, "Fool"));
    }

    #[test]
    fn longest_match_emits_longest_first_for_top_k() {
        let chunk = "mr. fool met miss justice in the hall.";
        let kept = longest_match_filter(
            vec![
                "Fool".to_string(),
                "Mr. Fool".to_string(),
                "Miss Justice".to_string(),
            ],
            |s| s,
            chunk,
        );
        assert_eq!(kept.first().map(String::as_str), Some("Miss Justice"));
        assert!(kept.contains(&"Mr. Fool".to_string()));
        assert!(!kept.iter().any(|c| c == "Fool"));
    }
}
