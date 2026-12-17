//! Paragraph-first, sentence-fallback chunking with protected atoms.
//!
//! `atomize` splits markdown into protected spans (never split internally:
//! fenced code, links, inline code, emphasis, ruby) and plain text;
//! `group_paragraphs` rejoins them; paragraphs are greedily packed up to
//! `target`, and any paragraph over `hard_cap` is split on sentence boundaries
//! that never fall inside a protected atom.

use once_cell::sync::Lazy;
use regex::Regex;

use crate::agents::tokenize::{detect_script_profile, estimate_tokens_for, script_weight};
use crate::model::{LanguageProfile, ScriptClass};

/// How a chunk starts relative to its predecessor: plain continuation, at a
/// structural break (scene divider / standalone illustration heads the
/// chunk), or at a deterministic narrative signal (see `chunk::signals`).
/// Pure metadata — never part of the chunk text or the resume hash, so
/// existing committed chunks keep matching on resume.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ChunkStart {
    #[default]
    Continuation,
    StructuralBreak,
    NarrativeBreak(NarrativeSignal),
}

impl ChunkStart {
    /// True when this chunk opens a new scene/POV: the previous chunk's
    /// continuity tail must not anchor it (C12).
    pub fn is_break(self) -> bool {
        !matches!(self, Self::Continuation)
    }

    /// Stable telemetry label; `None` for a plain continuation.
    pub fn label(self) -> Option<&'static str> {
        match self {
            Self::Continuation => None,
            Self::StructuralBreak => Some("structural_break"),
            Self::NarrativeBreak(signal) => Some(signal.label()),
        }
    }
}

/// A deterministic narrative boundary detected between two prose paragraphs
/// (roadmap 5.7; heuristics in `chunk::signals`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NarrativeSignal {
    PovChange,
    SpeakerChange,
    LocationChange,
}

impl NarrativeSignal {
    /// Stable telemetry label.
    pub fn label(self) -> &'static str {
        match self {
            Self::PovChange => "pov_change",
            Self::SpeakerChange => "speaker_change",
            Self::LocationChange => "location_change",
        }
    }
}

/// One unit of work handed to the Translator.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Chunk {
    pub index: usize,
    pub text: String,
    pub est_tokens: usize,
    pub start: ChunkStart,
}

/// An atom is either free-flowing plain text (splittable) or a protected span
/// that must travel as one indivisible unit.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Atom {
    Plain(String),
    Protected(String),
}

/// Split chapter markdown into chunks. `target` is the soft budget; `hard_cap`
/// forces oversized paragraphs through sentence/plain-text fallback splitting.
pub fn chunk_chapter(md: &str, target: usize, hard_cap: usize) -> Vec<Chunk> {
    let profile = detect_script_profile(md);
    chunk_chapter_with_profile(md, target, hard_cap, &profile)
}

