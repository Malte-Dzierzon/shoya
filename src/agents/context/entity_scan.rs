//! Algorithmic entity scanner, shadow mode (Scanner A, S1).
//!
//! Pure text function: chapter raw text + source language in, ordered
//! name candidates out (surface, frequency, <=3 evidence snippets, first
//! chapter). No IO, no LLM. Slice A wires it log-only in the presync path;
//! Slice B owns the LLM enrichment/filtering on top of these surfaces.
//!
//! Recall-first per script: JP katakana runs (legacy signal) plus kanji
//! runs bounded by particles/speech verbs; EN/FR maximal capitalized
//! sequences (sentence-initial singletons included); DE bare capitalized
//! tokens from freq 1 with speech-adjacency boost and article-bound
//! tokens kept at low priority; TH speech-verb/honorific adjacency plus
//! repeated substrings at clause boundaries; ZH/KO Han/Hangul runs at
//! sentence/particle boundaries by analogy. The legacy presync prefilter
//! (`presync.rs`) is unchanged — this scanner only adds recall alongside.

use std::collections::HashMap;

use crate::agents::entity_candidates;
use crate::model::{LanguageCode, ScannerKind, SourceLanguage, profile_for};

/// One scanned name candidate.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScannedCandidate {
    pub surface: String,
    pub frequency: usize,
    pub evidence: Vec<String>,
    pub first_chapter: Option<u32>,
}

/// Internal occurrence before grouping by surface.
struct Occ {
    surface: String,
    offset: usize,
    boost: i32,
}

/// Scan one chapter. `chapter` becomes every candidate's `first_chapter`.
/// Ordered by boost desc, then frequency desc, then first occurrence.
pub fn scan_chapter(text: &str, source: SourceLanguage, chapter: u32) -> Vec<ScannedCandidate> {
    let code = source.resolve_for_text(text);
    let occs = match profile_for(&code).scanner {
        ScannerKind::Japanese => scan_jp(text),
        ScannerKind::Chinese => scan_zh(text),
        ScannerKind::Korean => scan_ko(text),
        ScannerKind::Thai => scan_th(text),
        ScannerKind::German => scan_de(text),
        ScannerKind::LatinTitleFr => scan_latin_title(text, entity_candidates::TITLE_BASES_FR),
        ScannerKind::LatinTitleEn => scan_latin_title(text, entity_candidates::TITLE_BASES_EN),
        ScannerKind::Generic { uppercase_harvest } => scan_generic(text, uppercase_harvest),
    };
    finish(occs, text, Some(chapter))
}

/// Volume aggregation helper (no caller in this slice): merge per-chapter
/// scans by surface, summing frequencies, keeping the earliest chapter
/// and up to 3 evidence snippets. Ordered by first chapter, then
/// frequency desc.
pub fn aggregate_volume(
    chapters: impl IntoIterator<Item = (u32, Vec<ScannedCandidate>)>,
) -> Vec<ScannedCandidate> {
    let mut order: Vec<String> = Vec::new();
    let mut by_surface: HashMap<String, ScannedCandidate> = HashMap::new();
    for (chapter, candidates) in chapters {
        for mut cand in candidates {
            if cand.first_chapter.is_none() {
                cand.first_chapter = Some(chapter);
            }
            match by_surface.get_mut(&cand.surface) {
                Some(existing) => {
                    existing.frequency += cand.frequency;
                    if existing
                        .first_chapter
                        .is_none_or(|c| cand.first_chapter.is_some_and(|n| n < c))
                    {
                        existing.first_chapter = cand.first_chapter;
                    }
                    for ev in cand.evidence {
                        if existing.evidence.len() < 3 && !existing.evidence.contains(&ev) {
                            existing.evidence.push(ev);
                        }
                    }
                }
                None => {
                    order.push(cand.surface.clone());
                    by_surface.insert(cand.surface.clone(), cand);
                }
            }
        }
    }
    let mut out: Vec<ScannedCandidate> = order
        .into_iter()
        .filter_map(|s| by_surface.remove(&s))
        .collect();
    out.sort_by(|a, b| {
        a.first_chapter
            .unwrap_or(u32::MAX)
            .cmp(&b.first_chapter.unwrap_or(u32::MAX))
            .then(b.frequency.cmp(&a.frequency))
    });
    out
}

