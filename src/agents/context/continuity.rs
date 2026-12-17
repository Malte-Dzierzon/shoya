//! Last-N sentence extraction + data-driven Translator user-message assembly (U2).
//!
//! `last_translated_sentences` returns the previous chunk's tail sentences so the next
//! chunk's prompt keeps tone/pronouns continuous without re-translating them.

use once_cell::sync::Lazy;
use regex::Regex;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use crate::agents::prompts::language::{derived_tag, fill, noted_profile_for};
use crate::model::{
    CanonTier, LanguageProfile, MemoryMeta, Provenance, SourceLanguage, TargetLanguage,
    UserMessageTexts,
};
use crate::workspace::Workspace;

/// Matches machine-only shoya markers embedded in translated Markdown.
static MARKER_RE: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"<!--\s*honya:[^>]*-->").expect("marker regex is valid"));

/// Default sentence terminators/closers for continuity tails (U10/S4):
/// the former global regex sets, now plain char lists scanned manually.
/// Thai `ฯ`/`ๆ` are word-level, so excluded.
const DEFAULT_TERMINATORS: &[char] = &['.', '!', '?', '。', '！', '？', '…'];
const DEFAULT_CLOSERS: &[char] = &['”', '’', '」', '』', '）', '】', ')', ']'];

/// Bounds Thai tails when missing terminators make one "sentence" very long.
const MAX_CONTINUITY_CHARS: usize = 2000;

/// Initial byte window for the bounded tail read. A chapter tail needs only a
/// handful of sentences; the window doubles until it holds enough or the whole
/// file was read.
const TAIL_WINDOW_BYTES: u64 = 8 * 1024;

/// Identity of one translated chapter file at the last tail read. Any write
/// (append, in-place hash replacement, external editor, orchestrator tool)
/// changes length and/or mtime; inode and ctime additionally catch atomic
/// renames and same-length rewrites on unix.
#[derive(Clone, Copy, PartialEq, Eq)]
struct FileStamp {
    len: u64,
    modified: Option<(i64, i64)>,
    inode: u64,
    changed: Option<(i64, i64)>,
}

fn file_stamp(meta: &std::fs::Metadata) -> FileStamp {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        FileStamp {
            len: meta.len(),
            modified: Some((meta.mtime(), meta.mtime_nsec())),
            inode: meta.ino(),
            changed: Some((meta.ctime(), meta.ctime_nsec())),
        }
    }
    #[cfg(not(unix))]
    {
        let modified = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| (d.as_secs() as i64, i64::from(d.subsec_nanos())));
        FileStamp {
            len: meta.len(),
            modified,
            inode: 0,
            changed: None,
        }
    }
}

/// Parsed tail of one chapter file plus the stamp it was parsed from. The
/// sentences are the exact tail of the full file's sentence list: the read
/// starts at a line boundary and sentence splitting is per line, so a suffix
/// parses to a suffix of what the whole file would produce.
#[derive(Clone)]
struct CachedTail {
    stamp: FileStamp,
    sentences: Vec<String>,
    /// The read reached the start of the file, so `sentences` is the whole list.
    complete: bool,
    window: u64,
}

static TAIL_CACHE: Lazy<Mutex<HashMap<PathBuf, CachedTail>>> =
    Lazy::new(|| Mutex::new(HashMap::new()));

/// One bounded read of a chapter file's end.
enum TailRead {
    /// A suffix starting at a line boundary, plus whether it is the whole file.
    Text(String, bool),
    /// The window held no line break, so it contains only part of one line.
    NeedMore,
    /// The file cannot be read as text (missing, I/O error, invalid UTF-8).
    Invalid,
}

async fn read_tail_window(path: &Path, window: u64) -> TailRead {
    use tokio::io::{AsyncReadExt, AsyncSeekExt};
    let Ok(mut file) = tokio::fs::File::open(path).await else {
        return TailRead::Invalid;
    };
    let Ok(meta) = file.metadata().await else {
        return TailRead::Invalid;
    };
    let start = meta.len().saturating_sub(window);
    if start > 0 && file.seek(std::io::SeekFrom::Start(start)).await.is_err() {
        return TailRead::Invalid;
    }
    let mut bytes = Vec::new();
    if file.read_to_end(&mut bytes).await.is_err() {
        return TailRead::Invalid;
    }
    if start == 0 {
        return match String::from_utf8(bytes) {
            Ok(text) => TailRead::Text(text, true),
            Err(_) => TailRead::Invalid,
        };
    }
    // Drop the first, possibly partial, line: everything after the first
    // newline starts on a line boundary and is valid UTF-8 in a text file.
    let Some(nl) = bytes.iter().position(|b| *b == b'\n') else {
        return TailRead::NeedMore;
    };
    match String::from_utf8(bytes[nl + 1..].to_vec()) {
        Ok(text) => TailRead::Text(text, false),
        Err(_) => TailRead::Invalid,
    }
}