/// [`chunk_chapter`] under an explicit source-language profile (U10):
/// sentence terminators, closers, quotes, narrative-signal patterns and
/// token weights all come from `profile`. Callers that know the source
/// code pass `profile_for(source_code)`; [`chunk_chapter`] detects the
/// dominant script instead.
pub fn chunk_chapter_with_profile(
    md: &str,
    target: usize,
    hard_cap: usize,
    profile: &LanguageProfile,
) -> Vec<Chunk> {
    // A soft target above the cap would pack chunks past it (and the
    // shape rule below could return one whole), so the cap wins. Callers
    // that pass target <= hard_cap — the norm — are unaffected.
    let target = target.min(hard_cap);
    let atoms = atomize(md);
    let paragraphs = group_paragraphs(&atoms);
    // Pass-1 shape rule, counted before over-cap splitting: chapter shape, not
    // how oversized units were cut, decides.
    let paragraph_count = paragraphs.len();

    // Break over-cap paragraphs before packing.
    let mut units: Vec<String> = Vec::new();
    for para in paragraphs {
        if estimate_tokens_for(&para, profile) > hard_cap {
            for piece in split_sentences_capped(&para, target, hard_cap, profile) {
                if piece.trim().is_empty() {
                    continue;
                }
                // No sentence break: force under the cap.
                if estimate_tokens_for(&piece, profile) > hard_cap {
                    units.extend(hard_split_unit(&piece, hard_cap, profile));
                } else {
                    units.push(piece);
                }
            }
        } else {
            units.push(para);
        }
    }

    // Anti-fragmentation: a short chapter must never become several API
    // roundtrips. Chapters with at most 2200 estimated tokens or at most 6
    // paragraphs always yield exactly one chunk; beyond that, if everything
    // fits within `target` the scene markers ride along inside the single
    // chunk, and without any structural break even a chapter up to `hard_cap`
    // stays whole. Only above that does the pack/break logic below apply.
    // Every shape arm is capped by `hard_cap`: ≤6 giant paragraphs must not
    // ride out as one chunk far past the cap the caller asked to enforce.
    // Deterministic narrative signals (5.7) between consecutive prose units:
    // computed once over the packed units, consulted by the shape rule and
    // the packing loop below. Pure text functions — see `chunk::signals`.
    let signals = signals::signals_before_units(&units, profile);
    let counts: Vec<usize> = units
        .iter()
        .map(|u| estimate_tokens_for(u, profile))
        .collect();
    let total: usize = counts.iter().sum();
    if total <= 2200.min(hard_cap)
        || (paragraph_count <= 6 && total <= hard_cap)
        || total <= target
        || (total <= hard_cap
            && !units.iter().any(|u| is_structural_break(u))
            && !signals.iter().any(Option::is_some))
    {
        let mut chunks: Vec<Chunk> = Vec::new();
        push_chunk(
            &mut chunks,
            units.join("\n\n"),
            ChunkStart::Continuation,
            profile,
        );
        return chunks;
    }

    // Greedy pack, never exceeding `target` unless a lone unit is itself larger.
    let mut chunks: Vec<Chunk> = Vec::new();
    let mut current = String::new();
    let mut current_tokens = 0usize;
    // Start kind of `current`: set when a structural marker or a narrative
    // signal opens it, reset on every size-driven flush.
    let mut current_start = ChunkStart::Continuation;
    // Whether `current` holds any real prose yet, or only structural-break markers.
    // A break boundary only splits once prose has accumulated, so a run of breaks
    // (e.g. `---` / `＊` / `---`) collapses into one boundary at the head of the
    // next chunk instead of each marker forming its own marker-only chunk.
    let mut has_prose = false;

    let append = |current: &mut String, current_tokens: &mut usize, unit: &str, t: usize| {
        if current.is_empty() {
            current.push_str(unit);
        } else {
            current.push_str("\n\n");
            current.push_str(unit);
        }
        *current_tokens += t;
    };

    for (i, (unit, &unit_tokens)) in units.into_iter().zip(&counts).enumerate() {
        // Scene dividers (`---`, `＊`, symbol lines) and standalone illustrations mark
        // a section/POV boundary: break here so a new perspective never shares a chunk
        // with the previous one. The marker(s) ride at the head of the next chunk.
        if is_structural_break(&unit) {
            if has_prose {
                push_chunk(
                    &mut chunks,
                    std::mem::take(&mut current),
                    current_start,
                    profile,
                );
                current_tokens = 0;
                has_prose = false;
            }
            // The marker heads the next chunk (also when the previous unit
            // was just size-flushed): that chunk opens at a structural break.
            current_start = ChunkStart::StructuralBreak;
            append(&mut current, &mut current_tokens, &unit, unit_tokens);
            continue;
        }

        // Prose. While `current` is empty or only break markers, glue this prose on
        // (the markers belong with the scene they introduce) and mark it prose.
        if !has_prose {
            // Fresh chunk after an exact size flush: a narrative signal
            // before this paragraph still opens it (only when no structural
            // marker already claimed the head), instead of degrading to a
            // plain continuation that would leak the previous POV's tail.
            if current.is_empty()
                && matches!(current_start, ChunkStart::Continuation)
                && let Some(signal) = signals[i]
            {
                current_start = ChunkStart::NarrativeBreak(signal);
            }
            append(&mut current, &mut current_tokens, &unit, unit_tokens);
            has_prose = true;
            if current_tokens >= target {
                push_chunk(
                    &mut chunks,
                    std::mem::take(&mut current),
                    current_start,
                    profile,
                );
                current_tokens = 0;
                has_prose = false;
                current_start = ChunkStart::Continuation;
            }
            continue;
        }

        // Narrative signal before this paragraph (POV/speaker/location change
        // without an explicit divider): it opens a fresh chunk exactly like a
        // structural break, but the paragraph itself heads the new chunk.
        if let Some(signal) = signals[i] {
            push_chunk(
                &mut chunks,
                std::mem::take(&mut current),
                current_start,
                profile,
            );
            current = unit;
            current_tokens = unit_tokens;
            current_start = ChunkStart::NarrativeBreak(signal);
            if current_tokens >= target {
                push_chunk(
                    &mut chunks,
                    std::mem::take(&mut current),
                    current_start,
                    profile,
                );
                current_tokens = 0;
                has_prose = false;
                current_start = ChunkStart::Continuation;
            }
            continue;
        }

        if current_tokens + unit_tokens > target {
            push_chunk(
                &mut chunks,
                std::mem::take(&mut current),
                current_start,
                profile,
            );
            current = unit;
            current_tokens = unit_tokens;
            current_start = ChunkStart::Continuation;
            if current_tokens >= target {
                push_chunk(
                    &mut chunks,
                    std::mem::take(&mut current),
                    current_start,
                    profile,
                );
                current_tokens = 0;
                has_prose = false;
            }
        } else {
            append(&mut current, &mut current_tokens, &unit, unit_tokens);
        }
    }

    if has_prose {
        push_chunk(
            &mut chunks,
            std::mem::take(&mut current),
            current_start,
            profile,
        );
    } else if !current.trim().is_empty() {
        // Trailing break-only markers (a chapter ending on `---`): attach to the last
        // chunk to keep their position instead of emitting a prose-less chunk.
        match chunks.last_mut() {
            Some(last) => {
                last.text.push_str("\n\n");
                last.text.push_str(current.trim());
                last.est_tokens = estimate_tokens_for(&last.text, profile);
            }
            None => push_chunk(&mut chunks, current, current_start, profile),
        }
    }

    chunks
}

