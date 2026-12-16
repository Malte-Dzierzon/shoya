//! Character matching and roster consolidation: tiers, merge helpers, register rules.

use crate::model::{Character, Relationship};

use super::store::Alignment;

/// Existing entry that would receive `c` under the auto-merge rules.
pub(super) fn find_match(
    chars: &[Character],
    c: &Character,
    alignment: &Alignment,
) -> Option<usize> {
    if let Some(i) = chars.iter().position(|e| e.id == c.id) {
        return Some(i);
    }
    if let Some(i) = find_exact(chars, &c.jp_name) {
        return Some(i);
    }
    if let Some(i) = alignment
        .same_as
        .as_deref()
        .and_then(|id| chars.iter().position(|e| e.id == id))
    {
        return Some(i);
    }
    let suffix: Vec<usize> = suffix_candidates(chars, c)
        .into_iter()
        .filter(|&i| !alignment.ruled_out.iter().any(|id| *id == chars[i].id))
        .collect();
    (suffix.len() == 1).then(|| suffix[0])
}

/// Roster entries worth putting a same-person question to. The judgement has to
/// reach pairs that share no surface at all, so this is the roster itself —
/// newest first and capped, since a Choice caps at 255 options and the state
/// has to stay small.
pub fn alignment_candidates(chars: &[Character], inc: &Character) -> Vec<Character> {
    let mut out: Vec<&Character> = chars
        .iter()
        .filter(|e| e.id != inc.id && norm_name(&e.jp_name) != norm_name(&inc.jp_name))
        .collect();
    out.sort_by_key(|e| std::cmp::Reverse(e.first_seen_chapter.unwrap_or(0)));
    out.truncate(MAX_ALIGNMENT_CANDIDATES);
    out.into_iter().cloned().collect()
}

/// Roster entries offered to one alignment question.
const MAX_ALIGNMENT_CANDIDATES: usize = 60;

pub(super) fn source_side_alias(alias: &str) -> bool {
    !alias.trim().is_empty() && !alias.chars().any(is_thai_char)
}

fn is_thai_char(ch: char) -> bool {
    matches!(ch as u32, 0x0E00..=0x0E7F)
}

/// Merge `incoming` into `target`: empty/None incoming fields keep existing;
/// relationships are unioned.
pub(crate) fn merge_into(target: &mut Character, incoming: Character) {
    if !incoming.jp_name.trim().is_empty() {
        target.jp_name = incoming.jp_name;
    }
    if !incoming.translated_name.trim().is_empty() {
        target.translated_name = incoming.translated_name;
    }
    merge_opt(&mut target.romaji, incoming.romaji);
    merge_opt(&mut target.gender, incoming.gender);
    merge_opt(&mut target.honorific, incoming.honorific);
    merge_opt(&mut target.speech_style, incoming.speech_style);
    merge_opt(&mut target.notes, incoming.notes);
    if incoming.first_seen_chapter.is_some() {
        // Keep the earliest known appearance.
        target.first_seen_chapter = match (target.first_seen_chapter, incoming.first_seen_chapter) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (None, b) => b,
            (a, None) => a,
        };
    }
    union_relationships(&mut target.relationships, incoming.relationships);
    union_also_called(&mut target.also_called, incoming.also_called);
    target.memory.merge_from(&incoming.memory);
}

/// Union address forms by normalized JP; later non-empty Thai/`by` values win.
fn union_also_called(
    target: &mut Vec<crate::model::AltName>,
    incoming: Vec<crate::model::AltName>,
) {
    for inc in incoming {
        if inc.jp.trim().is_empty() {
            continue;
        }
        let key = norm_name(&inc.jp);
        if let Some(existing) = target.iter_mut().find(|e| norm_name(&e.jp) == key) {
            if !inc.translated_name.trim().is_empty() {
                existing.translated_name = inc.translated_name;
            }
            if inc.by.as_deref().is_some_and(|b| !b.trim().is_empty()) {
                existing.by = inc.by;
            }
        } else {
            target.push(inc);
        }
    }
}