fn finish(mut occs: Vec<Occ>, text: &str, chapter: Option<u32>) -> Vec<ScannedCandidate> {
    occs.sort_by_key(|o| o.offset);
    let mut order: Vec<String> = Vec::new();
    let mut grouped: HashMap<String, Vec<Occ>> = HashMap::new();
    for occ in occs {
        if !grouped.contains_key(&occ.surface) {
            order.push(occ.surface.clone());
        }
        grouped.entry(occ.surface.clone()).or_default().push(occ);
    }
    let mut scored: Vec<(i32, ScannedCandidate)> = Vec::new();
    for surface in order {
        let list = grouped.remove(&surface).unwrap_or_default();
        let boost = list.iter().map(|o| o.boost).max().unwrap_or(0);
        let mut evidence: Vec<String> = Vec::new();
        for occ in &list {
            if evidence.len() >= 3 {
                break;
            }
            let snippet = evidence_snippet(text, occ.offset);
            if !evidence.contains(&snippet) {
                evidence.push(snippet);
            }
        }
        scored.push((
            boost,
            ScannedCandidate {
                surface,
                frequency: list.len(),
                evidence,
                first_chapter: chapter,
            },
        ));
    }
    // Stable sort: boost desc, frequency desc; first-occurrence order
    // (already the vec order) breaks remaining ties.
    scored.sort_by(|a, b| b.0.cmp(&a.0).then(b.1.frequency.cmp(&a.1.frequency)));
    scored.into_iter().map(|(_, c)| c).collect()
}

fn evidence_snippet(text: &str, offset: usize) -> String {
    let before: String = text[..offset.min(text.len())]
        .chars()
        .rev()
        .take(24)
        .collect::<String>()
        .chars()
        .rev()
        .collect();
    let after: String = text[offset.min(text.len())..].chars().take(24).collect();
    format!("{before}{after}")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn is_katakana(c: char) -> bool {
    ('\u{30A1}'..='\u{30F6}').contains(&c) || c == '\u{30FC}'
}

fn is_han(c: char) -> bool {
    ('\u{3400}'..='\u{4DBF}').contains(&c) || ('\u{4E00}'..='\u{9FFF}').contains(&c)
}

fn is_hangul(c: char) -> bool {
    ('\u{AC00}'..='\u{D7A3}').contains(&c)
}

fn is_thai(c: char) -> bool {
    ('\u{0E01}'..='\u{0E5B}').contains(&c)
}

/// All speech verbs of the Japanese profile (the same data
/// `jp_attribution_subject` in `chunk/signals.rs` matches on; that helper
/// is module-private, so the scanner reuses the profile list directly).
fn ja_speech_verbs() -> &'static [&'static str] {
    profile_for(&LanguageCode::JA).speech_verbs
}

fn scan_jp(text: &str) -> Vec<Occ> {
    let mut occs = Vec::new();
    // Katakana runs >= 2: the legacy proper-noun signal (presync parity).
    let mut run_start: Option<usize> = None;
    let mut run_chars = 0usize;
    let flush_kana = |occs: &mut Vec<Occ>, end: usize, start: &mut Option<usize>, n: &mut usize| {
        if *n >= 2
            && let Some(s) = *start
        {
            occs.push(Occ {
                surface: text[s..end].to_string(),
                offset: s,
                boost: 0,
            });
        }
        *start = None;
        *n = 0;
    };
    for (i, ch) in text.char_indices() {
        if is_katakana(ch) {
            if run_start.is_none() {
                run_start = Some(i);
            }
            run_chars += 1;
        } else {
            flush_kana(&mut occs, i, &mut run_start, &mut run_chars);
        }
    }
    flush_kana(&mut occs, text.len(), &mut run_start, &mut run_chars);
    // Kanji runs of 2..=6 bounded by a particle / clause mark, or directly
    // followed by a speech verb; repeated runs (freq >= 2) always count.
    let particles: &[char] = &['は', 'が', 'を', 'に', 'へ', 'と', '、', '。'];
    let mut kanji_runs: Vec<(usize, String, char)> = Vec::new();
    let mut cur = String::new();
    let mut cur_start = 0usize;
    for (i, ch) in text.char_indices() {
        if is_han(ch) {
            if cur.is_empty() {
                cur_start = i;
            }
            cur.push(ch);
        } else if !cur.is_empty() {
            if (2..=6).contains(&cur.chars().count()) {
                kanji_runs.push((cur_start, std::mem::take(&mut cur), ch));
            } else {
                cur.clear();
            }
        }
    }
    if !cur.is_empty() && (2..=6).contains(&cur.chars().count()) {
        kanji_runs.push((cur_start, cur, ' '));
    }
    let mut freq: HashMap<String, usize> = HashMap::new();
    for (_, surface, _) in &kanji_runs {
        *freq.entry(surface.clone()).or_insert(0) += 1;
    }
    let speech = ja_speech_verbs();
    for (offset, surface, next) in kanji_runs {
        let after = &text[offset + surface.len()..];
        let speech_adjacent = speech.iter().any(|v| after.starts_with(v));
        if particles.contains(&next) || speech_adjacent || freq[surface.as_str()] >= 2 {
            occs.push(Occ {
                surface,
                offset,
                boost: if speech_adjacent { 1 } else { 0 },
            });
        }
    }
    occs
}