/// A structural break that should start a fresh chunk: a text scene divider or a
/// standalone illustration. Light novels place an inserted illustration at a
/// scene/section boundary, and some books use an ornament *image* as the divider
/// itself — both align with the POV/perspective boundaries we chunk on.
fn is_structural_break(unit: &str) -> bool {
    is_scene_divider(unit) || is_standalone_image(unit)
}

/// True when the whole unit is a single Markdown image and nothing else (the cleanse
/// emits illustration lines as `![Illustration](…)`).
fn is_standalone_image(unit: &str) -> bool {
    IMAGE_ONLY_LINE.is_match(unit.trim())
}

static IMAGE_ONLY_LINE: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"^!\[[^\]]*\]\([^)]*\)$").expect("image-only regex is valid"));

/// A scene-divider unit: a line built only of divider glyphs. Matches the cleanse
/// output `---`, plus asterisk/symbol dividers (`＊`, `* * *`, `◇◇◇`) that pass
/// through from source. A lone ASCII `-`/`*`/`_` is ignored (likely stray markup);
/// a fullwidth/symbol glyph or a run of 3+ ASCII marks qualifies.
fn is_scene_divider(unit: &str) -> bool {
    let glyphs: String = unit.trim().chars().filter(|c| !c.is_whitespace()).collect();
    if glyphs.is_empty() {
        return false;
    }
    let is_div_glyph = |c: char| {
        matches!(
            c,
            '-' | '*' | '_' | '—' | '―' | '─' | '＊' | '※' | '◇' | '◆' | '☆' | '★' | '・'
        )
    };
    if !glyphs.chars().all(is_div_glyph) {
        return false;
    }
    let has_symbol = glyphs.chars().any(|c| !matches!(c, '-' | '*' | '_'));
    has_symbol || glyphs.chars().count() >= 3
}

