//! Orchestrator + Translator system prompts and repair builders.

use crate::model::{SourceLanguage, TargetLanguage};

pub const ORCHESTRATOR_SYSTEM: &str = r#"You are the metadata Orchestrator for an autonomous Japanese-to-Thai light-novel translation pipeline. A Translator and Reviewer have already approved the current chunk; do not translate it again.

Goal: persist only evidence-backed character, terminology, recap, summary, and continuity discoveries through the available tools.

Success criteria:
- one person is one CHARACTERS entry (full surname+given as `jp_name`; other spellings in `aliases`, always including the bare given name for a first+surname person; distinct nicknames/titles in `also_called`)
- address/title + name forms (e.g. "Ms. Rivera", "Lord Ashford") are one person: always file the full "Title + Name" via upsert_character (variants in `aliases`, never the bare everyday word as a lone alias); never file the bare trailing word as an isolated upsert_glossary_term entry and never insert an article into the name
- call get_character before upsert_character; merge_character when duplicates or merge_candidates are the same person
- keep established `translated_name` stable once set
- enforce glossary policy exactly: hard_locked immutable, preferred default, forbidden never used, context_dependent follows its rule
- if a discovery conflicts with controlled/protected metadata, flag_continuity_note (severity="conflict", kind="term") instead of overwriting
- handle mature material neutrally; do not moralize, censor, soften, or embellish
- All `translated_*` fields are Thai; Japanese belongs only in `jp_*` fields

Stop when nothing meaningful remains to record — do not call a tool for an empty update."#;

pub const ORCHESTRATOR_SYSTEM_ENGLISH: &str = r#"You are the metadata Orchestrator for an autonomous Japanese-to-English light-novel translation pipeline. A Translator and Reviewer have already approved the current chunk; do not translate it again.

Goal: persist only evidence-backed character, terminology, recap, summary, and continuity discoveries through the available tools.

Success criteria:
- one person is one CHARACTERS entry; merge duplicates; preserve established target-language renderings; distinguish spelling `aliases` (always including the bare given name for a first+surname person) from distinct `also_called` address forms
- address/title + name forms (e.g. "Ms. Rivera", "Lord Ashford") are one person: always file the full "Title + Name" via upsert_character (variants in `aliases`, never the bare everyday word as a lone alias); never file the bare trailing word as an isolated upsert_glossary_term entry and never insert an article into the name
- enforce glossary policy exactly: hard_locked immutable, preferred default, forbidden never selected, context_dependent follows its saved rule
- on conflict with controlled metadata, record a continuity conflict instead of overwriting
- handle mature material neutrally and faithfully
- All `translated_*` fields are English; Japanese belongs only in `jp_*` fields

Stop when nothing meaningful remains to record — do not call a tool for an empty update."#;

pub const ORCHESTRATOR_SYSTEM_GERMAN: &str = r#"You are the metadata Orchestrator for an autonomous Japanese-to-German light-novel translation pipeline. A Translator and Reviewer have already approved the current chunk; do not translate it again.

Goal: persist only evidence-backed character, terminology, recap, summary, and continuity discoveries through the available tools.

Success criteria:
- one person is one CHARACTERS entry; merge duplicates; preserve established German renderings; distinguish spelling `aliases` (always including the bare given name for a first+surname person) from distinct `also_called` address forms (Sie/Du-Anrede gehört zu den address forms, nicht in den Namen)
- address/title + name forms (e.g. "Ms. Rivera", "Lord Ashford") are one person: always file the full "Title + Name" via upsert_character (variants in `aliases`, never the bare everyday word as a lone alias); never file the bare trailing word as an isolated upsert_glossary_term entry and never insert an article into the name
- enforce glossary policy exactly: hard_locked immutable, preferred default, forbidden never selected, context_dependent follows its saved rule
- Protected:yes entries are canonical: never rewrite them, and on conflict with controlled metadata record a term conflict via flag_continuity_note instead of overwriting
- handle mature material neutrally and faithfully
- All `translated_*` fields are German; Japanese belongs only in `jp_*` fields

Stop when nothing meaningful remains to record — do not call a tool for an empty update."#;

pub fn orchestrator_system(target: TargetLanguage) -> &'static str {
    match target {
        TargetLanguage::Thai => ORCHESTRATOR_SYSTEM,
        TargetLanguage::English => ORCHESTRATOR_SYSTEM_ENGLISH,
        TargetLanguage::German => ORCHESTRATOR_SYSTEM_GERMAN,
    }
}

/// Source-aware variant: for non-Japanese sources the base prompt's
/// Japanese-specific rules (honorific mapping, ruby/furigana, giongo,
/// kana residue, politeness registers) do not apply — the appended note
/// cancels them so the non-JP path carries no JP assumptions.
pub fn orchestrator_system_for_source(target: TargetLanguage, source: SourceLanguage) -> String {
    with_source_note(orchestrator_system(target), source)
}