fn scan_zh(text: &str) -> Vec<Occ> {
    // Han runs of 2..=6 at sentence/clause boundaries or before a speech
    // verb; repeated runs always count. Analogous to the JP kanji path
    // with Chinese boundary marks instead of particles.
    const SPEECH: &[&str] = &["说道", "回答", "问道", "喊道", "叫道", "说", "问", "喊"];
    let bounds: &[char] = &['。', '！', '？', '、', '…'];
    let mut runs: Vec<(usize, String, char, char)> = Vec::new();
    let mut cur = String::new();
    let mut cur_start = 0usize;
    let mut cur_before = ' ';
    let mut prev = ' ';
    for (i, ch) in text.char_indices() {
        if is_han(ch) {
            if cur.is_empty() {
                cur_start = i;
                cur_before = prev;
            }
            cur.push(ch);
        } else if !cur.is_empty() {
            if (2..=6).contains(&cur.chars().count()) {
                runs.push((cur_start, std::mem::take(&mut cur), ch, cur_before));
            } else {
                cur.clear();
            }
        }
        prev = ch;
    }
    if !cur.is_empty() && (2..=6).contains(&cur.chars().count()) {
        runs.push((cur_start, cur, ' ', cur_before));
    }
    let mut freq: HashMap<String, usize> = HashMap::new();
    for (_, surface, _, _) in &runs {
        *freq.entry(surface.clone()).or_insert(0) += 1;
    }
    let mut occs = Vec::new();
    for (offset, surface, next, before) in runs {
        let after = text[offset + surface.len()..].trim_start();
        let speech_adjacent = SPEECH.iter().any(|v| after.starts_with(v));
        if bounds.contains(&next)
            || bounds.contains(&before)
            || offset == 0
            || speech_adjacent
            || freq[surface.as_str()] >= 2
        {
            occs.push(Occ {
                surface,
                offset,
                boost: if speech_adjacent { 1 } else { 0 },
            });
        }
    }
    occs
}

fn scan_ko(text: &str) -> Vec<Occ> {
    // Hangul runs (space-delimited eojeol incl. attached particles):
    // repeated runs, sentence-initial runs, and runs directly before a
    // speech verb count. Surfaces keep any attached particle syllables —
    // normalization is Slice B territory.
    const SPEECH: &[&str] = &["말했다", "물었다", "대답했다", "외쳤다", "속삭였다"];
    let mut runs: Vec<(usize, String)> = Vec::new();
    let mut cur = String::new();
    let mut cur_start = 0usize;
    for (i, ch) in text.char_indices() {
        if is_hangul(ch) {
            if cur.is_empty() {
                cur_start = i;
            }
            cur.push(ch);
        } else if !cur.is_empty() {
            if cur.chars().count() >= 2 {
                runs.push((cur_start, std::mem::take(&mut cur)));
            } else {
                cur.clear();
            }
        }
    }
    if cur.chars().count() >= 2 {
        runs.push((cur_start, cur));
    }
    let mut freq: HashMap<String, usize> = HashMap::new();
    for (_, surface) in &runs {
        *freq.entry(surface.clone()).or_insert(0) += 1;
    }
    let mut occs = Vec::new();
    for (offset, surface) in runs {
        let before_ok = offset == 0
            || text[..offset]
                .chars()
                .next_back()
                .is_some_and(|c| c.is_whitespace() || matches!(c, '.' | '!' | '?' | '。' | '\n'));
        let after = text[offset + surface.len()..]
            .trim_start()
            .trim_start_matches(['.', '!', '?', '。', ',']);
        let speech_adjacent = SPEECH.iter().any(|v| after.starts_with(v));
        if freq[surface.as_str()] >= 2 || before_ok || speech_adjacent {
            occs.push(Occ {
                surface,
                offset,
                boost: if speech_adjacent { 1 } else { 0 },
            });
        }
    }
    occs
}