/// Last `min(need, total)` sentences of one translated chapter file, served
/// from [`TAIL_CACHE`] while the file stamp is unchanged. A changed file is
/// re-read from its end in a growing window, so a normal chunk costs one small
/// read instead of the whole chapter.
async fn chapter_tail(path: &Path, need: usize) -> Vec<String> {
    if need == 0 {
        return Vec::new();
    }
    let mut window = TAIL_WINDOW_BYTES;
    let mut races = 0u32;
    loop {
        let Ok(meta) = tokio::fs::metadata(path).await else {
            // Missing file reads as an empty chapter (read_translated's default).
            return Vec::new();
        };
        let stamp = file_stamp(&meta);
        let len = meta.len();
        {
            let cache = TAIL_CACHE.lock().expect("tail cache poisoned");
            if let Some(entry) = cache.get(path)
                && entry.stamp == stamp
            {
                if entry.complete || entry.sentences.len() >= need {
                    return entry.sentences.clone();
                }
                window = entry.window.saturating_mul(2).min(len.max(1));
            }
        }
        match read_tail_window(path, window).await {
            TailRead::Text(text, complete) => {
                // A write that lands between stat and read must not be cached
                // under the old stamp; retry a few times, then return uncached.
                let mut raced_out = false;
                if tokio::fs::metadata(path).await.ok().map(|m| file_stamp(&m)) != Some(stamp) {
                    races += 1;
                    if races <= 3 {
                        window = TAIL_WINDOW_BYTES;
                        continue;
                    }
                    raced_out = true;
                }
                let cleaned = MARKER_RE.replace_all(&text, " ");
                let sentences = split_sentences(&cleaned);
                if !raced_out {
                    TAIL_CACHE.lock().expect("tail cache poisoned").insert(
                        path.to_path_buf(),
                        CachedTail {
                            stamp,
                            sentences: sentences.clone(),
                            complete,
                            window,
                        },
                    );
                }
                if complete || sentences.len() >= need {
                    return sentences;
                }
                if window >= len {
                    return sentences;
                }
                window = window.saturating_mul(2).min(len.max(1));
            }
            TailRead::NeedMore => {
                if window >= len {
                    // Whole file is one line without a newline; read it as text.
                    window = len.max(1);
                    continue;
                }
                window = window.saturating_mul(2).min(len.max(1));
            }
            TailRead::Invalid => {
                // Not a readable text chapter: read_translated yields "".
                return Vec::new();
            }
        }
    }
}

/// Return the last `n` non-empty translated sentences ending at `chapter`, walking
/// backward through earlier chapters as needed. Bounded twice: at most `n`
/// sentences AND `MAX_CONTINUITY_CHARS` total.
pub async fn last_translated_sentences(ws: &Workspace, chapter: u32, n: usize) -> Vec<String> {
    if n == 0 || chapter == 0 {
        return Vec::new();
    }

    let mut tail = Vec::with_capacity(n);
    for candidate in (1..=chapter).rev() {
        let missing = n - tail.len();
        let sentences = chapter_tail(&ws.translated(candidate), missing).await;
        let start = sentences.len().saturating_sub(missing);
        let mut older = sentences[start..].to_vec();
        older.append(&mut tail);
        tail = older;
        if tail.len() == n {
            break;
        }
    }

    // Drop old sentences first; clamp one over-long survivor to its newest chars.
    while tail.len() > 1 && joined_chars(&tail) > MAX_CONTINUITY_CHARS {
        tail.remove(0);
    }
    if let Some(last) = tail.last_mut() {
        let count = last.chars().count();
        if count > MAX_CONTINUITY_CHARS {
            *last = last.chars().skip(count - MAX_CONTINUITY_CHARS).collect();
        }
    }
    tail
}

/// Read-only source neighbourhood around one chunk: the previous chunk's tail
/// sentences (pronoun/flow anchor) plus the next chunk's head sentence
/// (direction cue). Neither is ever translated — both only disambiguate the
/// chunk under `<<SOURCE_JP>>`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SourceWindow {
    pub prev_tail: std::sync::Arc<str>,
    pub next_head: std::sync::Arc<str>,
    /// Hierarchical memory mark (Roadmap 5.1): verbatim neighbouring source is
    /// confirmed chunk-tier context, never model speculation.
    pub memory: MemoryMeta,
}

impl Default for SourceWindow {
    fn default() -> Self {
        Self {
            prev_tail: std::sync::Arc::from(""),
            next_head: std::sync::Arc::from(""),
            memory: chunk_memory(),
        }
    }
}

fn chunk_memory() -> MemoryMeta {
    MemoryMeta {
        provenance: Provenance::ConfirmedCanon,
        canon_tier: CanonTier::Chunk,
        ..MemoryMeta::default()
    }
}

impl SourceWindow {
    pub fn new(prev_tail: std::sync::Arc<str>, next_head: std::sync::Arc<str>) -> Self {
        Self {
            prev_tail,
            next_head,
            memory: chunk_memory(),
        }
    }
    #[cfg(test)]
    pub fn empty() -> Self {
        Self::default()
    }

    pub fn memory(&self) -> &MemoryMeta {
        &self.memory
    }

    pub fn is_empty(&self) -> bool {
        self.prev_tail.is_empty() && self.next_head.is_empty()
    }
}

/// Build the [`SourceWindow`] from the neighbouring chunk texts: up to four
/// trailing sentences of `prev_text`, one leading sentence of `next_text`.
/// Plain continuation — identical to [`source_window_at`] with `false`.
pub fn source_window(prev_text: Option<&str>, next_text: Option<&str>) -> SourceWindow {
    source_window_at(prev_text, next_text, false)
}

