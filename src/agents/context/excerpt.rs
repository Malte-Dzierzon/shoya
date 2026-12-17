//! Stratified source excerpt shared by every prescan path (C2).
//!
//! Head-only sampling blinded the bible map, both pre-sync paths and the
//! prepass to names/terms first appearing mid/late chapter. This helper
//! keeps a head anchor, a tail anchor and windows around dense
//! proper-noun-candidate clusters (capitalized Latin words and katakana
//! runs), filling any remaining budget with evenly spread middle chunks,
//! in source order. Deterministic, no randomness. Inputs at or under the
//! budget pass through byte-identical.

/// Separator inserted where the excerpt skips source text.
const SEPARATOR: &str = "\n…\n";
/// Width of one middle window (chars) around a hit cluster.
const WINDOW_CHARS: usize = 240;
/// Smallest middle window worth emitting.
const MIN_WINDOW_CHARS: usize = 40;

/// A sampled excerpt: at most the requested number of chars.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StratifiedExcerpt {
    pub text: String,
    /// True when the source was longer than the budget and sampling ran.
    pub truncated: bool,
    /// Char count of the full source.
    pub total_chars: usize,
}

impl StratifiedExcerpt {
    /// Prompt suffix naming what was sampled (empty when nothing was cut).
    pub fn prompt_note(&self) -> String {
        if self.truncated {
            format!(
                " (source truncated to stratified excerpt: head, tail and \
                 name-cluster windows; {} of {} chars sampled)",
                self.text.chars().count(),
                self.total_chars
            )
        } else {
            String::new()
        }
    }
}

/// Candidate-hit positions (char indices): starts of capitalized Latin
/// words of length ≥ 2 and katakana runs of length ≥ 2. Mirrors the signal
/// in `proper_noun_candidates` without coupling this low-level helper to
/// the pipeline layer. With `noun_capitalized` (U9, e.g. German sources)
/// capitalized Latin words are *not* hits — every noun is capitalized, so
/// cluster scoring would degenerate to "everywhere" — and only katakana
/// runs count; the sampler then falls back to evenly spread gap fill.
fn candidate_hits(chars: &[char], noun_capitalized: bool) -> Vec<usize> {
    let mut hits = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if is_katakana(c) {
            let start = i;
            while i < chars.len() && is_katakana(chars[i]) {
                i += 1;
            }
            if i - start >= 2 {
                hits.push(start);
            }
        } else if !noun_capitalized && c.is_ascii_uppercase() {
            let start = i;
            while i < chars.len()
                && (chars[i].is_ascii_alphanumeric()
                    || chars[i] == '\''
                    || chars[i] == '\u{2019}'
                    || chars[i] == '-')
            {
                i += 1;
            }
            if i - start >= 2 {
                hits.push(start);
            }
        } else {
            i += 1;
        }
    }
    hits
}

fn is_katakana(c: char) -> bool {
    ('\u{30A1}'..='\u{30F6}').contains(&c) || c == '\u{30FC}'
}

/// Sample `text` down to at most `budget_chars` chars, stratified across
/// the whole chapter. At or under budget the input is returned unchanged.
/// Legacy profile: capitalized Latin words count as name hits.
pub fn stratified_excerpt(text: &str, budget_chars: usize) -> StratifiedExcerpt {
    stratified_excerpt_for_source(text, budget_chars, false)
}