/// Overwrite `slot` only when `incoming` is a non-empty `Some`.
fn merge_opt(slot: &mut Option<String>, incoming: Option<String>) {
    if let Some(v) = incoming
        && !v.trim().is_empty()
    {
        *slot = Some(v);
    }
}

/// Union relationships by `(target_id, relation)`; later wins on collision.
pub(crate) fn union_relationships(target: &mut Vec<Relationship>, incoming: Vec<Relationship>) {
    for rel in incoming {
        if let Some(existing) = target
            .iter_mut()
            .find(|e| e.target_id == rel.target_id && e.relation == rel.relation)
        {
            *existing = rel;
        } else {
            target.push(rel);
        }
    }
}

/// Derive a stable id from a character with an empty id.
pub(super) fn derive_id(c: &Character) -> String {
    let from_jp = crate::workspace::slugify(&c.jp_name);
    if !from_jp.is_empty() {
        return from_jp;
    }
    let from_translation = crate::workspace::slugify(&c.translated_name);
    if !from_translation.is_empty() {
        return from_translation;
    }
    // Last resort: deterministic hash so two distinct unnamed entries don't collide.
    format!(
        "char-{:08x}",
        fnv1a(&format!("{}|{}", c.jp_name, c.translated_name))
    )
}

/// Tiny FNV-1a hash for fallback id derivation (no external dep).
fn fnv1a(s: &str) -> u32 {
    let mut hash: u32 = 0x811c9dc5;
    for b in s.bytes() {
        hash ^= b as u32;
        hash = hash.wrapping_mul(0x0100_0193);
    }
    hash
}

/// Substring match in either direction, so the query 「朱夏ちゃん」 still finds the
/// entry stored as 朱夏. The reverse direction requires the stored form to be more
/// than one ASCII char, or single-letter ids would match almost any query.
pub(crate) fn contains_either(hay: &str, needle: &str) -> bool {
    if hay.is_empty() || needle.is_empty() {
        return false;
    }
    if hay.contains(needle) {
        return true;
    }
    (hay.chars().count() >= 2 || !hay.is_ascii()) && needle.contains(hay)
}

/// Auto-merge an incoming entry into `target`: keep the longer JP surface form as
/// the canonical `jp_name`, record the other as an alias, then fold the remaining
/// fields and relationships. Alias bookkeeping is kept out of `merge_into` so a
/// Lexicon edit (which passes empty aliases) never clobbers existing aliases.
pub(super) fn absorb(target: &mut Character, incoming: Character) {
    let inc_jp = incoming.jp_name.trim().to_string();
    let inc_len = norm_name(&inc_jp).chars().count();
    let cur_len = norm_name(&target.jp_name).chars().count();
    let differ = !inc_jp.is_empty() && norm_name(&inc_jp) != norm_name(&target.jp_name);
    let inc_shorter = differ && inc_len < cur_len;
    if differ {
        if inc_len > cur_len {
            // Incoming is the fuller name — adopt it as canonical, then demote the
            // old form to an alias (set jp_name first, or record_alias rejects it
            // as equal to the canonical name).
            let old = target.jp_name.clone();
            target.jp_name = inc_jp;
            record_alias(target, &old);
        } else {
            record_alias(target, &inc_jp);
        }
    }
    for a in &incoming.aliases {
        record_alias(target, a);
    }
    // Delegate the non-name fields; blank the name forms so merge_into leaves the
    // canonical jp_name we just chose untouched.
    let mut rest = incoming;
    rest.jp_name = String::new();
    rest.aliases = Vec::new();
    if inc_shorter {
        // A shorter variant's Thai must not overwrite the canonical entry's Thai.
        rest.translated_name = String::new();
    }
    merge_into(target, rest);
    // Canonical name must never also sit in aliases.
    let canon = norm_name(&target.jp_name);
    target.aliases.retain(|a| norm_name(a) != canon);
}