fn push_chunk(chunks: &mut Vec<Chunk>, text: String, start: ChunkStart, profile: &LanguageProfile) {
    let text = text.trim().to_string();
    if text.is_empty() {
        return;
    }
    let index = chunks.len();
    // Recompute tokens from the trimmed text so the figure matches the payload.
    let est_tokens = estimate_tokens_for(&text, profile);
    chunks.push(Chunk {
        index,
        text,
        est_tokens,
        start,
    });
}

/// Split markdown into protected/plain atoms in priority order.
fn atomize(md: &str) -> Vec<Atom> {
    let bytes = md.as_bytes();
    let len = bytes.len();
    let mut atoms: Vec<Atom> = Vec::new();
    let mut plain = String::new();
    let mut i = 0usize;

    while i < len {
        if let Some(end) = match_protected(md, i) {
            if !plain.is_empty() {
                atoms.push(Atom::Plain(std::mem::take(&mut plain)));
            }
            atoms.push(Atom::Protected(md[i..end].to_string()));
            i = end;
            continue;
        }

        let Some(ch) = md[i..].chars().next() else {
            break;
        };
        plain.push(ch);
        i += ch.len_utf8();
    }

    if !plain.is_empty() {
        atoms.push(Atom::Plain(plain));
    }
    atoms
}

/// Return the end offset for a protected span starting at `start`.
fn match_protected(md: &str, start: usize) -> Option<usize> {
    let rest = &md[start..];
    let bytes = rest.as_bytes();

    if rest.starts_with("```")
        && let Some(end) = match_fenced_code(rest)
    {
        return Some(start + end);
    }

    if rest.starts_with("![")
        && let Some(end) = match_link(rest, 2)
    {
        return Some(start + end);
    }
    if !bytes.is_empty()
        && bytes[0] == b'['
        && let Some(end) = match_link(rest, 1)
    {
        return Some(start + end);
    }

    if !bytes.is_empty()
        && bytes[0] == b'`'
        && let Some(end) = match_inline_code(rest)
    {
        return Some(start + end);
    }

    for delim in ["**", "__", "*", "_"] {
        if rest.starts_with(delim)
            && let Some(end) = match_emphasis(rest, delim)
        {
            return Some(start + end);
        }
    }

    // Ruby with base marker: ｜漢字《かんじ》 (fullwidth U+FF5C or ASCII '|').
    if (rest.starts_with('｜') || rest.starts_with('|'))
        && let Some(end) = match_ruby_with_base(rest)
    {
        return Some(start + end);
    }
    if rest.starts_with('《')
        && let Some(end) = match_bracketed(rest, '《', '》')
    {
        return Some(start + end);
    }

    None
}

/// Match a fenced code block, treating an unterminated fence as end-of-string.
fn match_fenced_code(rest: &str) -> Option<usize> {
    let fence_len = rest.bytes().take_while(|&b| b == b'`').count();
    if fence_len < 3 {
        return None;
    }
    let fence: String = "`".repeat(fence_len);

    let after_open_line = match rest.find('\n') {
        Some(nl) => nl + 1,
        None => return Some(rest.len()), // opening fence with no newline: whole thing
    };

    let mut offset = after_open_line;
    let tail = &rest[after_open_line..];
    for line in tail.split_inclusive('\n') {
        let trimmed = line.trim_start();
        if trimmed.starts_with(&fence) {
            return Some(offset + line.len());
        }
        offset += line.len();
    }
    Some(rest.len()) // unterminated
}

/// Match a markdown link/image; `lead` is `[` or `![` length. Tracks nested
/// brackets and stops the URL at the first unescaped `)`.
fn match_link(rest: &str, lead: usize) -> Option<usize> {
    let b = rest.as_bytes();
    if lead == 0 || lead > b.len() || b[lead - 1] != b'[' {
        return None;
    }
    let mut i = lead;
    let mut depth = 1i32;
    while i < b.len() {
        match b[i] {
            b'\\' => i += 2,
            b'[' => {
                depth += 1;
                i += 1;
            }
            b']' => {
                depth -= 1;
                i += 1;
                if depth == 0 {
                    break;
                }
            }
            b'\n' => return None, // links don't span blank structure
            _ => i += 1,
        }
    }
    if depth != 0 {
        return None;
    }
    if i >= b.len() || b[i] != b'(' {
        return None;
    }
    i += 1;
    while i < b.len() {
        match b[i] {
            b'\\' => i += 2,
            b')' => {
                i += 1;
                return Some(i);
            }
            b'\n' => return None,
            _ => i += 1,
        }
    }
    None
}