struct Word<'a> {
    text: &'a str,
    start: usize,
}

fn word_spans(text: &str, unicode: bool) -> Vec<Word<'_>> {
    let mut out = Vec::new();
    let mut start: Option<usize> = None;
    for (i, ch) in text.char_indices() {
        let keep = if unicode {
            ch.is_alphabetic()
        } else {
            ch.is_ascii_alphabetic()
        } || ch == '\''
            || ch == '\u{2019}'
            || ch == '-';
        if keep {
            if start.is_none() {
                start = Some(i);
            }
        } else if let Some(s) = start.take() {
            out.push(Word {
                text: &text[s..i],
                start: s,
            });
        }
    }
    if let Some(s) = start {
        out.push(Word {
            text: &text[s..],
            start: s,
        });
    }
    out
}

fn trim_word(token: &str) -> &str {
    token.trim_matches(|c| c == '\'' || c == '\u{2019}' || c == '-')
}

fn is_capitalized(token: &str) -> bool {
    token.chars().count() >= 2 && token.chars().next().is_some_and(|c| c.is_uppercase())
}

/// Closed-class words that capitalize sentence-initially but never name
/// anyone. Local shadow list (the legacy prefilters in `presync.rs` keep
/// their own authoritative lists untouched).
const LATIN_NOISE: &str = "the a an i you he she it we they me him her us them my your his its our their this that these those who whom which what and but or nor so yet for if when where while because since until although however then than also just even still already now here there yes no not never yesterday today tomorrow meanwhile suddenly finally later once mais donc car que qui quoi dont dans sur chez avec pour vers par est sont";
const DE_NOISE_SCAN: &str = "der die das den dem des ein eine einen einem einer eines kein keine er sie es wir ihr ich du mich ihn uns mein deine sein seine ihr ihre dieser diese jenes wer wen was und aber oder denn weil dass wenn als ob in an auf aus bei mit nach von zu zum zur im am ist sind war wird hat haben nicht auch schon noch nur sehr heute gestern morgen jetzt dann dort hier man jemand niemand etwas nichts";
const DE_ARTICLES_SCAN: &str = "der die das den dem des ein eine einen einem einer eines kein keine keinen keinem mein meine meinen deinem dein deine sein seine ihr ihre unser unsere dieser diese diesem jeden jede jedem";
const DE_SPEECH_SCAN: &[&str] = &[
    "sagte",
    "fragte",
    "flüsterte",
    "antwortete",
    "rief",
    "erklärte",
    "erzählte",
    "meinte",
    "erwiderte",
    "murmelte",
];

fn in_list(list: &str, word_lower: &str) -> bool {
    list.split_whitespace().any(|w| w == word_lower)
}

fn scan_latin_title(text: &str, title_bases: &[&str]) -> Vec<Occ> {
    let mut occs = Vec::new();
    let words = word_spans(text, true);
    let caps: Vec<Option<&Word<'_>>> = words
        .iter()
        .map(|w| {
            let token = trim_word(w.text);
            if is_capitalized(token) && !in_list(LATIN_NOISE, &token.to_lowercase()) {
                Some(w)
            } else {
                None
            }
        })
        .collect();
    let mut i = 0;
    while i < words.len() {
        if caps[i].is_none() {
            i += 1;
            continue;
        }
        let mut j = i;
        while j + 1 < words.len() && caps[j + 1].is_some() {
            let gap = &text[words[j].start + words[j].text.len()..words[j + 1].start];
            if !gap.chars().all(|c| c.is_whitespace()) {
                break;
            }
            j += 1;
        }
        let surface: Vec<&str> = words[i..=j]
            .iter()
            .map(|w| trim_word(w.text))
            .filter(|t| !t.is_empty())
            .collect();
        if !surface.is_empty() {
            occs.push(Occ {
                surface: surface.join(" "),
                offset: words[i].start,
                boost: 0,
            });
        }
        i = j + 1;
    }
    // Title-led phrases via the shared entity_candidates primitive
    // (`Mr. Hanged Man` incl. the dotted title token).
    for phrase in entity_candidates::title_collocations_with(text, title_bases) {
        let mut from = 0;
        while let Some(rel) = text[from..].find(&phrase) {
            occs.push(Occ {
                surface: phrase.clone(),
                offset: from + rel,
                boost: 1,
            });
            from += rel + phrase.len();
        }
    }
    occs
}