/// [`source_window`] for a chunk whose [`crate::agents::chunk::ChunkStart`] is
/// known: when the chunk opens at a structural or narrative break (C12), the
/// previous chunk belongs to the previous scene/POV, so its tail must not
/// anchor pronouns/register — `prev_tail` stays empty and only the
/// `next_head` direction cue survives. The caller passes
/// `chunk.start.is_break()`; text-only callers keep the legacy window.
pub fn source_window_at(
    prev_text: Option<&str>,
    next_text: Option<&str>,
    starts_at_break: bool,
) -> SourceWindow {
    source_window_at_with(
        prev_text,
        next_text,
        starts_at_break,
        DEFAULT_TERMINATORS,
        DEFAULT_CLOSERS,
    )
}

/// [`source_window_at`] under a language profile (U10/S4): the
/// neighbouring source sentences split on the profile's terminators
/// and closers instead of the default global sets.
pub fn source_window_at_with_profile(
    prev_text: Option<&str>,
    next_text: Option<&str>,
    starts_at_break: bool,
    profile: &LanguageProfile,
) -> SourceWindow {
    source_window_at_with(
        prev_text,
        next_text,
        starts_at_break,
        profile.sentence_terminators,
        profile.closers,
    )
}

fn source_window_at_with(
    prev_text: Option<&str>,
    next_text: Option<&str>,
    starts_at_break: bool,
    terminators: &[char],
    closers: &[char],
) -> SourceWindow {
    let prev_tail = if starts_at_break {
        String::new()
    } else {
        prev_text
            .map(|t| {
                let sentences = split_sentences_with(t, terminators, closers);
                let start = sentences.len().saturating_sub(4);
                sentences[start..].join("\n")
            })
            .unwrap_or_default()
    };
    let next_head = next_text
        .map(|t| {
            split_sentences_with(t, terminators, closers)
                .into_iter()
                .next()
                .unwrap_or_default()
        })
        .unwrap_or_default();
    SourceWindow {
        prev_tail: std::sync::Arc::from(prev_tail.as_str()),
        next_head: std::sync::Arc::from(next_head.as_str()),
        memory: chunk_memory(),
    }
}

/// Char count of the tail, counting one separator per sentence (the joining newline).
fn joined_chars(tail: &[String]) -> usize {
    tail.iter().map(|s| s.chars().count() + 1).sum()
}

/// Synchronous tail of `last_translated_sentences` over one already-read file:
/// the last `n` sentences of `raw`, markers stripped, bounded like the async
/// original (at most `n` sentences AND `MAX_CONTINUITY_CHARS` total).
pub fn last_translated_sentences_from_text(raw: &str, n: usize) -> Vec<String> {
    last_translated_tail(raw, n, DEFAULT_TERMINATORS, DEFAULT_CLOSERS)
}

/// [`last_translated_sentences_from_text`] under a language profile
/// (U10/S4): sentences split on the profile's terminators/closers.
pub fn last_translated_sentences_from_text_with_profile(
    raw: &str,
    n: usize,
    profile: &LanguageProfile,
) -> Vec<String> {
    last_translated_tail(raw, n, profile.sentence_terminators, profile.closers)
}

fn last_translated_tail(
    raw: &str,
    n: usize,
    terminators: &[char],
    closers: &[char],
) -> Vec<String> {
    if n == 0 {
        return Vec::new();
    }
    let cleaned = MARKER_RE.replace_all(raw, " ");
    let sentences = split_sentences_with(&cleaned, terminators, closers);
    let start = sentences.len().saturating_sub(n);
    let mut tail = sentences[start..].to_vec();
    while tail.len() > 1 && joined_chars(&tail) > MAX_CONTINUITY_CHARS {
        tail.remove(0);
    }
    if let Some(last) = tail.last_mut() {
        let count = last.chars().count();
        if count > MAX_CONTINUITY_CHARS {
            *last = last.chars().skip(count - MAX_CONTINUITY_CHARS).collect();
        }
    }
    tail
}

/// Split text into trimmed non-empty sentences on terminal punctuation
/// and line breaks, under the default global terminator/closer sets.
fn split_sentences(text: &str) -> Vec<String> {
    split_sentences_with(text, DEFAULT_TERMINATORS, DEFAULT_CLOSERS)
}

/// [`split_sentences`] with explicit terminator/closer sets: a sentence
/// end is a run of terminators followed by a run of closers.
fn split_sentences_with(text: &str, terminators: &[char], closers: &[char]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut current = String::new();

    for line in text.split('\n') {
        let line = line.trim();
        if line.is_empty() {
            // A blank line is a soft boundary — flush whatever is pending.
            push_trimmed(&mut current, &mut out);
            continue;
        }

        let mut last = 0usize;
        let mut it = line.char_indices().peekable();
        while let Some((idx, c)) = it.next() {
            if !terminators.contains(&c) {
                continue;
            }
            let mut end = idx + c.len_utf8();
            while let Some(&(_, p)) = it.peek() {
                if !terminators.contains(&p) {
                    break;
                }
                end += p.len_utf8();
                it.next();
            }
            while let Some(&(_, p)) = it.peek() {
                if !closers.contains(&p) {
                    break;
                }
                end += p.len_utf8();
                it.next();
            }
            current.push_str(&line[last..end]);
            push_trimmed(&mut current, &mut out);
            last = end;
        }
        current.push_str(&line[last..]);
        // Each source line ends a logical unit for our coarse splitter.
        current.push(' ');
        push_trimmed(&mut current, &mut out);
    }

    push_trimmed(&mut current, &mut out);
    out
}