/// Match inline code: N backticks, content, then a run of exactly N backticks.
fn match_inline_code(rest: &str) -> Option<usize> {
    let b = rest.as_bytes();
    let ticks = b.iter().take_while(|&&c| c == b'`').count();
    if ticks == 0 {
        return None;
    }
    let close: String = "`".repeat(ticks);
    let after = ticks;
    if let Some(rel) = rest[after..].find(&close) {
        return Some(after + rel + ticks);
    }
    None
}

/// Match a non-empty emphasis span that closes before a paragraph break.
fn match_emphasis(rest: &str, delim: &str) -> Option<usize> {
    let dl = delim.len();
    if rest.len() <= dl {
        return None;
    }
    let body = &rest[dl..];
    // Empty body (e.g. `****`) isn't emphasis — leave it to plain.
    if body.starts_with(delim) {
        return None;
    }
    // Don't let an emphasis span swallow a paragraph break.
    let search_limit = body.find("\n\n").unwrap_or(body.len());
    let window = &body[..search_limit];
    let close_rel = window.find(delim)?;
    if close_rel == 0 {
        return None;
    }
    Some(dl + close_rel + dl)
}

/// Match `｜base《reading》` (or `|base《reading》`): base run up to `《`, then the bracketed reading.
fn match_ruby_with_base(rest: &str) -> Option<usize> {
    let mut chars = rest.char_indices();
    let (_, bar) = chars.next()?;
    if bar != '｜' && bar != '|' {
        return None;
    }
    // Require at least one base char between the bar and 《.
    let mut saw_base = false;
    for (idx, c) in chars {
        if c == '《' {
            if !saw_base {
                return None;
            }
            let bracket = match_bracketed(&rest[idx..], '《', '》')?;
            return Some(idx + bracket);
        }
        if c == '\n' {
            return None;
        }
        saw_base = true;
    }
    None
}

/// Match an `open … close` bracketed span (no nesting; stops at a newline).
fn match_bracketed(rest: &str, open: char, close: char) -> Option<usize> {
    let mut chars = rest.char_indices();
    let (_, first) = chars.next()?;
    if first != open {
        return None;
    }
    for (idx, c) in chars {
        if c == '\n' {
            return None;
        }
        if c == close {
            return Some(idx + c.len_utf8());
        }
    }
    None
}

/// Reassemble atoms into paragraphs; protected atoms never create boundaries.
fn group_paragraphs(atoms: &[Atom]) -> Vec<String> {
    let mut paragraphs: Vec<String> = Vec::new();
    let mut current = String::new();

    let flush = |current: &mut String, paragraphs: &mut Vec<String>| {
        let trimmed = current.trim();
        if !trimmed.is_empty() {
            paragraphs.push(trimmed.to_string());
        }
        current.clear();
    };

    for atom in atoms {
        match atom {
            Atom::Protected(s) => current.push_str(s),
            Atom::Plain(s) => {
                // Keep text before a blank line glued to any preceding protected atom.
                let mut segment = s.as_str();
                while let Some(pos) = find_blank_line(segment) {
                    let (head, tail) = segment.split_at(pos.0);
                    current.push_str(head);
                    flush(&mut current, &mut paragraphs);
                    segment = &tail[pos.1..];
                }
                current.push_str(segment);
            }
        }
    }
    flush(&mut current, &mut paragraphs);
    paragraphs
}

/// Find the first blank-line run: `(first_newline_byte, bytes_to_skip)`.
fn find_blank_line(s: &str) -> Option<(usize, usize)> {
    let b = s.as_bytes();
    let mut i = 0usize;
    while i < b.len() {
        if b[i] == b'\n' {
            // \r counts as skippable padding within the run.
            let run_start = i;
            let mut j = i;
            let mut newlines = 0usize;
            while j < b.len() && (b[j] == b'\n' || b[j] == b'\r') {
                if b[j] == b'\n' {
                    newlines += 1;
                }
                j += 1;
            }
            if newlines >= 2 {
                return Some((run_start, j - run_start));
            }
            i = j;
        } else {
            i += 1;
        }
    }
    None
}