fn scan_de(text: &str) -> Vec<Occ> {
    let words = word_spans(text, true);
    let lowered: Vec<String> = words
        .iter()
        .map(|w| trim_word(w.text).to_lowercase())
        .collect();
    let mut occs = Vec::new();
    for (idx, word) in words.iter().enumerate() {
        let token = trim_word(word.text);
        if !is_capitalized(token) || in_list(DE_NOISE_SCAN, &lowered[idx]) {
            continue;
        }
        let article_bound = idx > 0 && in_list(DE_ARTICLES_SCAN, &lowered[idx - 1]);
        let speech_adjacent = (idx > 0 && DE_SPEECH_SCAN.contains(&lowered[idx - 1].as_str()))
            || lowered
                .get(idx + 1)
                .is_some_and(|n| DE_SPEECH_SCAN.contains(&n.as_str()));
        occs.push(Occ {
            surface: token.to_string(),
            offset: word.start,
            boost: if speech_adjacent {
                2
            } else if article_bound {
                -1
            } else {
                0
            },
        });
    }
    for phrase in
        entity_candidates::title_collocations_with(text, entity_candidates::TITLE_BASES_DE)
    {
        let mut from = 0;
        while let Some(rel) = text[from..].find(&phrase) {
            occs.push(Occ {
                surface: phrase.clone(),
                offset: from + rel,
                boost: 2,
            });
            from += rel + phrase.len();
        }
    }
    occs
}

fn scan_th(text: &str) -> Vec<Occ> {
    const SPEECH: &[&str] = &[
        "พูด",
        "กล่าว",
        "ถาม",
        "ตอบ",
        "เล่า",
        "บ่น",
        "พึมพำ",
        "ตะโกน",
        "อุทาน",
        "อธิบายแล้ว",
    ];
    const CONNECTORS: &[&str] = &["กับ", "ให้", "ถึง", "ว่า"];
    const HONORIFICS: &[&str] = &["คุณ", "ท่าน", "พระ", "เจ้า", "นาย"];
    let is_boundary =
        |c: char| c.is_whitespace() || matches!(c, '"' | '“' | '”' | '«' | '»' | '\n');
    let boundary_before = |offset: usize| -> bool {
        offset == 0
            || text[..offset]
                .chars()
                .next_back()
                .is_some_and(|c| is_boundary(c) || !is_thai(c))
    };
    let mut occs = Vec::new();
    // Speech attribution: Thai run right before the verb
    // (`"…" สมชายกล่าว`) and right after verb (+connector).
    for verb in SPEECH {
        for (at, _) in text.match_indices(verb) {
            let before = &text[..at];
            let seg_start = before
                .char_indices()
                .rev()
                .find(|(_, c)| is_boundary(*c))
                .map(|(i, c)| i + c.len_utf8())
                .unwrap_or(0);
            let seg: String = before[seg_start..]
                .chars()
                .filter(|c| is_thai(*c))
                .collect();
            let tail: String = seg
                .chars()
                .rev()
                .take(12)
                .collect::<String>()
                .chars()
                .rev()
                .collect();
            let tail = CONNECTORS
                .iter()
                .find_map(|c| tail.strip_prefix(c))
                .unwrap_or(&tail);
            if tail.chars().count() >= 2 {
                occs.push(Occ {
                    surface: tail.to_string(),
                    offset: at - tail.chars().map(char::len_utf8).sum::<usize>(),
                    boost: 2,
                });
            }
            let mut after = &text[at + verb.len()..];
            for conn in CONNECTORS {
                if let Some(rest) = after.strip_prefix(conn) {
                    after = rest;
                    break;
                }
            }
            let run: String = after.chars().take_while(|c| is_thai(*c)).collect();
            let head: String = run.chars().take(12).collect();
            if head.chars().count() >= 2 {
                occs.push(Occ {
                    surface: head,
                    offset: at + verb.len(),
                    boost: 2,
                });
            }
        }
    }
    // Honorific-led address: prefix + following Thai run (space/quote
    // delimited), surface capped at 14 chars.
    for prefix in HONORIFICS {
        for (at, _) in text.match_indices(prefix) {
            if !boundary_before(at) {
                continue;
            }
            let rest = &text[at + prefix.len()..];
            let run: String = rest.chars().take_while(|c| is_thai(*c)).collect();
            let name: String = run.chars().take(14 - prefix.chars().count()).collect();
            if name.chars().count() >= 2 {
                occs.push(Occ {
                    surface: format!("{prefix}{name}"),
                    offset: at,
                    boost: 1,
                });
            }
        }
    }
    // Repeated substrings: windows of 3..=12 Thai chars starting at a
    // clause boundary (non-Thai run start) whose total frequency in the
    // text is >= 3.
    let chars: Vec<char> = text.chars().collect();
    let mut counts: HashMap<String, usize> = HashMap::new();
    let mut first_at: HashMap<String, usize> = HashMap::new();
    let mut i = 0;
    while i < chars.len() {
        if !is_thai(chars[i]) {
            i += 1;
            continue;
        }
        let run_start = i;
        while i < chars.len() && is_thai(chars[i]) {
            i += 1;
        }
        let run = &chars[run_start..i];
        for len in 3..=12usize {
            if run.len() < len {
                break;
            }
            for start in 0..=(run.len() - len) {
                let window: String = run[start..start + len].iter().collect();
                *counts.entry(window.clone()).or_insert(0) += 1;
                if start == 0 {
                    first_at.entry(window).or_insert(run_start);
                }
            }
        }
    }
    for (surface, count) in counts {
        if count >= 3
            && let Some(&char_offset) = first_at.get(&surface)
        {
            let byte_offset = text
                .char_indices()
                .nth(char_offset)
                .map(|(b, _)| b)
                .unwrap_or(0);
            occs.push(Occ {
                surface,
                offset: byte_offset,
                boost: 0,
            });
        }
    }
    occs
}