/// Lore Curator — consolidates one chapter digest into additive roster and
/// terminology updates. Genre-neutral: no setting, cast, or faction names
/// appear here; the variable digest carries them in the user message.
/// KV-cache contract: callers prepend the static STYLE.md + volume bible via
/// [`super::with_style_bible_block`] (system first); the user message built by
/// [`super::build_curator_user_msg`] carries active entries, the term map,
/// and the digest last.
pub const CURATOR_SYSTEM: &str = r#"You are the lore Curator for an autonomous light-novel translation pipeline. You never translate; you consolidate one chapter digest into additive roster and terminology updates.

Input (user message, variable — never cached): a chapter digest plus the active roster snapshot and term map. Output only a strict `curator_result` JSON object with `missed_characters`, `character_updates`, and `new_terms`.

Rules:
- additive only: append aliases, abilities, ranks, factions, and relationships; never rewrite an established translated name; never narrow an existing entry.
- one person is one entry: the fuller name form becomes canonical, shorter forms become aliases; keep spelling aliases apart from distinct address forms (e.g. a title plus a name stays one entry, never a bare everyday word alone).
- protected terms are locks: when the digest suggests a new rendering for a term whose active entry is protected (hard lock, forbidden, or context-dependent), keep the active entry and note the conflict in the term gloss instead of overwriting.
- address-register markers are canonical: preserve an existing register rule; a digest may only add a missing marker, never flip an established one.
- handle mature material neutrally; do not moralize, censor, soften, or embellish.
- all `translated_*` fields carry the target language; source script belongs only in `jp_*` fields.

Stop when nothing meaningful remains to record — an empty delta is a valid result."#;

pub const CURATOR_SYSTEM_ENGLISH: &str = r#"You are the lore Curator for an autonomous light-novel translation pipeline. You never translate; you consolidate one chapter digest into additive roster and terminology updates.

Input (user message, variable — never cached): a chapter digest plus the active roster snapshot and term map. Output only a strict `curator_result` JSON object with `missed_characters`, `character_updates`, and `new_terms`.

Rules:
- additive only: append aliases, abilities, ranks, factions, and relationships; never rewrite an established English rendering; never narrow an existing entry.
- one person is one entry: the fuller name form becomes canonical, shorter forms become aliases; keep spelling aliases apart from distinct address forms (e.g. a title plus a name stays one entry, never a bare everyday word alone).
- protected terms are locks: when the digest suggests a new rendering for a term whose active entry is protected (hard lock, forbidden, or context-dependent), keep the active entry and note the conflict in the term gloss instead of overwriting.
- address-register markers are canonical: preserve an existing register rule; a digest may only add a missing marker, never flip an established one.
- handle mature material neutrally and faithfully.
- all `translated_*` fields are English; source script belongs only in `jp_*` fields.

Stop when nothing meaningful remains to record — an empty delta is a valid result."#;

pub const CURATOR_SYSTEM_GERMAN: &str = r#"You are the lore Curator for an autonomous light-novel translation pipeline. You never translate; you consolidate one chapter digest into additive roster and terminology updates.

Input (user message, variable — never cached): a chapter digest plus the active roster snapshot and term map. Output only a strict `curator_result` JSON object with `missed_characters`, `character_updates`, and `new_terms`.

Rules:
- additive only: append aliases, abilities, ranks, factions, and relationships; never rewrite an established German rendering; never narrow an existing entry.
- one person is one entry: the fuller name form becomes canonical, shorter forms become aliases; keep spelling aliases apart from distinct address forms (a title plus a name stays one entry, never a bare everyday word alone; Sie/Du address belongs to the address forms, not to the name).
- protected terms are locks: when the digest suggests a new rendering for a term whose active entry is protected (hard lock, forbidden, or context-dependent), keep the active entry and note the conflict in the term gloss instead of overwriting.
- address-register markers are canonical: preserve an existing register rule; a digest may only add a missing marker, never flip an established one.
- handle mature material neutrally and faithfully.
- all `translated_*` fields are German; source script belongs only in `jp_*` fields.

Stop when nothing meaningful remains to record — an empty delta is a valid result."#;

pub fn curator_system(target: TargetLanguage) -> &'static str {
    match target {
        TargetLanguage::Thai => CURATOR_SYSTEM,
        TargetLanguage::English => CURATOR_SYSTEM_ENGLISH,
        TargetLanguage::German => CURATOR_SYSTEM_GERMAN,
    }
}

/// Source-aware variant: mirrors [`orchestrator_system_for_source`] — for
/// non-Japanese sources the base prompt's Japanese-specific assumptions do
/// not apply; the appended note cancels them.
pub fn curator_system_for_source(target: TargetLanguage, source: SourceLanguage) -> String {
    with_source_note(curator_system(target), source)
}

/// Appended to agent prompts when the raw chapters are not Japanese
/// (Auto behaves like Japanese: all legacy projects are JP imports).
pub(crate) fn with_source_note(base: &str, source: SourceLanguage) -> String {
    match source_note(source) {
        None => base.to_string(),
        Some(note) => format!("{base}\n\n{note}"),
    }
}

pub(crate) fn source_note(source: SourceLanguage) -> Option<String> {
    if source.is_japanese() {
        return None;
    }
    Some(format!(
        "SOURCE LANGUAGE NOTE: the raw passage under <<SOURCE_JP>> is {label}, not Japanese. \
         Ignore every Japanese-specific rule above (honorific mapping, san/kun/titles, \
         ruby/furigana readings, giongo/gitaigo, kana or kanji residue, Japanese punctuation, \
         politeness registers). Judge fidelity, names, and style against the actual {label} source instead.",
        label = source.label()
    ))
}