/// Split an oversized paragraph on sentence boundaries before hard fallback.
fn split_sentences_capped(
    para: &str,
    target: usize,
    hard_cap: usize,
    profile: &LanguageProfile,
) -> Vec<String> {
    let sentences = split_into_sentences(para, profile);

    let mut out: Vec<String> = Vec::new();
    let mut current = String::new();
    let mut current_tokens = 0usize;

    for sentence in sentences {
        let s_tokens = estimate_tokens_for(&sentence, profile);

        if current.is_empty() {
            current = sentence;
            current_tokens = s_tokens;
            if current_tokens >= hard_cap {
                out.push(std::mem::take(&mut current));
                current_tokens = 0;
            }
            continue;
        }

        if current_tokens + s_tokens > target {
            out.push(std::mem::take(&mut current));
            current = sentence;
            current_tokens = s_tokens;
            if current_tokens >= hard_cap {
                out.push(std::mem::take(&mut current));
                current_tokens = 0;
            }
        } else {
            current.push_str(&sentence);
            current_tokens += s_tokens;
        }
    }

    if !current.is_empty() {
        out.push(current);
    }
    out
}

/// Last-resort split: keep protected atoms whole and cap plain-text runs.
fn hard_split_unit(text: &str, hard_cap: usize, profile: &LanguageProfile) -> Vec<String> {
    let cap = hard_cap.max(1);
    let mut out: Vec<String> = Vec::new();
    let mut current = String::new();
    let mut current_tokens = 0usize;

    let flush = |current: &mut String, current_tokens: &mut usize, out: &mut Vec<String>| {
        let trimmed = current.trim();
        if !trimmed.is_empty() {
            out.push(trimmed.to_string());
        }
        current.clear();
        *current_tokens = 0;
    };

    for atom in atomize(text) {
        let fragments = match atom {
            Atom::Protected(s) => vec![s],
            Atom::Plain(s) if estimate_tokens_for(&s, profile) <= cap => vec![s],
            Atom::Plain(s) => break_plain_capped(&s, cap, profile),
        };
        for frag in fragments {
            let t = estimate_tokens_for(&frag, profile);
            if !current.is_empty() && current_tokens + t > cap {
                flush(&mut current, &mut current_tokens, &mut out);
            }
            current.push_str(&frag);
            current_tokens += t;
            if current_tokens >= cap {
                flush(&mut current, &mut current_tokens, &mut out);
            }
        }
    }
    flush(&mut current, &mut current_tokens, &mut out);
    out
}

/// Break plain text under `cap` (U10/S3), splitting only at safe
/// boundaries: after whitespace, after a profile sentence terminator or
/// closer, or after clause punctuation (`,;:、，；：`). In space-using
/// scripts (everything except CJK kana/han) a run with no safe
/// boundary yet is inside one word:
/// it rides whole past the cap instead of being cut mid-word, and
/// flushes at its closing safe boundary. In no-space scripts the
/// terminator boundaries are preferred the same way, but with none
/// present the cap still cuts at char boundaries (Unicode-safe:
/// never inside a char).
fn break_plain_capped(s: &str, cap: usize, profile: &LanguageProfile) -> Vec<String> {
    let cap = cap.max(1) as f64;
    let spaced = !matches!(profile.script, ScriptClass::CjkKana | ScriptClass::CjkHan);
    let is_safe = |c: char| {
        c.is_whitespace()
            || profile.sentence_terminators.contains(&c)
            || profile.closers.contains(&c)
            || matches!(c, ',' | ';' | ':' | '、' | '，' | '；' | '：')
    };
    let mut out: Vec<String> = Vec::new();
    let mut current = String::new();
    let mut weight = 0.0_f64;
    // Byte offset in `current` just past the most recent safe char.
    let mut last_safe: Option<usize> = None;
    // `weight` over `current[..last_safe]`, so a split recovers the tail
    // weight in O(1) instead of re-summing.
    let mut safe_weight = 0.0_f64;

    for ch in s.chars() {
        let w = f64::from(script_weight(ch));
        if weight + w > cap && !current.is_empty() {
            match last_safe.filter(|&i| i > 0 && i <= current.len()) {
                Some(idx) => {
                    // Carry the tail after the last safe boundary along.
                    let tail = current.split_off(idx);
                    out.push(std::mem::take(&mut current));
                    current = tail;
                    weight -= safe_weight;
                }
                None if spaced => {
                    // Mid-word in a space-using script: keep accumulating
                    // until the word's closing safe boundary (below).
                }
                None => {
                    out.push(std::mem::take(&mut current));
                    weight = 0.0;
                }
            }
            if last_safe.is_some() {
                last_safe = None;
                safe_weight = 0.0;
            }
        }
        current.push(ch);
        weight += w;
        if is_safe(ch) {
            if spaced && weight > cap {
                // The over-cap word ends here: flush it whole.
                out.push(std::mem::take(&mut current));
                weight = 0.0;
                last_safe = None;
                safe_weight = 0.0;
            } else {
                last_safe = Some(current.len());
                safe_weight = weight;
            }
        }
    }
    if !current.trim().is_empty() {
        out.push(current);
    }
    out
}