/// [`stratified_excerpt`] with the source language's capitalization
/// semantics: `noun_capitalized` sources (German) get no Latin-capital
/// hits, so windows come from katakana clusters and even gap fill.
pub fn stratified_excerpt_for_source(
    text: &str,
    budget_chars: usize,
    noun_capitalized: bool,
) -> StratifiedExcerpt {
    let chars: Vec<char> = text.chars().collect();
    let total = chars.len();
    if total <= budget_chars {
        return StratifiedExcerpt {
            text: text.to_string(),
            truncated: false,
            total_chars: total,
        };
    }
    if budget_chars == 0 {
        return StratifiedExcerpt {
            text: String::new(),
            truncated: true,
            total_chars: total,
        };
    }
    if budget_chars < 2 * MIN_WINDOW_CHARS {
        // Too small to stratify: a plain head take is the honest excerpt.
        return StratifiedExcerpt {
            text: chars[..budget_chars].iter().collect(),
            truncated: true,
            total_chars: total,
        };
    }
    let head_len = (budget_chars / 4).min(total);
    let tail_len = (budget_chars / 8).min(total - head_len);
    let (mid_start, mid_end) = (head_len, total - tail_len);

    let mut segments: Vec<(usize, usize)> = Vec::new();
    let mut used = 0usize;
    let push = |segments: &mut Vec<(usize, usize)>, used: &mut usize, s: (usize, usize)| {
        let sep = if segments.is_empty() {
            0
        } else {
            SEPARATOR.chars().count()
        };
        if s.1 > s.0 && *used + sep + (s.1 - s.0) <= budget_chars {
            *used += sep + (s.1 - s.0);
            segments.push(s);
            true
        } else {
            false
        }
    };
    push(&mut segments, &mut used, (0, head_len));
    // Reserve the tail anchor up front so middle fill cannot crowd it out.
    push(&mut segments, &mut used, (mid_end, total));

    // Windows around the densest hit clusters in the middle, best first.
    let hits: Vec<usize> = candidate_hits(&chars, noun_capitalized)
        .into_iter()
        .filter(|&h| h >= mid_start && h < mid_end)
        .collect();
    let mut windows: Vec<(usize, usize, usize)> = hits
        .iter()
        .map(|&h| {
            let start = h.saturating_sub(WINDOW_CHARS / 3).max(mid_start);
            let end = (start + WINDOW_CHARS).min(mid_end);
            let score = hits.iter().filter(|&&x| x >= start && x < end).count();
            (start, end, score)
        })
        .collect();
    windows.sort_by(|a, b| b.2.cmp(&a.2).then(a.0.cmp(&b.0)));
    windows.dedup_by(|a, b| a.0 == b.0 && a.1 == b.1);
    for (start, end, _) in windows {
        if segments.iter().any(|&(s, e)| start < e && end > s) {
            continue;
        }
        let room = budget_chars - used - SEPARATOR.chars().count();
        if room < MIN_WINDOW_CHARS.min(end - start) {
            continue;
        }
        push(&mut segments, &mut used, (start, (start + room).min(end)));
    }

    // Fill leftover budget from the largest uncovered middle gaps.
    loop {
        let room = budget_chars.saturating_sub(used + SEPARATOR.chars().count());
        if room < MIN_WINDOW_CHARS {
            break;
        }
        let mut covered = segments.clone();
        covered.push((0, head_len));
        covered.push((mid_end, total));
        covered.sort_unstable();
        let mut gap: Option<(usize, usize)> = None;
        let mut cursor = mid_start;
        for &(s, e) in &covered {
            let (s, e) = (s.max(mid_start), e.min(mid_end));
            if s > cursor && gap.is_none_or(|g| s - cursor > g.1 - g.0) {
                gap = Some((cursor, s));
            }
            cursor = cursor.max(e);
        }
        if cursor < mid_end && gap.is_none_or(|g| mid_end - cursor > g.1 - g.0) {
            gap = Some((cursor, mid_end));
        }
        let Some((gs, ge)) = gap.filter(|g| g.1 - g.0 >= MIN_WINDOW_CHARS) else {
            break;
        };
        let len = WINDOW_CHARS.min(room).min(ge - gs);
        let start = gs + (ge - gs - len) / 2;
        if !push(&mut segments, &mut used, (start, start + len)) {
            break;
        }
    }

    segments.sort_unstable();
    let mut out = String::new();
    let mut prev_end: Option<usize> = None;
    for (s, e) in segments {
        if prev_end.is_some_and(|p| s > p) {
            out.push_str(SEPARATOR);
        }
        out.extend(&chars[s..e]);
        prev_end = Some(e);
    }
    StratifiedExcerpt {
        text: out,
        truncated: true,
        total_chars: total,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn filler(n: usize) -> String {
        "the river ran low and quiet through the dark valley. ".repeat(n)
    }

    #[test]
    fn at_or_under_budget_passes_through_byte_identical() {
        let text = format!("Alpha {} Zorblax Omega", filler(3));
        let ex = stratified_excerpt(&text, 10_000);
        assert!(!ex.truncated);
        assert_eq!(ex.text, text);
        assert_eq!(ex.total_chars, text.chars().count());
        assert!(ex.prompt_note().is_empty());
    }

    #[test]
    fn stratified_keeps_late_name_head_tail_and_budget() {
        let text = format!(
            "AlphaStart {}\nZorblax {}\nOmegaEnd",
            filler(60),
            filler(20)
        );
        let ex = stratified_excerpt(&text, 1_000);
        assert!(ex.truncated, "{ex:?}");
        assert!(
            ex.text.chars().count() <= 1_000,
            "{}",
            ex.text.chars().count()
        );
        assert!(ex.text.starts_with("AlphaStart"), "{}", ex.text);
        assert!(
            ex.text.contains("Zorblax"),
            "late name sampled: {}",
            ex.text
        );
        assert!(ex.text.ends_with("OmegaEnd"), "{}", ex.text);
        assert!(ex.text.contains(SEPARATOR));
        // Source order preserved.
        let a = ex.text.find("AlphaStart").unwrap();
        let z = ex.text.find("Zorblax").unwrap();
        let o = ex.text.find("OmegaEnd").unwrap();
        assert!(a < z && z < o);
        assert!(
            ex.prompt_note().contains("stratified excerpt"),
            "{}",
            ex.prompt_note()
        );
        assert!(!ex.prompt_note().contains("head excerpt"));
    }

    #[test]
    fn stratified_keeps_late_katakana_name() {
        let text = format!("{} {} ヨルムンガンド {}", filler(40), filler(40), filler(2));
        let ex = stratified_excerpt(&text, 800);
        assert!(ex.truncated);
        assert!(ex.text.chars().count() <= 800);
        assert!(ex.text.contains("ヨルムンガンド"), "{}", ex.text);
    }

    #[test]
    fn zero_budget_and_empty_input() {
        let ex = stratified_excerpt("hello world", 0);
        assert!(ex.truncated);
        assert!(ex.text.is_empty());
        let ex = stratified_excerpt("", 10);
        assert!(!ex.truncated);
        assert!(ex.text.is_empty());
    }

    #[test]
    fn tiny_budget_stays_within_budget() {
        let text = filler(100);
        for budget in [1usize, 5, 50, 200] {
            let ex = stratified_excerpt(&text, budget);
            assert!(ex.truncated);
            assert!(
                ex.text.chars().count() <= budget,
                "budget {budget}: {}",
                ex.text.chars().count()
            );
            assert!(!ex.text.is_empty());
        }
    }

    #[test]
    fn noun_capitalized_profile_suppresses_latin_hits_but_keeps_katakana() {
        let chars: Vec<char> = "Der Mann kam. Klein ging. ヒカリ lächelte."
            .chars()
            .collect();
        let legacy = candidate_hits(&chars, false);
        let profiled = candidate_hits(&chars, true);
        assert!(
            legacy.len() > profiled.len(),
            "legacy {legacy:?} vs profiled {profiled:?}"
        );
        assert_eq!(
            profiled.len(),
            1,
            "only the katakana run hits: {profiled:?}"
        );
        assert_eq!(chars[profiled[0]], 'ヒ');
    }

    #[test]
    fn noun_capitalized_excerpt_still_stratifies_within_budget() {
        let filler_de = "der mann öffnete die tür und sah den garten. ".repeat(30);
        let text = format!("Kopf {filler_de} Zielwort {filler_de} Ende");
        let ex = stratified_excerpt_for_source(&text, 800, true);
        assert!(ex.truncated);
        assert!(
            ex.text.chars().count() <= 800,
            "{}",
            ex.text.chars().count()
        );
        assert!(ex.text.starts_with("Kopf"), "{}", ex.text);
        assert!(ex.text.ends_with("Ende"), "{}", ex.text);
    }
}