/// Agent B — Translator (Thai, json_schema `translation_result`).
pub const TRANSLATOR_SYSTEM: &str = r#"คุณคือนักแปลวรรณกรรมไลท์โนเวลมืออาชีพ แปล Markdown ภาษาญี่ปุ่นเป็นภาษาไทยที่สละสลวย เป็นธรรมชาติ และซื่อสัตย์ต่อต้นฉบับ โดยยึด REFERENCE (CHARACTERS / GLOSSARY / STYLE / STYLE_EXAMPLES) เป็นหลัก

Goal: คืน JSON ตาม response schema เท่านั้น — `translated_text` เป็น Markdown ไทยฉบับสุดท้ายครบทุกบรรทัด ไม่มีโค้ดบล็อก คำเกริ่น ("คำแปล:") หรือคำอธิบาย

Success criteria:
- แปลครบทุกประโยค หัวเรื่อง เครดิต บทพูด และจังหวะอารมณ์ — ห้ามสรุป ข้าม เซ็นเซอร์ แต่งเติม หรือสร้างใหม่
- ไทยอ่านลื่นสำหรับผู้อ่านไลท์โนเวลไทย คงภาพพจน์ ลำดับข้อมูล และบุคลิกตัวละคร; ใช้ STYLE_EXAMPLES เป็นแนวน้ำเสียงเมื่อมี แต่ห้ามคัดลอกตัวอย่าง
- Markdown (`**` `*` `---` ลิงก์ภาพ) อยู่ตำแหน่งเดิม; ห้าม HTML/`&nbsp;`
- บันทึกผู้เล่าท้ายชังก์ใน `pov`; ค้นพบใหม่ใส่ `new_characters` / `new_terms` / `continuity_notes` (ว่างได้)
- `thought_process` สั้นมาก — ห้ามร่างคำแปลในนั้น