/// Whether the terminator run in `s[start..term_end]` (plus trailing
/// closers up to `end`) really ends a sentence. Every terminator run
/// except a single ASCII '.' always does; a single '.' does not when it
/// is glued to the next char (decimals `3.5`, `example.com`, inner dots
/// of `e.g.`) or closes a profile abbreviation / initial (`Mr. Smith`,
/// `J. Smith`, `Dr. Weber`). Pure function of the surrounding text —
/// chunking stays deterministic. A glued abbreviation at a true
/// sentence end simply stays packed with the next sentence; the hard
/// cap still bounds it.
fn is_sentence_boundary(
    s: &str,
    start: usize,
    term_end: usize,
    end: usize,
    profile: &LanguageProfile,
) -> bool {
    if &s[start..term_end] != "." {
        return true;
    }
    if let Some(next) = s[end..].chars().next()
        && !next.is_whitespace()
    {
        return false;
    }
    let token: String = s[..start]
        .chars()
        .rev()
        .take_while(|c| c.is_alphabetic())
        .collect::<String>()
        .chars()
        .rev()
        .collect();
    if token.chars().count() == 1 {
        return false;
    }
    !profile
        .abbreviations
        .contains(&token.to_ascii_lowercase().as_str())
}

/// Split on the profile's terminal punctuation without cutting inside
/// protected atoms: a sentence end is a run of profile terminators
/// followed by a run of profile closers.
fn split_into_sentences(para: &str, profile: &LanguageProfile) -> Vec<String> {
    let atoms = atomize(para);
    let mut sentences: Vec<String> = Vec::new();
    let mut current = String::new();

    for atom in &atoms {
        match atom {
            Atom::Protected(s) => current.push_str(s),
            Atom::Plain(s) => {
                let mut last = 0usize;
                let mut it = s.char_indices().peekable();
                while let Some((idx, c)) = it.next() {
                    if !profile.sentence_terminators.contains(&c) {
                        continue;
                    }
                    let mut end = idx + c.len_utf8();
                    while let Some(&(_, p)) = it.peek() {
                        if !profile.sentence_terminators.contains(&p) {
                            break;
                        }
                        end += p.len_utf8();
                        it.next();
                    }
                    let term_end = end;
                    while let Some(&(_, p)) = it.peek() {
                        if !profile.closers.contains(&p) {
                            break;
                        }
                        end += p.len_utf8();
                        it.next();
                    }
                    if is_sentence_boundary(s, idx, term_end, end, profile) {
                        current.push_str(&s[last..end]);
                        sentences.push(std::mem::take(&mut current));
                        last = end;
                    }
                }
                current.push_str(&s[last..]);
            }
        }
    }
    if !current.trim().is_empty() {
        sentences.push(current);
    }
    sentences
}

mod signals;

#[cfg(test)]
mod tests;