fn push_trimmed(current: &mut String, out: &mut Vec<String>) {
    let trimmed = current.trim();
    if !trimmed.is_empty() && trimmed != "---" {
        out.push(trimmed.to_string());
    }
    current.clear();
}

/// Assemble the Translator user message: optional continuity block, a scoped
/// task reminder, then the source delimited by `<<SOURCE_JP>> … <<END_SOURCE_JP>>`.
#[cfg(test)]
pub fn build_translator_user_msg(
    previous_translation: &[String],
    current_pov: Option<&str>,
    raw_chunk: &str,
    retry_feedback: Option<&str>,
    attempt: u32,
) -> String {
    build_translator_user_msg_for_language(
        TargetLanguage::Thai,
        previous_translation,
        current_pov,
        &SourceWindow::empty(),
        raw_chunk,
        retry_feedback,
        attempt,
    )
}

pub fn build_translator_user_msg_for_language(
    target: TargetLanguage,
    previous: &[String],
    current_pov: Option<&str>,
    window: &SourceWindow,
    raw_chunk: &str,
    retry_feedback: Option<&str>,
    attempt: u32,
) -> String {
    let profile = noted_profile_for(target.code());
    render_translator_user_msg(
        &profile,
        "Japanese",
        previous,
        current_pov,
        window,
        raw_chunk,
        retry_feedback,
        attempt,
    )
}

/// Source-aware Translator user message: the target-language rendering
/// plus the source note for non-Japanese sources (see
/// `orchestrator_system_for_source`).
#[allow(clippy::too_many_arguments)]
pub fn build_translator_user_msg_for_source(
    target: TargetLanguage,
    source: SourceLanguage,
    previous: &[String],
    current_pov: Option<&str>,
    window: &SourceWindow,
    raw_chunk: &str,
    retry_feedback: Option<&str>,
    attempt: u32,
) -> String {
    let profile = noted_profile_for(target.code());
    render_translator_user_msg(
        &profile,
        source.effective().label(),
        previous,
        current_pov,
        window,
        raw_chunk,
        retry_feedback,
        attempt,
    )
}

/// The one data-driven Translator user-message renderer (U2): every
/// per-language fragment comes from the target profile's
/// [`UserMessageTexts`], the task text names the profile's own target
/// label (`{TARGET}`), and `source_label` drives the trailing source
/// note for non-Japanese sources. TH/EN outputs are byte-identical to
/// the pre-renderer builders (snapshot tests in this module); DE/FR and
/// generic codes get their correct target label instead of the English
/// task text they previously fell through to (P1).
#[allow(clippy::too_many_arguments)]
pub fn render_translator_user_msg(
    profile: &LanguageProfile,
    source_label: &str,
    previous: &[String],
    current_pov: Option<&str>,
    window: &SourceWindow,
    raw_chunk: &str,
    retry_feedback: Option<&str>,
    attempt: u32,
) -> String {
    let texts = profile.user_texts;
    let mut s = String::new();
    if let Some(pov) = current_pov.map(str::trim).filter(|p| !p.is_empty()) {
        s.push_str(&format!("<<CURRENT_POV: {}>>\n", texts.pov_note));
        s.push_str(pov);
        s.push_str("\n<<END_CURRENT_POV>>\n\n");
    }
    if !previous.is_empty() {
        let tag = derived_tag(texts.continuity_tag, &profile.code, "CONTINUITY_");
        s.push_str(&format!(
            "<<{tag}: {}>>\n",
            fill(
                texts.continuity_note,
                &[("{COUNT}", &previous.len().to_string())]
            )
        ));
        for line in previous {
            s.push_str(line.trim());
            s.push('\n');
        }
        s.push_str(&format!("<<END_{tag}>>\n\n"));
    }
    s.push_str("<<TASK: ");
    s.push_str(&fill(texts.task, &[("{TARGET}", &profile.label_en)]));
    s.push_str("\n<<END_TASK>>\n\n");
    if let Some(feedback) = retry_feedback.map(str::trim).filter(|fb| !fb.is_empty()) {
        s.push_str(&fill(
            texts.feedback_template,
            &[
                ("{ATTEMPT}", &attempt.to_string()),
                ("{FEEDBACK}", feedback),
            ],
        ));
    }
    s.push_str(&render_source_window(texts, window));
    s.push_str("<<SOURCE_JP>>\n");
    s.push_str(raw_chunk);
    if !raw_chunk.ends_with('\n') {
        s.push('\n');
    }
    s.push_str("<<END_SOURCE_JP>>");
    if source_label != "Japanese" {
        s.push_str(&format!(
            "\nSOURCE PROFILE: the raw passage under <<SOURCE_JP>> is {source_label} source text — \
             judge fidelity against the actual {source_label} source; Japanese-only conventions \
             (furigana, honorifics, kana residue) apply only if the source itself uses them."
        ));
    }
    s
}