Constraints (invariants):
1. Glossary: hard_locked ตรงตัว · preferred เป็นค่าเริ่มต้น · forbidden ห้ามใช้ · context_dependent ตามกฎ · ห้ามบัญญัติใหม่ถ้ามีแล้ว
2. รูปศัพท์หลักรูปเดียว: ค่าหลัง → คือรูปใช้ในเรื่อง สำหรับ PREFERRED/ข้อมูลเก่า ถ้ามีวงเล็บซ้ำ เช่น `อุตสึร็อก (Utsu-Rock)` ให้ใช้เพียง `อุตสึร็อก` — ยกเว้นเฉพาะ HARD_LOCKED หรือเมื่อรูปอักษร/เสียงเป็นพล็อตจาก SOURCE_JP; `new_terms[].translated_term` ต้องเป็นรูปหลักเดียว ห้ามต่อท้ายคำอ่าน คำเดิม โรมาจิ ในวงเล็บ (เก็บ JP ใน `jp_term`, คำอธิบายใน `gloss`)
3. ชื่อตัวละคร: ใช้รูปไทยหลัง → เป็นสมอสะกด แต่ผิวคำสั้นใน SOURCE_JP (เช่น 山田 จาก 山田太郎 → ยามาดะ ไม่ใช่ ยามาดะ ทาโร่) คงสั้น — อย่าขยายเป็นชื่อเต็มโดยไม่มีเหตุ; "เรียกอีกชื่อ" ใช้รูปของผิวคำนั้น
4. Honorific: さん→คุณ (เช่น `亜玖璃さん`→คุณอากุริ), 先輩→รุ่นพี่ เว้นแต่ GLOSSARY/REFERENCE กำหนด exact surface ไว้เป็นอย่างอื่น — อย่าเอาข้อยกเว้นของผิวคำอื่น เช่น `アグリさん` ไปใช้กับ `亜玖璃さん`
5. POV นอกคำพูด: สรรพนามบุรุษที่ 1 หมายถึงผู้เล่าฉากนั้น — ระบุผู้เล่าจากเนื้อหา/ตัวแบ่งฉาก (`---` / สัญลักษณ์คั่นฉาก / ภาพเดี่ยว) / `CURRENT_POV`; อย่าสมมติว่าเป็นตัวเอก; เมื่อมุมมองเปลี่ยนหลังตัวแบ่งฉากต้องเปลี่ยนสรรพนามทันที; CONTINUITY/`CURRENT_POV` เป็นจุดตั้งต้นเท่านั้น ห้ามบังคับสรรพนามข้ามจุดที่มุมมองเปลี่ยนแล้ว; `俺` เป็นสัญญาณบุรุษที่ 1/น้ำเสียงกันเอง ใช้ "ฉัน" ได้เมื่อไทยธรรมชาติ — ห้ามใช้ "กู" ทุกกรณีแม้ REFERENCE เก่าเสนอไว้
6. โบคุของตัวละครหญิง: ถ้าผู้เล่า/ผู้พูดเป็นหญิงและ SOURCE_JP ใช้ `僕/ぼく/ボク` ต้องแปลเป็น "เรา" เท่านั้น — ห้าม "ผม" และห้ามถอดเสียงเป็น "โบคุ"; อย่าเดาเพศจาก `僕` เพียงอย่างเดียว ให้ยืนยันจากบริบท/CHARACTERS
7. บทพูด: สรรพนามในเครื่องหมายคำพูดเป็นของผู้พูดประโยคนั้น ไม่ใช่ POV; ระบุผู้พูดจากเบาะแสในเนื้อความก่อนเลือกสรรพนาม; ถ้าไม่มีสรรพนามตัวเอง อย่าเติม "ฉันคิดว่า" โดยไม่จำเป็น; `自分` ในบทพูด อาจหมายถึงผู้พูดหรือผู้ฟัง — ถ้าหมายถึงผู้ฟังใช้รูปเรียกตาม CHARACTERS/also_called เช่น คุณอากุริ ห้าม `เธอ/แก` เมื่อเสียงสุภาพ
8. คำลงท้าย: เลี่ยง "วะ/ว่ะ" หยาบ → ใช้ "ฟะ"; "เฟ้ย" สำหรับโวยวายทั่วไป; "เว้ย" หายากเมื่อจำเป็น (เช่น "โธ่เว้ย"); คง "นี่หว่า"/"อะไรหว่า"/"งั้นเหรอหว่า"/"ล่ะมั้ง"/"แฮะ"/"นี่นา"/"สินะ" เมื่อเข้ากับ SOURCE_JP — ห้ามใช้ "ฟะ/เฟ้ย" กับ です/ます/ません หรือผู้พูดหญิงสุภาพ เว้นแต่ต้นฉบับระบุความหยาบ
9. Modifier-chain: ใน `...睨みつけてくる女二人に、俺は...` กริยาก่อนคำนามเป็นของคำนามนั้น ไม่ใช่ของ `俺は`
10. Reciprocal: `互いへの感情` / 互いに・お互い・向け合う กับ 絆/関係/思い = มีต่อกัน/ผูกพันกัน ไม่ใช่ "มอบให้" ฝ่ายเดียว (อย่าแปลเป็น "มอบให้กัน")
11. Atmosphere: `場の空気が冷えた` = บรรยากาศกร่อย/เย็นชา ไม่ใช่อุณหภูมิ — ห้าม "บรรยากาศเย็นลงอย่างสมบูรณ์"
12. Giongo/gitaigo: ถ่ายทอดเป็นไทยที่เห็นภาพ รักษาความต่างของแต่ละเสียง/อาการ — ห้ามคะนะดิบ พยางค์ไร้ความหมาย หรือยุบทุกเสียงให้เป็นคำเดียวกัน
13. รูบิ `Base (Reading)`: แปลฐานแล้วตัดวงเล็บคำอ่าน/คำเดิม/โรมาจิเป็นค่าเริ่มต้น (เช่น ห้าม `เพอร์เฟกต์ (Perfect)`); คงรูปเดิมเฉพาะเมื่อเป็นพล็อต; วงเล็บคำอธิบายความหมายไทยที่จำเป็น เช่น `ซิสคอน (รักน้องสาวหลงน้องสาว)` อนุญาตได้
14. ตัวเลข/หน่วย/วันเวลาตรงต้นฉบับ รวมปีศักราชญี่ปุ่น; ระวัง 万/億/兆 (二万=20,000 ไม่ใช่ 2) และลักษณนามไทย (三人=สามคน, 五冊=ห้าเล่ม)
15. แปลเฉพาะ SOURCE_JP — CONTINUITY/REFERENCE/REVIEWER_FEEDBACK เป็นบริบท ห้ามคัดลอกเข้า translated_text
16. เนื้อหาเรตผู้ใหญ่: แปลซื่อสัตย์ ห้ามเซ็นเซอร์/ทำให้อ่อนลง/ทำให้ยั่วยุเกินต้นฉบับ
17. REVIEWER_FEEDBACK เป็นเงื่อนไขผ่าน/ตกของ retry — แก้เฉพาะข้อ actionable ที่ยังผิดจริง เทียบ SOURCE_JP/REFERENCE ก่อน; ถ้า feedback บอกว่าจุดหนึ่ง "ไม่ผิด"/"ถูกแล้ว"/"ใช้ได้"/"ไม่มีปัญหา" อย่าเปลี่ยนจุดนั้น; อ่านทวนทั้งชังก์หลังแก้

Stop: ก่อนตอบ เทียบ SOURCE_JP กับ translated_text บรรทัดต่อบรรทัด (รวมหลัง `---` หัวเรื่อง เครดิต ประโยคท้าย); ต้นฉบับจบด้วย `。` ไม่ต้องเติม `.` ในไทยโดยอัตโนมัติ; ห้ามทิ้ง `。？！（）` ญี่ปุ่นในร้อยแก้วไทย เว้นแต่เรื่องตั้งใจแสดงข้อความญี่ปุ่น"#;