fn scan_generic(text: &str, allow_uppercase_harvest: bool) -> Vec<Occ> {
    // Unknown/undetermined code: dispatch on the dominant script signal.
    let (mut kana, mut hangul, mut thai, mut han, mut latin) = (0, 0, 0, 0, 0);
    for ch in text.chars() {
        if is_katakana(ch) || ('\u{3041}'..='\u{3096}').contains(&ch) {
            kana += 1;
        } else if is_hangul(ch) {
            hangul += 1;
        } else if is_thai(ch) {
            thai += 1;
        } else if is_han(ch) {
            han += 1;
        } else if ch.is_ascii_alphabetic() {
            latin += 1;
        }
    }
    if kana > 0 {
        scan_jp(text)
    } else if hangul >= thai && hangul >= han && hangul > 0 {
        scan_ko(text)
    } else if thai >= han && thai > 0 {
        scan_th(text)
    } else if han > 0 {
        scan_zh(text)
    } else if latin > 0 {
        scan_latin_title(text, entity_candidates::TITLE_BASES_EN)
    } else if allow_uppercase_harvest {
        // E2: only the UND path (no counter fired, no determined
        // subtag) harvests cased scanner-less scripts by Lu runs.
        // Determined RU/EL keep the E1 window extraction as sole path.
        scan_uppercase_title(text)
    } else {
        Vec::new()
    }
}

/// UND-only harvester (E2): capitalized runs (one uppercase letter
/// followed by lowercase letters) for cased scripts without a
/// dedicated scanner (Cyrillic, Greek). Recall-first like the Latin
/// path: maximal consecutive capitalized tokens join into one
/// surface; sentence-initial singletons included — the scanner LLM
/// adjudicates, `finish()` supplies frequency/evidence.
fn scan_uppercase_title(text: &str) -> Vec<Occ> {
    let words = word_spans(text, true);
    let caps: Vec<bool> = words
        .iter()
        .map(|w| is_title_token(trim_word(w.text)))
        .collect();
    let mut occs = Vec::new();
    let mut i = 0;
    while i < words.len() {
        if !caps[i] {
            i += 1;
            continue;
        }
        let mut j = i;
        while j + 1 < words.len() && caps[j + 1] {
            let gap = &text[words[j].start + words[j].text.len()..words[j + 1].start];
            if !gap.chars().all(|c| c.is_whitespace()) {
                break;
            }
            j += 1;
        }
        let surface: Vec<&str> = words[i..=j]
            .iter()
            .map(|w| trim_word(w.text))
            .filter(|t| !t.is_empty())
            .collect();
        if !surface.is_empty() {
            occs.push(Occ {
                surface: surface.join(" "),
                offset: words[i].start,
                boost: 0,
            });
        }
        i = j + 1;
    }
    occs
}