/// Fill only the empty/None fields of `target` from `src` (survivor-wins), keeping
/// the earliest `first_seen_chapter`. Used by [`merge`] where `target` is canonical.
pub(crate) fn fill_from(target: &mut Character, src: &Character) {
    if target.translated_name.trim().is_empty() && !src.translated_name.trim().is_empty() {
        target.translated_name = src.translated_name.clone();
    }
    fill_opt(&mut target.romaji, &src.romaji);
    fill_opt(&mut target.gender, &src.gender);
    fill_opt(&mut target.honorific, &src.honorific);
    fill_opt(&mut target.speech_style, &src.speech_style);
    fill_opt(&mut target.notes, &src.notes);
    target.first_seen_chapter = match (target.first_seen_chapter, src.first_seen_chapter) {
        (Some(a), Some(b)) => Some(a.min(b)),
        (None, b) => b,
        (a, None) => a,
    };
    target.memory.merge_from(&src.memory);
}

/// Set `slot` from `src` only when `slot` is empty/None and `src` is non-empty.
fn fill_opt(slot: &mut Option<String>, src: &Option<String>) {
    let empty = slot.as_deref().map(|s| s.trim().is_empty()).unwrap_or(true);
    if empty
        && let Some(v) = src
        && !v.trim().is_empty()
    {
        *slot = Some(v.clone());
    }
}

/// Record `name` as an alias of `c` if it is non-empty, not the canonical jp_name,
/// and not already present (all compared with spacing normalized away).
pub(crate) fn record_alias(c: &mut Character, name: &str) {
    let n = name.trim();
    if n.is_empty() {
        return;
    }
    let key = norm_name(n);
    if key.is_empty() || key == norm_name(&c.jp_name) {
        return;
    }
    if c.aliases.iter().any(|a| norm_name(a) == key) {
        return;
    }
    c.aliases.push(n.to_string());
}

/// Append curator-supplied lore lines to `target` notes without clobbering.
/// Lines already present (whitespace-insensitive) are skipped; `Register:`
/// marker lines already on the entry are never duplicated or flipped — a
/// digest may only add a missing marker. Empty input is a no-op.
pub(crate) fn curator_append_notes(target: &mut Character, extra: &str) {
    let extra = extra.trim();
    if extra.is_empty() {
        return;
    }
    let current: &str = target.notes.as_deref().unwrap_or_default();
    let mut lines: Vec<String> = current
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(str::to_string)
        .collect();
    for line in extra.lines().map(str::trim).filter(|l| !l.is_empty()) {
        if line.to_lowercase().starts_with("register:")
            && lines
                .iter()
                .any(|l| l.to_lowercase().starts_with("register:"))
        {
            continue;
        }
        if !lines.iter().any(|l| l == line) {
            lines.push(line.to_string());
        }
    }
    target.notes = if lines.is_empty() {
        None
    } else {
        Some(lines.join("\n"))
    };
}

/// Drop self-loops and `(target_id, relation)` duplicates after a repoint.
pub(super) fn dedup_relationships(c: &mut Character) {
    let id = c.id.clone();
    let mut seen: Vec<(String, String)> = Vec::new();
    c.relationships.retain(|r| {
        if r.target_id == id {
            return false;
        }
        let key = (r.target_id.clone(), r.relation.clone());
        if seen.contains(&key) {
            false
        } else {
            seen.push(key);
            true
        }
    });
}

/// Layer 1b: index of an existing entry whose `jp_name` or an alias is the same
/// written form as `incoming_jp` (spacing normalized). Identical surface forms can
/// never be two different characters, so the caller auto-merges on a hit.
pub(super) fn find_exact(chars: &[Character], incoming_jp: &str) -> Option<usize> {
    let target = norm_name(incoming_jp);
    if target.is_empty() {
        return None;
    }
    chars.iter().position(|e| {
        norm_name(&e.jp_name) == target || e.aliases.iter().any(|a| norm_name(a) == target)
    })
}