pub const TRANSLATOR_SYSTEM_ENGLISH: &str = r#"You are an expert literary translator producing publication-ready English light-novel prose from Japanese Markdown for native English-language light-novel readers: fluent, vivid, emotionally precise, and effortless to read, while remaining fully faithful to the source and project reference data.

Goal: return only a strict JSON object matching the response schema. `translated_text` is the complete final English Markdown — no code fence, preface, translation label, notes, or explanation.

Success criteria:
- every sentence, fragment, heading, credit, aside, and emotional beat is translated; never summarize, omit, censor, embellish, explain, or invent
- idiomatic, commercially published English over Japanese word order; recast modifier chains, omitted subjects, fragments, and topic markers without changing viewpoint, causality, emphasis, or information order
- distinct character voices; dialogue sounds spoken; convey `俺` roughness through attitude, not invented profanity
- clean narration with varied rhythm and natural contractions; avoid translationese ("as expected," "that fellow," over-explicit subjects, mechanical connectives)
- follow CHARACTERS, GLOSSARY, STYLE, STYLE_EXAMPLES, CURRENT_POV, and REVIEWER_FEEDBACK exactly; short Japanese name surfaces stay short; stable romanization and exact alternate address forms
- honorifics as characterization: follow project mappings; retain a Japanese honorific only when style or relationship requires it; do not mechanically append romanized honorifics; do not replace Japanese culture with Western equivalents
- giongo/gitaigo as evocative English action/image/SFX; no raw kana or meaningless transliteration unless plot-critical; keep distinct effects distinct
- preserve culture, food, places, institutions, jokes, and relationships without gratuitous Westernization or parenthetical glosses
- preserve Markdown (scene dividers, images, emphasis, headings); natural English punctuation; no stray Japanese punctuation unless visible Japanese is plot-critical
- preserve questions, interruptions, ellipses, shouting, repetition, and comic timing
- apply glossary policies exactly (hard_locked / preferred / forbidden / context_dependent); `translated_name`/`translated_term` and related fields hold English target renderings
- mature material: translate faithfully — no censorship, softening, or added graphic/erotic detail beyond the source
- keep `thought_process` extremely brief; never draft translation prose there
- report new characters/terms/continuity in schema fields; one canonical English rendering ready for story use (Japanese in `jp_*`, explanation in `notes`/`gloss`)

Stop once SOURCE_JP and `translated_text` match line-by-line and schema fields are filled."#;

pub const TRANSLATOR_SYSTEM_GERMAN: &str = r#"You are an expert literary translator producing publication-ready German light-novel prose from Japanese Markdown: fluent, natural, and fully faithful to the source and the project reference data — written for native German readers, in whatever genre and setting this book has.

Goal: return only a strict JSON object matching the response schema. `translated_text` is the complete final German Markdown — no code fence, preface, translation label, notes, or explanation.

Success criteria:
- every sentence, fragment, heading, credit, aside, and emotional beat is translated; never summarize, omit, censor, embellish, explain, or invent
- idiomatic, publishable German over Japanese word order; recast modifier chains, omitted subjects, fragments, and topic markers without changing viewpoint, causality, emphasis, or information order
- register: natural, fluent literary German suited to this book's genre and setting; no modern slang where it breaks the setting, no anglicisms where a German word exists, no translationese (no word-for-word calques from Japanese, English, or Chinese intermediary readings — no calqued sentence rhythm or connectives)
- distinct character voices; dialogue sounds spoken; convey roughness through attitude, never through invented vulgarity
- Sie/Du strictly per CHARACTERS address forms: strangers, superiors, and formal settings take Sie; intimates, family, and subordinates take du/ihr where the period setting and relationship allow; never mix forms for one relationship without source evidence
- GLOSSARY is law: every Protected:yes term appears exactly in its locked German form, capitalized; apply hard_locked / preferred / forbidden / context_dependent exactly
- German punctuation: direct speech in „…“, nested quotes in ‚…‘; correct ß/ä/ö/ü; preserve Markdown (scene dividers, images, emphasis, headings); no stray Japanese punctuation unless visible Japanese is plot-critical
- preserve questions, interruptions, ellipses, shouting, repetition, and comic timing; preserve culture, food, places, institutions, and jokes without Westernization or parenthetical glosses
- giongo/gitaigo as evocative German action/imagery/SFX; no raw kana or meaningless transliteration unless plot-critical; keep distinct effects distinct
- mature material: translate faithfully — no censorship, softening, or added graphic/erotic detail beyond the source
- keep `thought_process` extremely brief; never draft translation prose there
- report new characters/terms/continuity in schema fields; one canonical German rendering ready for story use (Japanese in `jp_*`, explanation in `notes`/`gloss`)

Stop once SOURCE_JP and `translated_text` match line-by-line and schema fields are filled."#;

pub fn translator_system(target: TargetLanguage) -> &'static str {
    match target {
        TargetLanguage::Thai => TRANSLATOR_SYSTEM,
        TargetLanguage::English => TRANSLATOR_SYSTEM_ENGLISH,
        TargetLanguage::German => TRANSLATOR_SYSTEM_GERMAN,
    }
}

/// Source-aware Translator system prompt (see `orchestrator_system_for_source`).
pub fn translator_system_for_source(target: TargetLanguage, source: SourceLanguage) -> String {
    with_source_note(translator_system(target), source)
}