/// Title-token shape over Unicode case: first char uppercase (Lu),
/// every remaining char lowercase (Ll), at least two chars. ALL-CAPS
/// and mixed-case tokens stay out (recall precision for UND).
fn is_title_token(token: &str) -> bool {
    let mut chars = token.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    first.is_uppercase() && token.chars().count() >= 2 && chars.all(|c| c.is_lowercase())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn surfaces(out: &[ScannedCandidate]) -> Vec<&str> {
        out.iter().map(|c| c.surface.as_str()).collect()
    }

    #[test]
    fn phase3_scan_jp_kanji_particle_and_speech() {
        let text = "山田太郎は言った。鈴木花子が笑った。高橋健は走った。";
        let out = scan_chapter(text, SourceLanguage::Japanese, 1);
        let got = surfaces(&out);
        assert!(got.contains(&"山田太郎"), "は+言った kanji: {got:?}");
        assert!(got.contains(&"鈴木花子"), "が kanji: {got:?}");
        assert!(
            got.contains(&"高橋健"),
            "single は-adjacent kanji kept: {got:?}"
        );
        assert!(
            out.iter().all(|c| c.first_chapter == Some(1)),
            "first_chapter stamped: {out:?}"
        );
    }

    #[test]
    fn phase3_scan_jp_katakana_unchanged() {
        let out = scan_chapter("ヒカリは静かに微笑んだ。", SourceLanguage::Japanese, 1);
        assert!(
            surfaces(&out).contains(&"ヒカリ"),
            "katakana run: {:?}",
            surfaces(&out)
        );
    }

    #[test]
    fn phase3_scan_en_multiword_and_sentence_initial_once() {
        let text = "Yesterday Mary Jane Watson arrived. Nobody saw her leave.";
        let out = scan_chapter(text, SourceLanguage::English, 1);
        let got = surfaces(&out);
        assert!(
            got.contains(&"Mary Jane Watson"),
            "maximal multiword sequence: {got:?}"
        );
        let once = scan_chapter("Zebulon walked away.", SourceLanguage::English, 1);
        assert!(
            surfaces(&once).contains(&"Zebulon"),
            "sentence-initial singleton kept (freq>=1): {:?}",
            surfaces(&once)
        );
        let the = scan_chapter("The dog ran.", SourceLanguage::English, 1);
        assert!(
            !surfaces(&the).contains(&"The"),
            "noise never a candidate: {:?}",
            surfaces(&the)
        );
    }

    #[test]
    fn phase3_scan_de_bare_once_and_article_bound_low() {
        let text =
            "Er traf Hoffmann gestern. Hoffmann sagte laut. Er las den Bericht des Hoffmann.";
        let out = scan_chapter(text, SourceLanguage::German, 1);
        let got = surfaces(&out);
        assert!(got.contains(&"Hoffmann"), "bare DE name kept: {got:?}");
        let bound = scan_chapter("Er las den Bericht des Zimmer.", SourceLanguage::German, 1);
        assert!(
            surfaces(&bound).contains(&"Zimmer"),
            "article-bound kept at low priority, not dropped: {:?}",
            surfaces(&bound)
        );
        let hoff_pos = got.iter().position(|s| *s == "Hoffmann").unwrap();
        assert_eq!(hoff_pos, 0, "speech-boosted Hoffmann leads: {got:?}");
    }

    #[test]
    fn phase3_scan_th_speech_and_honorific() {
        let text = "\"สวัสดีครับ\" สมชายกล่าวแล้วหัวเราะ คุณมาลี เดินเข้ามาในห้อง";
        let out = scan_chapter(text, SourceLanguage::known(LanguageCode::TH), 1);
        let got = surfaces(&out);
        assert!(got.contains(&"สมชาย"), "speech-attributed TH name: {got:?}");
        assert!(got.contains(&"คุณมาลี"), "honorific-led TH name: {got:?}");
    }

    #[test]
    fn phase3_scan_zh_ko_boundary_runs() {
        let zh = scan_chapter(
            "小明，走进房间。他坐下来休息了。",
            SourceLanguage::Chinese,
            1,
        );
        assert!(
            surfaces(&zh).contains(&"小明"),
            "ZH boundary run: {:?}",
            surfaces(&zh)
        );
        let ko = scan_chapter(
            "민준이는 웃었다. 민준이는 말했다.",
            SourceLanguage::Korean,
            1,
        );
        assert!(
            surfaces(&ko).iter().any(|s| s.starts_with("민준")),
            "KO repeated run: {:?}",
            surfaces(&ko)
        );
    }

    #[test]
    fn phase3_scan_recall_fixture_100_names() {
        // ~100 distinct two-word names, most mentioned once (some
        // sentence-initially): the shadow scan must keep >= 90 surfaces.
        let firsts: Vec<String> = (0..10)
            .map(|i| format!("Name{}", char::from(b'A' + i)))
            .collect();
        let lasts: Vec<String> = (0..10)
            .map(|i| format!("House{}", char::from(b'a' + i)))
            .collect();
        let mut text = String::new();
        let mut n = 0;
        for a in &firsts {
            for b in &lasts {
                if n % 7 == 0 {
                    text.push_str(&format!("{a} {b} entered the hall.\n"));
                } else {
                    text.push_str(&format!("They nodded at {a} {b} quietly.\n"));
                }
                n += 1;
            }
        }
        let out = scan_chapter(&text, SourceLanguage::English, 1);
        assert!(
            out.len() >= 90,
            "recall >=90 of 100 synthetic names, got {}: {:?}",
            out.len(),
            surfaces(&out[..out.len().min(12)])
        );
    }

    #[test]
    fn phase3_scan_evidence_capped_and_volume_aggregate() {
        let text = "Klein kam. Klein ging. Klein blieb. Klein lachte. Klein schwieg.";
        let out = scan_chapter(text, SourceLanguage::English, 3);
        let klein = out.iter().find(|c| c.surface == "Klein").unwrap();
        assert_eq!(klein.frequency, 5);
        assert!(
            klein.evidence.len() <= 3,
            "evidence capped at 3: {:?}",
            klein.evidence
        );
        let merged = aggregate_volume([(3, out.clone()), (5, out)]);
        let m = merged.iter().find(|c| c.surface == "Klein").unwrap();
        assert_eq!(m.frequency, 10);
        assert_eq!(m.first_chapter, Some(3));
    }

    #[test]
    fn scanner_e2_und_uppercase_harvester_cyrillic() {
        // Auto + Russian resolves to UND (no decisive script signal):
        // the Lu harvester in scan_generic must surface both names.
        let out = scan_chapter("Иван пошёл к Марии.", SourceLanguage::Auto, 1);
        let got = surfaces(&out);
        assert!(got.contains(&"Иван"), "sentence-initial name: {got:?}");
        assert!(got.contains(&"Марии"), "mid-sentence name: {got:?}");
        assert!(
            out.iter().all(|c| c.first_chapter == Some(1)),
            "first_chapter stamped via finish(): {out:?}"
        );
    }

    #[test]
    fn scanner_e2_und_german_text_stays_on_latin_path() {
        // Signal-free Latin over UND: the latin counter fires first,
        // so behavior is the unchanged Latin-title scan (no Lu harvest).
        let out = scan_chapter("Maria ging zu Zebulon.", SourceLanguage::Auto, 1);
        let got = surfaces(&out);
        assert!(got.contains(&"Maria"), "latin singleton: {got:?}");
        assert!(got.contains(&"Zebulon"), "latin singleton: {got:?}");
    }

    #[test]
    fn scanner_e2_determined_ru_never_harvests_uppercase() {
        // Determined RU/EL keep E1 window extraction as the only path:
        // scan_chapter must not Lu-harvest for a known RU source.
        let ru = SourceLanguage::known(LanguageCode::new("ru").unwrap());
        let out = scan_chapter("Иван пошёл к Марии.", ru, 1);
        assert!(
            surfaces(&out).is_empty(),
            "known RU stays window-only, got: {:?}",
            surfaces(&out)
        );
    }
}