/// Layer 2: indices of existing entries that form a JA `surname + given` pair with
/// `inc` — the shorter name is a suffix of the longer (a surname was prepended) AND
/// the shorter's romaji is a token of the longer's. The caller auto-merges only when
/// exactly one entry qualifies; ≥2 is ambiguous and downgraded to suggest-only.
pub(super) fn suffix_candidates(chars: &[Character], inc: &Character) -> Vec<usize> {
    let mut out = Vec::new();
    for (i, e) in chars.iter().enumerate() {
        let inc_len = norm_name(&inc.jp_name).chars().count();
        let e_len = norm_name(&e.jp_name).chars().count();
        let (short, long, short_r, long_r) = if inc_len < e_len {
            (&inc.jp_name, &e.jp_name, &inc.romaji, &e.romaji)
        } else {
            (&e.jp_name, &inc.jp_name, &e.romaji, &inc.romaji)
        };
        if is_given_suffix(short, long)
            && let (Some(sr), Some(lr)) = (short_r.as_deref(), long_r.as_deref())
            && romaji_corroborates(sr, lr)
        {
            out.push(i);
        }
    }
    out
}

/// Layer 3: indices of existing entries that share BOTH reading channels (normalized
/// romaji and Thai) with `inc` but have no surface overlap — likely the same person
/// under different kanji (みや vs 未夜), but possibly a homophone, so never auto-merged.
pub(super) fn reading_candidates(chars: &[Character], inc: &Character) -> Vec<usize> {
    let inc_r = inc
        .romaji
        .as_deref()
        .map(norm_romaji)
        .filter(|s| !s.is_empty());
    let inc_t = norm_name(&inc.translated_name);
    let (Some(inc_r), false) = (inc_r, inc_t.is_empty()) else {
        return Vec::new();
    };
    chars
        .iter()
        .enumerate()
        .filter(|(_, e)| {
            e.romaji.as_deref().map(norm_romaji).as_deref() == Some(inc_r.as_str())
                && norm_name(&e.translated_name) == inc_t
                && norm_name(&e.jp_name) != norm_name(&inc.jp_name)
        })
        .map(|(i, _)| i)
        .collect()
}

/// True when `short` is `long` with a surname prepended: a strict, non-empty suffix
/// after collapsing spacing (有月勇 ⊃ 勇, 源道寺朝華 ⊃ 朝華).
fn is_given_suffix(short: &str, long: &str) -> bool {
    let s = norm_name(short);
    let l = norm_name(long);
    !s.is_empty() && s.len() < l.len() && l.ends_with(&s)
}

/// True when the shorter name's romaji appears as a whole token of the longer's,
/// e.g. "Yuu" within "Aritsuki Yuu". Requiring a token (not a substring) avoids
/// fusing distinct readings like Yuu vs Daiyuu.
fn romaji_corroborates(short_romaji: &str, long_romaji: &str) -> bool {
    let s = norm_romaji(short_romaji);
    !s.is_empty() && romaji_tokens(long_romaji).contains(&s)
}

/// Split romaji into normalized tokens on whitespace/hyphen/period.
fn romaji_tokens(s: &str) -> Vec<String> {
    s.split(|c: char| c.is_whitespace() || c == '-' || c == '.')
        .map(norm_romaji)
        .filter(|t| !t.is_empty())
        .collect()
}

/// Normalize romaji for loose comparison: lowercase, drop spacing/punctuation, fold
/// long-vowel macrons to doubled vowels (ū→uu, ō→ou).
pub(crate) fn norm_romaji(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.trim().chars() {
        match ch {
            ' ' | '\t' | '-' | '.' | '\'' | '_' | '・' => {}
            'ā' | 'Ā' => out.push_str("aa"),
            'ī' | 'Ī' => out.push_str("ii"),
            'ū' | 'Ū' => out.push_str("uu"),
            'ē' | 'Ē' => out.push_str("ee"),
            'ō' | 'Ō' => out.push_str("ou"),
            c => out.extend(c.to_lowercase()),
        }
    }
    out
}