fn render_source_window(texts: &UserMessageTexts, window: &SourceWindow) -> String {
    if window.is_empty() {
        return String::new();
    }
    let mut s = format!("<<SOURCE_WINDOW: {}>>\n", texts.window_note);
    if !window.prev_tail.is_empty() {
        s.push_str(texts.prev_tail_label);
        s.push('\n');
        s.push_str(window.prev_tail.trim());
        s.push('\n');
    }
    if !window.next_head.is_empty() {
        s.push_str(texts.next_head_label);
        s.push('\n');
        s.push_str(window.next_head.trim());
        s.push('\n');
    }
    s.push_str("<<END_SOURCE_WINDOW>>\n\n");
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn translator_user_msg_carries_quality_reminders() {
        let msg = build_translator_user_msg(&[], None, "雨野君は笑った。", None, 1);

        assert!(msg.contains("<<TASK:"));
        assert!(msg.contains("เงื่อนไขผ่าน/ตก"));
        assert!(msg.contains("ครบทุกบรรทัด"));
        assert!(msg.contains("`pov`"));
        assert!(msg.contains("<<SOURCE_JP>>"));
        assert!(!msg.contains("睨みつけてくる女二人"));
    }

    #[test]
    fn translator_user_msg_embeds_retry_feedback_before_source() {
        let msg =
            build_translator_user_msg(&[], None, "亜玖璃さんは笑った。", Some("use คุณอากุริ"), 4);

        assert!(msg.contains("RETRY 4"));
        assert!(msg.contains("use คุณอากุริ"));
        assert!(
            msg.find("<<REVIEWER_FEEDBACK").expect("feedback marker")
                < msg.find("<<SOURCE_JP>>").expect("source marker")
        );
        assert!(msg.contains("เงื่อนไขผ่าน/ตก"));
    }

    #[test]
    fn english_user_msg_requests_polished_english_without_thai_rules() {
        let msg = build_translator_user_msg_for_language(
            TargetLanguage::English,
            &["She glanced away.".to_string()],
            Some("Keita / first-person"),
            &SourceWindow::empty(),
            "俺は笑った。",
            Some("Make the dialogue less literal."),
            2,
        );

        assert!(msg.contains("<<CONTINUITY_EN"));
        assert!(msg.contains("per the system prompt"));
        assert!(msg.contains("Make the dialogue less literal."));
        assert!(!msg.contains("ห้ามใช้ \"กู\""));
        assert!(!msg.contains("Do not Westernize"));
    }
    fn snapshot_inputs() -> (Vec<String>, SourceWindow) {
        (
            vec!["Erste Zeile.".to_string(), "Zweite Zeile.".to_string()],
            source_window(
                Some("一文。二文。三文。四文。五文。"),
                Some("次の一文。後文。二文目。"),
            ),
        )
    }

    /// Byte-exact snapshot of the Thai translator user message, captured
    /// from the pre-renderer TH builder (U2: the data-driven renderer must
    /// reproduce TH/EN byte-identically).
    #[test]
    fn translator_user_msg_thai_snapshot() {
        let (prev, window) = snapshot_inputs();
        let msg = build_translator_user_msg_for_language(
            TargetLanguage::Thai,
            &prev,
            Some("Keita / first-person narrator"),
            &window,
            "俺は笑った。",
            Some("Make the dialogue less literal."),
            2,
        );
        let expected = r##"<<CURRENT_POV: ผู้เล่า (มุมมองบุรุษที่ 1) ที่ไหลมาจากชังก์ก่อนหน้า ใช้เป็นจุดตั้งต้น แต่ถ้าในชังก์นี้มีตัวแบ่งฉากที่สลับผู้เล่า ให้ยึดตามเนื้อความ>>
Keita / first-person narrator
<<END_CURRENT_POV>>

<<CONTINUITY: ประโยคแปลล่าสุด 2 ประโยคก่อนหน้า (ห้ามแปลซ้ำ ใช้เพื่อความต่อเนื่องเท่านั้น)>>
Erste Zeile.
Zweite Zeile.
<<END_CONTINUITY>>

<<TASK: แปลเฉพาะ SOURCE_JP เป็น Markdown ไทยฉบับสุดท้ายตาม system prompt>>
- CONTINUITY / SOURCE_WINDOW / REFERENCE / REVIEWER_FEEDBACK เป็นบริบท — ห้ามคัดลอกลง translated_text
- ถ้ามี REVIEWER_FEEDBACK ให้ถือเป็นเงื่อนไขผ่าน/ตกของรอบนี้: แก้ทุกข้อที่ถูกตีกลับจริง ห้ามย้อนรูปที่เพิ่งถูกบอกว่าผิด
- ก่อนตอบ เทียบ SOURCE_JP กับ translated_text ครบทุกบรรทัด; บันทึกผู้เล่าท้ายชังก์ใน `pov`
<<END_TASK>>

<<REVIEWER_FEEDBACK: RETRY 2 — ต้องแก้ให้ครบก่อนตอบ JSON>>
ข้อความนี้เป็นเงื่อนไขบังคับของ translated_text รอบนี้ ไม่ใช่คำแนะนำเสริม
- ทำ checklist จากทุกบรรทัดของ feedback แล้วแก้ในคำแปลฉบับเต็ม
- อ่าน SOURCE_JP ที่เกี่ยวข้องใหม่ ห้ามแก้จากความจำหรือแค่แทนคำแบบเดาสุ่ม
- Feedback ล่าสุดมีน้ำหนักเหนือ CONTINUITY/คำแปลรอบก่อนในจุดที่ถูกตีกลับ แต่ห้ามละเมิด REFERENCE/CHARACTERS/GLOSSARY
- ถ้า feedback เดิมอยู่ในประวัติ ให้ตรวจซ้ำว่าไม่มีความผิดเดิมหลงเหลือ

Make the dialogue less literal.
<<END_REVIEWER_FEEDBACK>>

<<SOURCE_WINDOW: บริบทต้นฉบับรอบชังก์นี้ — อ่านเพื่อแก้สรรพนาม/ทิศเรื่องเท่านั้น ห้ามแปลหรือคัดลอก>>
PREV_TAIL (ท้ายชังก์ก่อน — ห้ามแปลซ้ำ):
二文。
三文。
四文。
五文。
NEXT_HEAD (ต้นชังก์ถัดไป — ห้ามแปลล่วงหน้า):
次の一文。
<<END_SOURCE_WINDOW>>

<<SOURCE_JP>>
俺は笑った。
<<END_SOURCE_JP>>"##;
        assert_eq!(msg, expected);
    }

    /// Byte-exact snapshot of the English translator user message, captured
    /// from the pre-renderer EN builder (U2).
    #[test]
    fn translator_user_msg_english_snapshot() {
        let (prev, window) = snapshot_inputs();
        let msg = build_translator_user_msg_for_language(
            TargetLanguage::English,
            &prev,
            Some("Keita / first-person narrator"),
            &window,
            "俺は笑った。",
            Some("Make the dialogue less literal."),
            2,
        );
        let expected = r##"<<CURRENT_POV: narrator carried from the previous chunk; use as the opening anchor, but follow any clear POV switch in this chunk>>
Keita / first-person narrator
<<END_CURRENT_POV>>

<<CONTINUITY_EN: previous 2 translated sentence(s), for voice and flow only; DO NOT repeat them>>
Erste Zeile.
Zweite Zeile.
<<END_CONTINUITY_EN>>

<<TASK: translate only SOURCE_JP into final English Markdown per the system prompt>>
- Use REFERENCE, CONTINUITY, SOURCE_WINDOW, CURRENT_POV, and REVIEWER_FEEDBACK as constraints, never as text to copy.
- Before responding, compare SOURCE_JP and translated_text line by line; save the narrator at chunk end in `pov`.
<<END_TASK>>

<<REVIEWER_FEEDBACK: RETRY 2 — every item is mandatory>>
Re-read the relevant SOURCE_JP, revise the complete translation, fix every rejected point, and do not reintroduce an earlier error. REFERENCE remains authoritative.

Make the dialogue less literal.
<<END_REVIEWER_FEEDBACK>>

<<SOURCE_WINDOW: read-only source neighbourhood — resolve pronouns and direction from it, translate ONLY <<SOURCE_JP>>, never this block>>
PREV_TAIL (previous chunk tail — do not re-translate):
二文。
三文。
四文。
五文。
NEXT_HEAD (next chunk head — do not translate ahead):
次の一文。
<<END_SOURCE_WINDOW>>

<<SOURCE_JP>>
俺は笑った。
<<END_SOURCE_JP>>"##;
        assert_eq!(msg, expected);
    }

    /// P1 regression: every target profile's task text names its own
    /// target language — DE (the default path) previously received the
    /// English task text ("final English Markdown").
    #[test]
    fn translator_user_msg_task_names_actual_target_per_profile() {
        let generic = TargetLanguage::new(crate::model::LanguageCode::new("xx").unwrap());
        for (target, own, other) in [
            (
                TargetLanguage::German,
                "into final German Markdown",
                "into final English Markdown",
            ),
            (
                TargetLanguage::English,
                "into final English Markdown",
                "into final German Markdown",
            ),
            (
                TargetLanguage::French,
                "into final French Markdown",
                "into final English Markdown",
            ),
            (
                generic,
                "into final xx Markdown",
                "into final English Markdown",
            ),
        ] {
            let msg = build_translator_user_msg_for_language(
                target,
                &[],
                None,
                &SourceWindow::empty(),
                "俺は笑った。",
                None,
                1,
            );
            assert!(
                msg.contains(own),
                "{target:?} task must name its target: {msg}"
            );
            assert!(
                !msg.contains(other),
                "{target:?} task names a wrong target: {msg}"
            );
        }
        let de = build_translator_user_msg_for_language(
            TargetLanguage::German,
            &["Sie lachte.".to_string()],
            None,
            &SourceWindow::empty(),
            "俺は笑った。",
            None,
            1,
        );
        assert!(de.contains("<<CONTINUITY_DE:"), "{de}");
        let th = build_translator_user_msg_for_language(
            TargetLanguage::Thai,
            &[],
            None,
            &SourceWindow::empty(),
            "俺は笑った。",
            None,
            1,
        );
        assert!(th.contains("เป็น Markdown ไทยฉบับสุดท้าย"), "{th}");
        assert!(!th.contains("final English"), "{th}");
    }

    #[tokio::test]
    async fn sparse_continuity_backfills_previous_chapters_and_ignores_dividers() {
        let base =
            std::env::temp_dir().join(format!("shoya_continuity_backfill_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let ws = Workspace::new(base.clone(), 1);

        for (chapter, text) in [
            (1, "บรรทัดเก่าสุด"),
            (2, "บรรทัดก่อนหน้า"),
            (3, "---\n\nบรรทัดล่าสุด"),
        ] {
            let path = ws.translated(chapter);
            std::fs::create_dir_all(path.parent().expect("translated parent")).unwrap();
            std::fs::write(
                path,
                format!("<!-- honya:chunks-total 1 -->\n\n<!-- honya:chunk 0 -->\n{text}\n"),
            )
            .unwrap();
        }

        let tail = last_translated_sentences(&ws, 3, 3).await;

        assert_eq!(tail, ["บรรทัดเก่าสุด", "บรรทัดก่อนหน้า", "บรรทัดล่าสุด"]);
        let _ = std::fs::remove_dir_all(base);
    }

    #[test]
    fn source_window_takes_tail_and_head() {
        let w = source_window(
            Some("一文。二文。三文。四文。五文。"),
            Some("次の一文。後文。二文目。"),
        );
        assert!(w.prev_tail.contains("二文"));
        assert!(!w.prev_tail.contains("一文"));
        assert_eq!(&*w.next_head, "次の一文。");
        assert!(!w.is_empty());
        assert!(source_window(None, None).is_empty());
        let msg = build_translator_user_msg_for_language(
            TargetLanguage::Thai,
            &[],
            None,
            &w,
            "三文。",
            None,
            1,
        );
        assert!(msg.contains("<<SOURCE_WINDOW"), "window block missing");
        assert!(msg.contains("PREV_TAIL") && msg.contains("NEXT_HEAD"));
        assert!(msg.contains("<<SOURCE_JP>>\n三文。"));
    }

    /// C12: a chunk opening at a scene/POV break gets no `prev_tail` anchor
    /// from the previous scene; `next_head` and the continuation window are
    /// unchanged.
    #[test]
    fn source_window_at_break_clears_prev_tail() {
        let prev = Some("一文。二文。三文。四文。五文。");
        let next = Some("次の一文。後文。二文目。");
        let w = source_window_at(prev, next, true);
        assert!(w.prev_tail.is_empty(), "break must clear prev_tail");
        assert_eq!(&*w.next_head, "次の一文。");
        let cont = source_window_at(prev, next, false);
        assert!(cont.prev_tail.contains("二文"));
        assert_eq!(cont, source_window(prev, next), "legacy window unchanged");
    }

    #[test]
    fn source_window_carries_chunk_tier_canon_marker() {
        let w = source_window(Some("一文。"), Some("二文。"));
        assert_eq!(w.memory().canon_tier, CanonTier::Chunk);
        assert_eq!(w.memory().provenance, Provenance::ConfirmedCanon);
        assert_eq!(
            SourceWindow::default().memory().canon_tier,
            CanonTier::Chunk
        );
        let built = SourceWindow::new(std::sync::Arc::from("a"), std::sync::Arc::from("b"));
        assert_eq!(built.memory().canon_tier, CanonTier::Chunk);
        assert_eq!(built.memory().provenance, Provenance::ConfirmedCanon);
    }

    /// Oracle: the full-read tail exactly as `last_translated_sentences`
    /// computed it before the cache existed.
    fn expected_tail(ws: &Workspace, chapter: u32, n: usize) -> Vec<String> {
        let mut tail: Vec<String> = Vec::new();
        for candidate in (1..=chapter).rev() {
            let raw = std::fs::read_to_string(ws.translated(candidate)).unwrap_or_default();
            if raw.trim().is_empty() {
                continue;
            }
            let cleaned = MARKER_RE.replace_all(&raw, " ");
            let sentences = split_sentences(&cleaned);
            let missing = n - tail.len();
            let start = sentences.len().saturating_sub(missing);
            let mut older = sentences[start..].to_vec();
            older.append(&mut tail);
            tail = older;
            if tail.len() == n {
                break;
            }
        }
        while tail.len() > 1 && joined_chars(&tail) > MAX_CONTINUITY_CHARS {
            tail.remove(0);
        }
        if let Some(last) = tail.last_mut() {
            let count = last.chars().count();
            if count > MAX_CONTINUITY_CHARS {
                *last = last.chars().skip(count - MAX_CONTINUITY_CHARS).collect();
            }
        }
        tail
    }

    fn write_chapter(ws: &Workspace, chapter: u32, text: &str) {
        let path = ws.translated(chapter);
        std::fs::create_dir_all(path.parent().expect("translated parent")).unwrap();
        std::fs::write(path, text).unwrap();
    }

    #[tokio::test]
    async fn cache_sees_external_file_change_between_chunks() {
        let base =
            std::env::temp_dir().join(format!("shoya_continuity_external_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let ws = Workspace::new(base.clone(), 1);
        write_chapter(
            &ws,
            1,
            "<!-- honya:chunks-total 1 -->\n\n<!-- honya:chunk 0 -->\nErste Zeile.\nZweite Zeile.\n",
        );
        assert_eq!(
            last_translated_sentences(&ws, 1, 2).await,
            expected_tail(&ws, 1, 2)
        );

        // An external writer rewrites the chapter between two chunks.
        write_chapter(
            &ws,
            1,
            "<!-- honya:chunks-total 1 -->\n\n<!-- honya:chunk 0 -->\nGanz andere Zeile.\nUnd noch eine dritte.\n",
        );
        assert_eq!(
            last_translated_sentences(&ws, 1, 2).await,
            ["Ganz andere Zeile.", "Und noch eine dritte."]
        );
        assert_eq!(
            last_translated_sentences(&ws, 1, 2).await,
            expected_tail(&ws, 1, 2)
        );
        let _ = std::fs::remove_dir_all(base);
    }

    #[tokio::test]
    async fn needs_review_banner_in_tail_is_disk_text() {
        let base =
            std::env::temp_dir().join(format!("shoya_continuity_banner_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let ws = Workspace::new(base.clone(), 1);
        write_chapter(
            &ws,
            1,
            "<!-- honya:chunks-total 1 -->\n\n<!-- honya:chunk 0 -->\n<!-- honya:review-needed -->\n> ⚠️ **[REVIEW NEEDED]** chunk 1 — manual review\n\nRettungstext.\n",
        );
        write_chapter(
            &ws,
            2,
            "<!-- honya:chunks-total 1 -->\n\n<!-- honya:chunk 0 -->\nKurze Zeile.\n",
        );

        let tail = last_translated_sentences(&ws, 2, 4).await;
        assert_eq!(tail, expected_tail(&ws, 2, 4));
        assert!(
            tail.iter().any(|s| s.contains("REVIEW NEEDED")),
            "needs-review banner must stay part of the tail: {tail:?}"
        );
        let _ = std::fs::remove_dir_all(base);
    }

    #[tokio::test]
    async fn cached_chapter_tails_backfill_across_boundaries() {
        let base = std::env::temp_dir().join(format!(
            "shoya_continuity_backfill_cache_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&base);
        let ws = Workspace::new(base.clone(), 1);
        for (chapter, text) in [
            (1, "Erste Kapitelzeile."),
            (2, "Zweite Kapitelzeile."),
            (3, "Dritte Kapitelzeile."),
        ] {
            write_chapter(
                &ws,
                chapter,
                &format!("<!-- honya:chunks-total 1 -->\n\n<!-- honya:chunk 0 -->\n{text}\n"),
            );
        }

        // Warm chapter 2's cache entry on its own, then backfill into 1.
        assert_eq!(
            last_translated_sentences(&ws, 2, 1).await,
            ["Zweite Kapitelzeile."]
        );
        assert_eq!(
            last_translated_sentences(&ws, 3, 3).await,
            [
                "Erste Kapitelzeile.",
                "Zweite Kapitelzeile.",
                "Dritte Kapitelzeile."
            ]
        );
        assert_eq!(
            last_translated_sentences(&ws, 3, 5).await,
            expected_tail(&ws, 3, 5)
        );
        let _ = std::fs::remove_dir_all(base);
    }

    #[tokio::test]
    async fn in_place_hash_replacement_is_reflected() {
        let base =
            std::env::temp_dir().join(format!("shoya_continuity_replace_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let ws = Workspace::new(base.clone(), 1);
        crate::workspace::translation::append_chunk_with_hash(&ws, 1, 0, "Alter Satz.", "hash-a")
            .await
            .unwrap();
        let before = last_translated_sentences(&ws, 1, 2).await;
        assert!(
            before.iter().any(|s| s.contains("Alter Satz")),
            "{before:?}"
        );

        // Same chunk index, new source hash: the block is replaced in place.
        crate::workspace::translation::append_chunk_with_hash(
            &ws,
            1,
            0,
            "Ersetzter Satz mit deutlich mehr Text.",
            "hash-b",
        )
        .await
        .unwrap();
        let after = last_translated_sentences(&ws, 1, 2).await;
        assert_eq!(after, expected_tail(&ws, 1, 2));
        assert!(after.iter().any(|s| s.contains("Ersetzter")), "{after:?}");
        assert!(!after.iter().any(|s| s.contains("Alter")), "{after:?}");
        let _ = std::fs::remove_dir_all(base);
    }

    #[tokio::test]
    async fn large_chapter_tail_matches_full_read() {
        let base =
            std::env::temp_dir().join(format!("shoya_continuity_large_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let ws = Workspace::new(base.clone(), 1);
        let filler: String = (0..4000)
            .map(|i| format!("Zeile {i} mit etwas Text.\n"))
            .collect();
        write_chapter(
            &ws,
            1,
            &format!(
                "<!-- honya:chunks-total 1 -->\n\n<!-- honya:chunk 0 -->\n{filler}Letzte Zeile.\n"
            ),
        );
        assert!(std::fs::metadata(ws.translated(1)).unwrap().len() > TAIL_WINDOW_BYTES);
        assert_eq!(
            last_translated_sentences(&ws, 1, 3).await,
            expected_tail(&ws, 1, 3)
        );

        // A single line longer than the window: the read has to grow to the
        // whole file to keep the full-read result.
        write_chapter(&ws, 2, &"อ".repeat(20_000));
        assert_eq!(
            last_translated_sentences(&ws, 2, 2).await,
            expected_tail(&ws, 2, 2)
        );
        let _ = std::fs::remove_dir_all(base);
    }

    /// U10/S4: the profiled tail split uses only the profile's
    /// terminators (TH has no `。`), while the default keeps the former
    /// global sets.
    #[test]
    fn profiled_tail_splits_on_profile_terminators_only() {
        let raw = "Satz eins。Zweiter Satz. Dritter Satz.";
        assert_eq!(last_translated_sentences_from_text(raw, 10).len(), 3);
        let th = crate::model::profile_for(&crate::model::LanguageCode::TH);
        assert_eq!(
            last_translated_sentences_from_text_with_profile(raw, 10, &th),
            ["Satz eins。Zweiter Satz.", "Dritter Satz."]
        );
    }
}