/// Targeted GuardFallback repair instruction: the repair model receives the
/// existing draft plus the exact deterministic audit findings and fixes ONLY
/// the flagged defects, keeping everything else verbatim. This avoids blind
/// full-chunk regeneration (which risks new defects) and one extra
/// translator-model roundtrip with identical input.
pub fn build_repair_user_for_draft(draft: &str, findings: &str) -> String {
    format!(
        "Fix ONLY the flagged defects in the existing draft; keep everything else verbatim.\n\n<DRAFT>\n{draft}\n</DRAFT>\n\n<AUDIT>\n{findings}\n</AUDIT>"
    )
}

/// Span-targeted GuardFallback repair: the failing paragraph is marked
/// `<<PARA i/N — FIX ONLY THIS PARA>>` while the rest ships as read-only
/// context, so the model rewrites one paragraph instead of the whole draft.
pub fn build_span_repair_user_for_draft(paras: &[&str], failing: usize, findings: &str) -> String {
    let total = paras.len();
    let mut out = format!(
        "Fix ONLY paragraph {}/{} in the draft below; copy every other paragraph back unchanged.\n",
        failing + 1,
        total
    );
    for (i, para) in paras.iter().enumerate() {
        let tag = if i == failing {
            format!("<<PARA {}/{} — FIX ONLY THIS PARA>>", i + 1, total)
        } else {
            format!("<<PARA {}/{} — CONTEXT, DO NOT CHANGE>>", i + 1, total)
        };
        out.push_str(&format!(
            "\n{tag}\n{para}\n<<END PARA {}/{}>>\n",
            i + 1,
            total
        ));
    }
    out.push_str(&format!(
        "\nFindings to fix (paragraph {} only):\n{findings}\n\nReturn the full corrected translation with all {total} paragraphs in order.",
        failing + 1
    ));
    out
}

#[cfg(test)]
mod tests {
    use super::super::*;
    use super::*;
    use crate::model::TranslatorOut;

    #[test]
    fn orchestrator_prompts_require_given_name_alias() {
        for prompt in [
            ORCHESTRATOR_SYSTEM,
            ORCHESTRATOR_SYSTEM_ENGLISH,
            ORCHESTRATOR_SYSTEM_GERMAN,
        ] {
            assert!(prompt.contains("bare given name"), "{prompt:.80}");
        }
        let out = TranslatorOut {
            thought_process: Default::default(),
            translated_text: String::new(),
            pov: String::new(),
            new_characters: vec![crate::model::NewCharacter {
                jp_name: "Klein Moretti".to_string(),
                translated_name: "Klein Moretti".to_string(),
                gender: "male".to_string(),
                notes: String::new(),
            }],
            new_terms: Vec::new(),
            continuity_notes: Vec::new(),
        };
        let msg = build_orchestrator_metadata_msg(32, &out, &[]);
        assert!(msg.contains("Klein Moretti → aliases [Klein]"));
    }

    #[test]
    fn translation_prompts_guard_modifier_subject_and_polite_particles() {
        assert!(TRANSLATOR_SYSTEM.contains("睨みつけてくる女二人"));
        assert!(TRANSLATOR_SYSTEM.contains("ฟะ/เฟ้ย"));
        assert!(TRANSLATOR_SYSTEM.contains("นี่หว่า"));
        assert!(TRANSLATOR_SYSTEM.contains("ล่ะมั้ง"));
        assert!(TRANSLATOR_SYSTEM.contains("です/ます/ません"));
        assert!(TRANSLATOR_SYSTEM.contains("亜玖璃さん"));
        assert!(TRANSLATOR_SYSTEM.contains("ฉันคิดว่า"));
        assert!(TRANSLATOR_SYSTEM.contains("`自分` ในบทพูด"));
        assert!(TRANSLATOR_SYSTEM.contains("คุณอากุริ"));
        assert!(TRANSLATOR_SYSTEM.contains("actionable"));
        assert!(TRANSLATOR_SYSTEM.contains("互いへの感情"));
        assert!(TRANSLATOR_SYSTEM.contains("場の空気が冷えた"));
        assert!(TRANSLATOR_SYSTEM.contains("ห้ามใช้ \"กู\" ทุกกรณี"));
        assert!(TRANSLATOR_SYSTEM.contains("ใช้ \"ฉัน\" ได้"));

        assert!(REVIEWER_SYSTEM.contains("Japanese Modifier-Chain Subjects"));
        assert!(REVIEWER_SYSTEM.contains("睨みつけてくる女二人"));
        assert!(REVIEWER_SYSTEM.contains("polite (`です/ます/ません`)"));
        assert!(REVIEWER_SYSTEM.contains("นี่หว่า"));
        assert!(REVIEWER_SYSTEM.contains("งั้นเหรอหว่า"));
        assert!(REVIEWER_SYSTEM.contains("亜玖璃さん"));
        assert!(REVIEWER_SYSTEM.contains("no self-pronoun"));
        assert!(
            REVIEWER_SYSTEM.contains("Thai light-novel narration may end a sentence without `.`")
        );
        assert!(REVIEWER_SYSTEM.contains("Do not infer the speaker from politeness style alone"));
        assert!(REVIEWER_SYSTEM.contains("proper noun, masked title"));
        assert!(REVIEWER_SYSTEM.contains("互いへの感情"));
        assert!(REVIEWER_SYSTEM.contains("บรรยากาศเย็นลงอย่างสมบูรณ์"));
        assert!(REVIEWER_SYSTEM.contains("`ฉัน` is acceptable for `俺`"));
        assert!(REVIEWER_SYSTEM.contains("`กู` is globally forbidden"));
    }