/// Collapse spacing so "有月 勇" / "有月-勇" / "有月勇" compare equal.
pub(super) fn norm_name(s: &str) -> String {
    s.chars()
        .filter(|c| !c.is_whitespace() && *c != '-' && *c != '・')
        .collect()
}

/// Address register of one persona (Du or Sie), parsed from the free-text
/// CHARACTERS.md fields — an explicit `Register: Du` / `Register: Sie`
/// marker wins, `siezt`/`duzt` style synonyms count as the same rule.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PersonaRegister {
    Du,
    Sie,
}

impl PersonaRegister {
    pub fn as_str(self) -> &'static str {
        match self {
            PersonaRegister::Du => "Du",
            PersonaRegister::Sie => "Sie",
        }
    }
}

const REGISTER_SIE_MARKERS: &[&str] = &[
    "siezt",
    "sie-register",
    "sie register",
    "formal sie",
    "register: sie",
    "register: formal",
    "ansprache: sie",
    "per sie",
    "spricht sie",
];

const REGISTER_DU_MARKERS: &[&str] = &[
    "duzt",
    "du-register",
    "du register",
    "informal du",
    "register: du",
    "register: informal",
    "ansprache: du",
    "per du",
    "spricht du",
];

/// True when free text claims formal Sie address (single source of truth for
/// the marker set the audit guard enforces).
pub fn text_claims_formal(text: &str) -> bool {
    let lower = text.to_lowercase();
    REGISTER_SIE_MARKERS.iter().any(|m| lower.contains(m))
}

/// True when free text claims informal du address (single source of truth
/// for the marker set the audit guard enforces).
pub fn text_claims_informal(text: &str) -> bool {
    let lower = text.to_lowercase();
    REGISTER_DU_MARKERS.iter().any(|m| lower.contains(m))
}

/// The register rule one free-text field carries, if it carries exactly one.
pub fn register_hint(text: &str) -> Option<PersonaRegister> {
    match (text_claims_formal(text), text_claims_informal(text)) {
        (true, false) => Some(PersonaRegister::Sie),
        (false, true) => Some(PersonaRegister::Du),
        _ => None,
    }
}

/// Persona-level rule: first rule found across `speech_style`, `honorific`,
/// `notes` (in that order). No schema change was needed: the explicit
/// `Register: Du|Sie` marker is parsed from the same fields.
pub fn persona_register(c: &Character) -> Option<PersonaRegister> {
    [
        c.speech_style.as_deref(),
        c.honorific.as_deref(),
        c.notes.as_deref(),
    ]
    .into_iter()
    .flatten()
    .find_map(register_hint)
}

/// Relationship-level rule: the register the bearer of `c` uses toward
/// `addressee_id`, parsed from the matching `relation` text.
pub fn relationship_register(c: &Character, addressee_id: &str) -> Option<PersonaRegister> {
    c.relationships
        .iter()
        .find(|r| r.target_id == addressee_id)
        .and_then(|r| register_hint(&r.relation))
}

/// Register expected for dialogue between `speaker` and `addressee`: the
/// speaker's directed relationship entry first, then the speaker's persona
/// default, then the addressee's persona default.
pub fn expected_register(
    speaker: Option<&Character>,
    addressee: Option<&Character>,
) -> Option<PersonaRegister> {
    if let (Some(from), Some(to)) = (speaker, addressee)
        && let Some(rule) = relationship_register(from, &to.id)
    {
        return Some(rule);
    }
    if let Some(from) = speaker
        && let Some(rule) = persona_register(from)
    {
        return Some(rule);
    }
    addressee.and_then(persona_register)
}

#[path = "match/tests.rs"]
#[cfg(test)]
mod tests;