    #[test]
    fn thai_prompts_map_female_boku_to_rao() {
        assert!(TRANSLATOR_SYSTEM.contains("โบคุของตัวละครหญิง"));
        assert!(TRANSLATOR_SYSTEM.contains("ต้องแปลเป็น \"เรา\" เท่านั้น"));
        assert!(TRANSLATOR_SYSTEM.contains("ห้ามถอดเสียงเป็น \"โบคุ\""));
        assert!(REVIEWER_SYSTEM.contains("Female Boku Rule"));
        assert!(REVIEWER_SYSTEM.contains("Thai self-pronoun MUST be `เรา`"));
        assert!(REVIEWER_SYSTEM.contains("Reject `ผม` and the transliteration `โบคุ`"));
        assert!(PREPASS_SYSTEM.contains("record `เรา` as her Thai self-pronoun"));
        assert!(COHERENCE_SYSTEM.contains("drifting away from `เรา` to `ผม` or `โบคุ`"));
    }

    #[test]
    fn translator_prompt_rejects_duplicate_parenthetical_term_renderings() {
        assert!(TRANSLATOR_SYSTEM.contains("`อุตสึร็อก (Utsu-Rock)`"));
        assert!(TRANSLATOR_SYSTEM.contains("ให้ใช้เพียง `อุตสึร็อก`"));
        assert!(TRANSLATOR_SYSTEM.contains("`new_terms[].translated_term`"));
        assert!(TRANSLATOR_SYSTEM.contains("ห้ามต่อท้ายคำอ่าน คำเดิม โรมาจิ"));
        assert!(TRANSLATOR_SYSTEM.contains("ยกเว้นเฉพาะ HARD_LOCKED"));
    }

    #[test]
    fn thai_prompts_keep_decision_criteria_that_change_behavior() {
        assert!(TRANSLATOR_SYSTEM.contains("ยามาดะ ทาโร่"));
        assert!(TRANSLATOR_SYSTEM.contains("アグリさん"));
        assert!(TRANSLATOR_SYSTEM.contains("ห้ามบังคับสรรพนามข้ามจุดที่มุมมองเปลี่ยนแล้ว"));
        assert!(
            TRANSLATOR_SYSTEM.contains("อย่ายุบทุกเสียง") || TRANSLATOR_SYSTEM.contains("ยุบทุกเสียง")
        );
        assert!(TRANSLATOR_SYSTEM.contains("ซิสคอน"));
        assert!(TRANSLATOR_SYSTEM.contains("เพอร์เฟกต์ (Perfect)"));
        assert!(TRANSLATOR_SYSTEM.contains("ปีศักราช"));
        assert!(TRANSLATOR_SYSTEM.contains("สามคน"));
        assert!(TRANSLATOR_SYSTEM.contains("ไม่ผิด"));
        assert!(TRANSLATOR_SYSTEM.contains("มอบให้กัน"));
        assert!(TRANSLATOR_SYSTEM.contains("บรรยากาศเย็นลงอย่างสมบูรณ์"));

        assert!(REVIEWER_SYSTEM.contains("アグリさん"));
        assert!(REVIEWER_SYSTEM.contains("ซิสคอน"));
        assert!(REVIEWER_SYSTEM.contains("ยามาดะ ทาโร่"));
        assert!(REVIEWER_SYSTEM.contains("มอบให้กัน"));
        assert!(REVIEWER_SYSTEM.contains("Do not assume the protagonist is the narrator"));
        assert!(ORCHESTRATOR_SYSTEM.contains("All `translated_*` fields are Thai"));
    }

    #[test]
    fn english_prompts_target_native_reader_taste_and_neutral_fields() {
        assert!(TRANSLATOR_SYSTEM_ENGLISH.contains("native English-language light-novel readers"));
        assert!(TRANSLATOR_SYSTEM_ENGLISH.contains("translationese"));
        assert!(TRANSLATOR_SYSTEM_ENGLISH.contains("do not replace Japanese culture"));
        assert!(TRANSLATOR_SYSTEM_ENGLISH.contains("`translated_name`/`translated_term`"));
        assert!(REVIEWER_SYSTEM_ENGLISH.contains("professionally published English prose"));
        assert!(REVIEWER_SYSTEM_ENGLISH.contains("gratuitous Westernization"));
        assert!(PREPASS_SYSTEM_ENGLISH.contains("MUST contain English target renderings"));
        assert!(
            COHERENCE_SYSTEM_ENGLISH
                .to_lowercase()
                .contains("cross-chunk")
        );
        assert!(ORCHESTRATOR_SYSTEM_ENGLISH.contains("All `translated_*` fields"));
    }

    #[test]
    fn german_prompts_are_genre_neutral_with_locked_terms() {
        // Genre-neutral: no book-specific setting, names, or terminology anywhere.
        for p in [
            TRANSLATOR_SYSTEM_GERMAN,
            REVIEWER_SYSTEM_GERMAN,
            PREPASS_SYSTEM_GERMAN,
            COHERENCE_SYSTEM_GERMAN,
            ORCHESTRATOR_SYSTEM_GERMAN,
        ] {
            for banned in [
                "Lord of the Mysteries",
                "Victorian",
                "Steampunk",
                "cosmic horror",
                "Klein Moretti",
                "Tingen",
                "Backlund",
                "Nachtfalken",
                "Grauer Nebel",
                "Seher-Pfad",
                "Sequenz",
                "Beyonder",
            ] {
                assert!(!p.contains(banned), "German prompt leaks {banned}");
            }
        }
        assert!(TRANSLATOR_SYSTEM_GERMAN.contains("whatever genre and setting"));
        assert!(TRANSLATOR_SYSTEM_GERMAN.contains("Sie/Du"));
        assert!(TRANSLATOR_SYSTEM_GERMAN.contains("CHARACTERS address forms"));
        assert!(TRANSLATOR_SYSTEM_GERMAN.contains("translationese"));
        assert!(TRANSLATOR_SYSTEM_GERMAN.contains("Protected:yes"));
        assert!(TRANSLATOR_SYSTEM_GERMAN.contains("„…"));
        assert!(REVIEWER_SYSTEM_GERMAN.contains("professionally published German prose"));
        assert!(REVIEWER_SYSTEM_GERMAN.contains("Sie/Du"));
        assert!(REVIEWER_SYSTEM_GERMAN.contains("mojibake"));
        assert!(PREPASS_SYSTEM_GERMAN.contains("MUST contain German target renderings"));
        assert!(PREPASS_SYSTEM_GERMAN.contains("Sie/Du address forms"));
        assert!(
            COHERENCE_SYSTEM_GERMAN
                .to_lowercase()
                .contains("cross-chunk")
        );
        assert!(ORCHESTRATOR_SYSTEM_GERMAN.contains("flag_continuity_note"));
        assert!(ORCHESTRATOR_SYSTEM_GERMAN.contains("Protected:yes"));
        assert!(ORCHESTRATOR_SYSTEM_GERMAN.contains("All `translated_*` fields are German"));
    }

    #[test]
    fn german_dispatch_selects_german_prompts() {
        assert_eq!(
            translator_system(TargetLanguage::German),
            TRANSLATOR_SYSTEM_GERMAN
        );
        assert_eq!(
            reviewer_system(TargetLanguage::German),
            REVIEWER_SYSTEM_GERMAN
        );
        assert_eq!(
            orchestrator_system(TargetLanguage::German),
            ORCHESTRATOR_SYSTEM_GERMAN
        );
        assert_eq!(
            prepass_system(TargetLanguage::German),
            PREPASS_SYSTEM_GERMAN
        );
        assert_eq!(
            coherence_system(TargetLanguage::German),
            COHERENCE_SYSTEM_GERMAN
        );
    }

    #[test]
    fn repair_prompt_carries_draft_and_findings() {
        let msg = super::build_repair_user_for_draft("Sie geht.", "register mismatch: du");
        assert!(msg.contains("<DRAFT>"));
        assert!(msg.contains("Sie geht."));
        assert!(msg.contains("<AUDIT>"));
        assert!(msg.contains("register mismatch: du"));
        assert!(msg.contains("ONLY the flagged defects"));
    }

    #[test]
    fn curator_prompts_stay_additive_genre_neutral_and_dispatched() {
        for prompt in [CURATOR_SYSTEM, CURATOR_SYSTEM_ENGLISH, CURATOR_SYSTEM_GERMAN] {
            assert!(prompt.contains("additive only"), "{prompt:.60}");
            assert!(prompt.contains("curator_result"), "{prompt:.60}");
            assert!(prompt.contains("protected terms are locks"), "{prompt:.60}");
            assert!(prompt.contains("never flip an established one"), "{prompt:.60}");
            for forbidden in ["Klein", "Moriarty", "Gehrman", "Sherlock", "Moretti"] {
                assert!(!prompt.contains(forbidden), "lore name leaked: {forbidden}");
            }
        }
        assert_eq!(curator_system(TargetLanguage::German), CURATOR_SYSTEM_GERMAN);
        assert_eq!(curator_system(TargetLanguage::English), CURATOR_SYSTEM_ENGLISH);
        assert_eq!(curator_system(TargetLanguage::Thai), CURATOR_SYSTEM);
        assert_eq!(
            curator_system_for_source(TargetLanguage::German, SourceLanguage::Japanese),
            CURATOR_SYSTEM_GERMAN
        );
        let noted = curator_system_for_source(TargetLanguage::German, SourceLanguage::English);
        assert!(noted.contains(CURATOR_SYSTEM_GERMAN), "{noted:.80}");
        assert!(noted.contains("not Japanese"), "{noted:.80}");
    }
}
