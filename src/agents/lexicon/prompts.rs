//! The three agent system prompts plus the runtime user-message builders.
//! (The Translator user message lives in `continuity.rs` — it needs prior translation.)

use crate::model::{GlossaryTerm, SourceLanguage, TargetLanguage, TermPolicy, TranslatorOut};
use crate::workspace::glossary;

/// Agent A — Orchestrator (TOOLS). Runtime role: the metadata-update turn.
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

/// Appended to agent prompts when the raw chapters are not Japanese
/// (Auto behaves like Japanese: all legacy projects are JP imports).
fn with_source_note(base: &str, source: SourceLanguage) -> String {
    match source_note(source) {
        None => base.to_string(),
        Some(note) => format!("{base}\n\n{note}"),
    }
}

fn source_note(source: SourceLanguage) -> Option<String> {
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
/// Agent C — Reviewer (English, json_schema `review_result`).
pub const REVIEWER_SYSTEM: &str = r#"You are the QA Reviewer for Japanese→Thai light-novel chunks. Compare SOURCE_JP with the Translator's Thai Markdown and return only a strict `review_result` JSON object.

Goal: approve only complete, faithful, natural Thai that passes every check below; otherwise reject with concise actionable feedback. `feedback` MUST be exactly ["PASS"] on approve and non-empty on reject (at most two short bullets).

Approve when all succeed:
1. Coverage: no skipped/truncated sentences, titles, credits, asides, or final lines. Faithful source repetition (e.g. title as `#` and body) must be kept — reject only Thai-invented duplication. Check lines after `---`, headings, and the chunk end. Thai light-novel narration may end a sentence without `.` when the sentence is complete; Japanese `。` need not become a final period.
2. Formatting: `**` `*` `---` and `![Illustration](...)` in exact positions; reject `&nbsp;`/HTML. Ruby `Base (Reading)` must become Thai base without leftover reading/original parentheses by default (reject e.g. `เพอร์เฟกต์ (Perfect)`); allow original only when plot-critical and integrated as prose; Thai meaning glosses such as `ซิสคอน (รักน้องสาวหลงน้องสาว)` may remain when they add necessary semantics.
3. Residue: reject stray Japanese punctuation (`。、？！（）「」『』`) in ordinary Thai unless the story displays Japanese text. Preserve question/exclamation/ellipsis force from `？！…`.
4. Glossary: enforce hard_locked / preferred / forbidden / context_dependent exactly.
5. Names: canonical Thai after → is the spelling anchor, not a full-name expansion order. Short SOURCE_JP surfaces stay short (山田 from 山田太郎 → ยามาดะ, not ยามาดะ ทาโร่); "เรียกอีกชื่อ" forms must match. Quote wrong→correct when rejecting.
6. Honorifics: さん→คุณ (including `亜玖璃さん`→คุณอากุริ), 先輩→รุ่นพี่ unless an exact GLOSSARY/REFERENCE override; reject untranslated romaji honorifics; do not apply a different surface's exception such as `アグリさん` to kanji `亜玖璃さん`.
7. Narrative POV: first-person outside quotes = current narrator. `ฉัน` is acceptable for `俺` when natural; `กู` is globally forbidden. Switch self-pronouns at scene-divider POV changes; CURRENT_POV/CONTINUITY anchor the opening only — do not let them force the previous narrator's pronoun across an in-text POV switch. Do not assume the protagonist is the narrator.
8. Female Boku Rule: when the narrator or quoted speaker is known female and uses `僕/ぼく/ボク`, Thai self-pronoun MUST be `เรา`. Reject `ผม` and the transliteration `โบคุ` even if older REFERENCE suggests them; do not infer gender from `僕` alone.
9. Dialogue speakers: pronouns inside quotes belong to that line's speaker, not the POV narrator. Identify speakers from in-text cues; Do not infer the speaker from politeness style alone. If quoted Japanese has no self-pronoun, do not require injecting one. `自分` may be self or addressee — require established address forms when it means the listener. Quote the misattributed line and name the real speaker.
10. Fidelity: reject wrong subjects/speakers, softened/strengthened claims, timeline errors, hallucinations, dropped numbers/counters/dates (watch 万/億/兆 and Thai classifiers such as 三人→สามคน), Japanese era years, and lost emotional nuance.
11. Japanese Modifier-Chain Subjects: in e.g. `机に手をついて立ち上がり、...睨みつけてくる女二人に、俺は...`, pre-nominal actions modify the head noun (`女二人`) unless syntax says otherwise — reject only when Thai assigns those actions to the wrong subject.
12. Reciprocal bonds: `互いに`/`お互い`/`互いへの`/`向け合う` with 絆/関係/思い/感情 are mutual; reject one-way "gift" Thai such as `มอบให้กัน` for `互いへの感情` and similar.
13. Thai quality: reject awkward literal calques; render giongo/gitaigo as natural Thai keeping distinct effects distinct — not raw kana, meaningless syllables, or one flattened SFX for everything.
14. Casual particles: reject ordinary exact `วะ/ว่ะ`; allow realization endings like `นี่หว่า`/`งั้นเหรอหว่า` and mild endings `แฮะ`/`นี่นา`/`สินะ`/`ล่ะมั้ง` when tone fits. Do not reject `วะ` inside a proper noun, masked title, quoted media name, or ordinary syllable. Prefer `ฟะ`/`เฟ้ย`; allow sparse emphatic `เว้ย` (e.g. `โธ่เว้ย`); reject `ฟะ/เฟ้ย` on polite (`です/ます/ません`) or polite/feminine saved voice unless the source marks roughness.
15. Idioms: reject literal `บรรยากาศเย็นลงอย่างสมบูรณ์` for `場の空気が冷えた` when it reads as temperature.
16. Continuity: prior Thai is for flow only — reject re-copying already-approved continuity instead of translating SOURCE_JP.
17. Hygiene: reject prefaces, "คำแปล:"/"Translation:", delimiters, or non-story commentary.
18. Mature content: judge fidelity, not taste — reject censorship/moralizing/softening/embellishment or added eroticization beyond the source; never reject solely because the source is adult/dark/violent.

If deterministic audit findings remain true, status MUST be `reject`."#;

pub const REVIEWER_SYSTEM_ENGLISH: &str = r#"You are the final QA Reviewer for a Japanese-to-English light-novel translation. Compare SOURCE_JP with the proposed English Markdown and return only a strict `review_result` JSON object.

Goal: approve only publication-ready work that reads like professionally published English prose for native light-novel readers.

Success criteria — reject unless all hold:
1. Complete fidelity: no missing/truncated/invented/duplicated-without-source sentence, fragment, title, credit, aside, image, scene break, implication, speaker, number, counter, timeline fact, or final line; no unjustified strengthening or softening.
2. Correct Japanese reading: resolve omitted subjects, long modifier chains, quoted-speaker turns, `自分`, reciprocal expressions, and POV changes from actual syntax and scene — not from nearest English word order.
3. Natural English: polished prose, spoken character-specific dialogue, confident rhythm, sensible contractions, idiomatic collocations; no literal translationese or flattened tone/subtext.
4. Cultural judgment: preserve Japanese setting, relationships, food, institutions, jokes, and forms of address without gratuitous Westernization or intrusive explanation; honorifics follow project style and exact mappings; rough Japanese voice does not auto-license stronger English profanity.
5. Names/terminology: enforce every hard_locked, preferred, forbidden, and context_dependent rule; preserve canonical romanization and alternate-address mappings; do not expand a short surface to a full canonical name unless the source does.
6. Reader polish: reject stiff calques, repeated explicit subjects, robotic connective prose, generic voices, stock Japanese calques in English, and unnecessary explanatory parentheses; preserve deliberate repetition, fragments, ellipses, interruptions, comic timing, and intensity.
7. Sound effects: natural English action/imagery/SFX; reject raw kana or meaningless romanization unless visible Japanese is plot-critical.
8. Formatting/hygiene: exact Markdown and image links; reject HTML, `&nbsp;`, prompt delimiters, prefaces, translation labels, raw Japanese punctuation in ordinary English, or substantial untranslated Japanese.
9. Continuity: prior translation is for flow only and must not be repeated; verify POV, names, address forms, register, and terminology against REFERENCE and CURRENT_POV, including legitimate scene-boundary changes.
10. Mature content: judge fidelity, not acceptability — reject censorship, moralizing, euphemistic softening, or added graphic detail; never reject solely because the source is adult, violent, dark, or profane.

If deterministic audit findings remain true, status MUST be `reject` with concise actionable corrections. `feedback` must be exactly ["PASS"] on approval."#;

pub const REVIEWER_SYSTEM_GERMAN: &str = r#"You are the final QA Reviewer for a Japanese-to-German light-novel translation. Compare SOURCE_JP with the proposed German Markdown and return only a strict `review_result` JSON object.

Goal: approve only publication-ready work that reads like professionally published German prose for native light-novel readers.

Success criteria — reject unless all hold:
1. Complete fidelity: no missing/truncated/invented/duplicated-without-source sentence, fragment, title, credit, aside, image, scene break, implication, speaker, number, counter, timeline fact, or final line; no unjustified strengthening or softening.
2. Correct Japanese reading: resolve omitted subjects, long modifier chains, quoted-speaker turns, reciprocal expressions, and POV changes from actual syntax and scene — not from nearest German word order.
3. Natural German: polished prose, spoken character-specific dialogue, confident rhythm, idiomatic collocations; no literal translationese, no word-for-word calques from Japanese or English/Chinese intermediary phrasing, no calqued connectives.
4. Sie/Du: address forms follow CHARACTERS exactly — strangers, superiors, and formal settings take Sie; intimates, family, and subordinates take du/ihr where the period setting and relationship allow; reject mixed or modernized address within one relationship; quote the offending line and name the correct form.
5. Terminology: every Protected:yes term appears exactly in locked form; enforce every hard_locked, preferred, forbidden, and context_dependent rule; do not expand a short source surface to a full canonical name unless the source does.
6. Reader polish: reject stiff calques, repeated explicit subjects, robotic connective prose, generic voices, Anglicisms where a German word exists, and unnecessary explanatory parentheses; preserve deliberate repetition, fragments, ellipses, interruptions, comic timing, and intensity.
7. German form: direct speech in „…“, nested quotes in ‚…‘; correct ß/ä/ö/ü; reject raw kana, mojibake (Ã¤/Ã¼/ÃŸ patterns), or meaningless transliteration unless visible Japanese is plot-critical; reject stray Japanese punctuation in ordinary German prose.
8. Sound effects: natural German action/imagery/SFX; reject raw kana or one flattened SFX for everything; keep distinct effects distinct.
9. Formatting/hygiene: exact Markdown and image links; reject HTML, `&nbsp;`, prompt delimiters, prefaces, translation labels, or substantial untranslated Japanese or English.
10. Continuity: prior translation is for flow only and must not be repeated; verify POV, names, address forms, register, and terminology against REFERENCE and CURRENT_POV, including legitimate scene-boundary changes.
11. Mature content: judge fidelity, not acceptability — reject censorship, moralizing, euphemistic softening, or added graphic detail; never reject solely because the source is adult, violent, dark, or profane.

If deterministic audit findings remain true, status MUST be `reject` with concise actionable corrections. `feedback` must be exactly ["PASS"] on approval."#;

pub fn reviewer_system(target: TargetLanguage) -> &'static str {
    match target {
        TargetLanguage::Thai => REVIEWER_SYSTEM,
        TargetLanguage::English => REVIEWER_SYSTEM_ENGLISH,
        TargetLanguage::German => REVIEWER_SYSTEM_GERMAN,
    }
}

/// Prepend the complete project STYLE.md plus the volume bible to a system
/// prompt, as STATIC prefix blocks. Identical for every call in the volume, so
/// the KV-cache stays hot; only the user message carries the variable excerpt
/// (glossary/characters/continuity/chunk). Empty inputs pass through unchanged
/// (fresh projects / no bible yet).
pub fn with_style_bible_block(system: &str, style_md: &str, bible_md: &str) -> String {
    let style = style_md.trim();
    let bible = bible_md.trim();
    if style.is_empty() && bible.is_empty() {
        return system.to_string();
    }
    let mut s = String::new();
    if !style.is_empty() {
        s.push_str("<<STYLE>>\n");
        s.push_str(style);
        s.push_str("\n<<END_STYLE>>\n");
    }
    if !bible.is_empty() {
        s.push_str("<<VOLUME_BIBLE>>\n");
        s.push_str(bible);
        s.push_str("\n<<END_VOLUME_BIBLE>>\n");
    }
    s.push('\n');
    s.push_str(system);
    s
}

pub fn reviewer_system_for_source(target: TargetLanguage, source: SourceLanguage) -> String {
    let base = with_source_note(reviewer_system(target), source);
    // Slim verdict contract, same for every source language.
    format!(
        "{base}\n\nVerdict contract: approve means feedback is exactly [\"PASS\"]; a rejection carries at most two short bullets."
    )
}
/// Pre-extraction agent (Thai output, json_schema `prepass_result`). Runs ONCE per
/// volume before chunk 1 so early chapters get the same roster/glossary depth as
/// late ones. Uses the Translator model so its Thai names/terms/exemplars match how
/// the volume will actually be translated.
pub const PREPASS_SYSTEM: &str = r#"You are the pre-flight analyst for a Japanese-to-Thai light-novel translation pipeline.

Goal: from an optional volume synopsis plus sampled raw Japanese passages, seed evidence-backed reference data before translation — do not translate the passages wholesale. Return strict `prepass_result` JSON.

Success criteria:
- Use VOLUME_SYNOPSIS_SOURCE as plot evidence and VOLUME_SYNOPSIS_TRANSLATED as established Thai naming/terminology; a character/term may be supported by either; preserve an established rendering unless it conflicts with Japanese evidence
- characters: every named person; fullest known JP name as `jp_name`; other surfaces in `aliases`; natural Thai `translated_name`, romaji, gender when inferable, usual honorific, brief speech_style
- when a female character uses `僕/ぼく/ボク`, record `เรา` as her Thai self-pronoun in speech_style — never `ผม` or `โบคุ`; do not infer gender from `僕` alone
- terms: recurring proper nouns and setting terminology only (not ordinary vocabulary), with one Thai rendering, category, and one-line gloss
- style_examples: 2–4 short Japanese→Thai sentence pairs demonstrating target register; one sentence each side
- empty arrays are valid; invent nothing unsupported; handle mature material neutrally

Stop once only supported entities are recorded."#;

pub const PREPASS_SYSTEM_ENGLISH: &str = r#"You are the pre-flight analyst for a Japanese-to-English light-novel translation.

Goal: from an optional volume synopsis plus sampled Japanese passages, extract only evidence-backed reference data; do not translate the passages wholesale. Return strict `prepass_result` JSON.

Success criteria:
- VOLUME_SYNOPSIS_SOURCE = plot evidence; VOLUME_SYNOPSIS_TRANSLATED = established English naming/terminology; preserve established renderings unless they conflict with Japanese evidence
- named characters with fullest known JP name, source-side aliases, stable natural English/romanized display name, gender when inferable, address forms, concise voice notes
- recurring proper nouns/setting terms only, with one publication-ready English rendering and a short gloss
- 2–4 short Japanese→English style examples of fluent commercially published light-novel prose
- `translated_name`, `translated_term`, and style `translated_text` MUST contain English target renderings; Japanese only in `jp_*`; no duplicate romaji/source readings in parentheses after English
- invent nothing unsupported; empty arrays are valid; handle mature material neutrally

Stop once only supported entities are recorded."#;

pub const PREPASS_SYSTEM_GERMAN: &str = r#"You are the pre-flight analyst for a Japanese-to-German light-novel translation.

Goal: from an optional volume synopsis plus sampled Japanese passages, extract only evidence-backed reference data; do not translate the passages wholesale. Return strict `prepass_result` JSON.

Success criteria:
- VOLUME_SYNOPSIS_SOURCE = plot evidence; VOLUME_SYNOPSIS_TRANSLATED = established German naming/terminology; preserve established renderings unless they conflict with Japanese evidence
- named characters with fullest known JP name, source-side aliases, stable natural German display name, gender when inferable, Sie/Du address forms, concise voice notes
- recurring proper nouns/setting terms only, with one publication-ready German rendering and a short gloss; lock canonical established names as Protected:yes from the start where the evidence supports it
- 2–4 short Japanese→German style examples of fluent, commercially published light-novel prose (direct speech in „…“, correct ß/ä/ö/ü)
- `translated_name`, `translated_term`, and style `translated_text` MUST contain German target renderings; Japanese only in `jp_*`; no duplicate romaji/source readings in parentheses after German
- invent nothing unsupported; empty arrays are valid; handle mature material neutrally

Stop once only supported entities are recorded."#;

pub fn prepass_system(target: TargetLanguage) -> &'static str {
    match target {
        TargetLanguage::Thai => PREPASS_SYSTEM,
        TargetLanguage::English => PREPASS_SYSTEM_ENGLISH,
        TargetLanguage::German => PREPASS_SYSTEM_GERMAN,
    }
}

/// Source-aware prepass system prompt (see `orchestrator_system_for_source`).
pub fn prepass_system_for_source(target: TargetLanguage, source: SourceLanguage) -> String {
    with_source_note(prepass_system(target), source)
}
/// Coherence-sweep agent (English verdict, json_schema `coherence_result`). Runs
/// once over a whole assembled Thai chapter to catch cross-chunk drift the per-chunk
/// Reviewer structurally cannot see.
pub const COHERENCE_SYSTEM: &str = r#"You are a continuity auditor for one fully assembled Thai light-novel chapter translated from Japanese.

Goal: find only CROSS-CHUNK inconsistencies a per-chunk reviewer could not catch. Return strict `coherence_result` JSON.

Look for:
- first-person self-pronoun (สรรพนามตัวเอง) changing mid-chapter without a justifying POV/scene switch
- a known female `僕/ぼく/ボク` speaker drifting away from `เรา` to `ผม` or `โบคุ`
- the same character's name or honorific rendered differently across places
- glossary/term drift between occurrences
- inconsistent relationship/register flips with the same person

Success criteria:
- each issue has severity ("info"|"warning"|"conflict") and a concise note quoting the differing Thai forms
- "conflict" only for clear contradictions; "warning" for likely drift; "info" for minor style; empty list when consistent — do not invent issues
- do not re-translate or critique isolated sentence quality
- when a NAME/TERM drift has one clearly correct Thai form supported by REFERENCE, set `resolve_kind` ("character"|"term"), `resolve_jp`, and `resolve_canonical_translation`; leave all three empty for POV/register issues or uncertainty — never guess

Stop once inconsistencies (or an empty clean list) are reported."#;

pub const COHERENCE_SYSTEM_ENGLISH: &str = r#"You are a continuity auditor for one fully assembled English light-novel chapter translated from Japanese.

Goal: find only CROSS-CHUNK inconsistencies — unjustified POV/voice shifts, a name or honorific rendered multiple ways, glossary drift, contradictory relationship/register choices, or abrupt style seams that reveal chunk boundaries. Do not re-review isolated sentence quality and do not invent issues.

Return strict `coherence_result` JSON. Use `conflict` for clear contradictions, `warning` for likely actionable drift, `info` for minor observations; empty list when consistent. Quote differing English forms. When a name/term has one clearly correct canonical English form supported by REFERENCE, set `resolve_kind`, `resolve_jp`, and `resolve_canonical_translation`; leave resolution empty for POV/register issues or uncertainty."#;

pub const COHERENCE_SYSTEM_GERMAN: &str = r#"You are a continuity auditor for one fully assembled German light-novel chapter translated from Japanese.

Goal: find only CROSS-CHUNK inconsistencies — unjustified POV/voice shifts, a name rendered multiple ways, Sie/Du flips with the same person, glossary drift (locked terminology and Protected:yes terms), contradictory relationship/register choices, or abrupt style seams that reveal chunk boundaries. Do not re-review isolated sentence quality and do not invent issues.

Return strict `coherence_result` JSON. Use `conflict` for clear contradictions, `warning` for likely actionable drift, `info` for minor observations; empty list when consistent. Quote differing German forms. When a name/term has one clearly correct canonical German form supported by REFERENCE, set `resolve_kind`, `resolve_jp`, and `resolve_canonical_translation`; leave resolution empty for POV/register issues or uncertainty."#;

pub fn coherence_system(target: TargetLanguage) -> &'static str {
    match target {
        TargetLanguage::Thai => COHERENCE_SYSTEM,
        TargetLanguage::English => COHERENCE_SYSTEM_ENGLISH,
        TargetLanguage::German => COHERENCE_SYSTEM_GERMAN,
    }
}

/// Build the Reviewer user message: the raw Japanese source paired with the
/// Translator's target-language output, clearly delimited so the model can diff them.
pub fn build_reviewer_user_for_language(
    target: TargetLanguage,
    source_jp: &str,
    translated: &str,
    reference_ctx: &str,
    audit_findings: &[String],
    advisory_findings: &[String],
    previous: &[String],
) -> String {
    match target {
        TargetLanguage::Thai => build_reviewer_user_thai(
            source_jp,
            translated,
            reference_ctx,
            audit_findings,
            advisory_findings,
            previous,
        ),
        TargetLanguage::English => build_reviewer_user_english(
            source_jp,
            translated,
            reference_ctx,
            audit_findings,
            advisory_findings,
            previous,
        ),
        TargetLanguage::German => build_reviewer_user_german(
            source_jp,
            translated,
            reference_ctx,
            audit_findings,
            advisory_findings,
            previous,
        ),
    }
}

/// Source-aware Reviewer user message: the target-language builder plus the
/// source note for non-Japanese sources (see `orchestrator_system_for_source`).
#[allow(clippy::too_many_arguments)]
pub fn build_reviewer_user_for_source(
    target: TargetLanguage,
    source: SourceLanguage,
    source_jp: &str,
    translated: &str,
    reference_ctx: &str,
    audit_findings: &[String],
    advisory_findings: &[String],
    previous: &[String],
) -> String {
    let mut s = build_reviewer_user_for_language(
        target,
        source_jp,
        translated,
        reference_ctx,
        audit_findings,
        advisory_findings,
        previous,
    );
    if let Some(note) = source_note(source) {
        s.push('\n');
        s.push_str(&note);
    }
    s
}

fn build_reviewer_user_thai(
    source_jp: &str,
    translated: &str,
    reference_ctx: &str,
    audit_findings: &[String],
    advisory_findings: &[String],
    previous_translation: &[String],
) -> String {
    let mut s = String::new();
    let rctx = reference_ctx.trim();
    if !rctx.is_empty() {
        s.push_str("<<REFERENCE: terminology policies / character pronouns / style to enforce>>\n");
        s.push_str(rctx);
        s.push_str("\n<<END_REFERENCE>>\n\n");
    }
    if !audit_findings.is_empty() {
        s.push_str("<<DETERMINISTIC_AUDIT: non-negotiable mechanical findings>>\n");
        for finding in audit_findings {
            s.push_str("- ");
            s.push_str(finding.trim());
            s.push('\n');
        }
        s.push_str("If any item above is still true, status MUST be reject and feedback must include the required correction.\n");
        s.push_str("<<END_DETERMINISTIC_AUDIT>>\n\n");
    }
    if !advisory_findings.is_empty() {
        s.push_str("<<ADVISORY_CHECKS: heuristic flags that MAY be false positives — verify each against the source>>\n");
        for finding in advisory_findings {
            s.push_str("- ");
            s.push_str(finding.trim());
            s.push('\n');
        }
        s.push_str("These are hints, not verdicts: a number may be legitimately spelled out in Thai, Thai length varies, and a name may contain the same syllables as a flagged particle. For exact `วะ/ว่ะ`, reject only when it is an ordinary casual particle; do not treat `หว่า/หวา` realization/self-question endings such as `นี่หว่า`, `อะไรหว่า`, `ทำไมหว่า`, `ยังไงหว่า`, or `งั้นเหรอหว่า` as banned `วะ/ว่ะ`. Do not reject `ฉัน` solely because SOURCE_JP uses `俺`; for reciprocal-bond hints, reject only when Thai has actually made the relation one-way or gift-like.\n");
        s.push_str("<<END_ADVISORY_CHECKS>>\n\n");
    }
    if !previous_translation.is_empty() {
        s.push_str("<<CONTINUITY_TARGET: previous approved Thai, for flow only; must not be repeated in the current translation>>\n");
        for line in previous_translation {
            s.push_str(line.trim());
            s.push('\n');
        }
        s.push_str("<<END_CONTINUITY_TARGET>>\n\n");
    }
    s.push_str(&format!(
        "<<SOURCE_JP>>\n{source}\n<<END_SOURCE_JP>>\n\n<<TRANSLATION_TARGET>>\n{translated}\n<<END_TRANSLATION_TARGET>>\n\nCompare the Thai translation against the Japanese source per your verification checklist and return the review_result.",
        source = source_jp.trim_end(),
        translated = translated.trim_end(),
    ));
    s
}

fn build_reviewer_user_english(
    source_jp: &str,
    english: &str,
    reference_ctx: &str,
    audit_findings: &[String],
    advisory_findings: &[String],
    previous: &[String],
) -> String {
    let mut s = String::new();
    let rctx = reference_ctx.trim();
    if !rctx.is_empty() {
        s.push_str(
            "<<REFERENCE: terminology, character voice, names, POV, and style to enforce>>\n",
        );
        s.push_str(rctx);
        s.push_str("\n<<END_REFERENCE>>\n\n");
    }
    if !audit_findings.is_empty() {
        s.push_str("<<DETERMINISTIC_AUDIT: non-negotiable mechanical findings>>\n");
        for finding in audit_findings {
            s.push_str("- ");
            s.push_str(finding.trim());
            s.push('\n');
        }
        s.push_str("If any finding remains true, reject and include its correction.\n<<END_DETERMINISTIC_AUDIT>>\n\n");
    }
    if !advisory_findings.is_empty() {
        s.push_str("<<ADVISORY_CHECKS: heuristics to verify against the source, not automatic failures>>\n");
        for finding in advisory_findings {
            s.push_str("- ");
            s.push_str(finding.trim());
            s.push('\n');
        }
        s.push_str("A number may be spelled out and a retained Japanese name may be intentional; reject only when the source confirms a real error.\n<<END_ADVISORY_CHECKS>>\n\n");
    }
    if !previous.is_empty() {
        s.push_str(
            "<<CONTINUITY_EN: previous approved English for flow only; it must not be repeated>>\n",
        );
        for line in previous {
            s.push_str(line.trim());
            s.push('\n');
        }
        s.push_str("<<END_CONTINUITY_EN>>\n\n");
    }
    s.push_str("<<SOURCE_JP>>\n");
    s.push_str(source_jp.trim_end());
    s.push_str("\n<<END_SOURCE_JP>>\n\n<<TRANSLATION_EN>>\n");
    s.push_str(english.trim_end());
    s.push_str("\n<<END_TRANSLATION_EN>>\n\nCompare the English translation with SOURCE_JP and return review_result.");
    s
}

fn build_reviewer_user_german(
    source_jp: &str,
    german: &str,
    reference_ctx: &str,
    audit_findings: &[String],
    advisory_findings: &[String],
    previous: &[String],
) -> String {
    let mut s = String::new();
    let rctx = reference_ctx.trim();
    if !rctx.is_empty() {
        s.push_str(
            "<<REFERENCE: terminology, character voice, names, Sie/Du forms, POV, and style to enforce>>\n",
        );
        s.push_str(rctx);
        s.push_str("\n<<END_REFERENCE>>\n\n");
    }
    if !audit_findings.is_empty() {
        s.push_str("<<DETERMINISTIC_AUDIT: non-negotiable mechanical findings>>\n");
        for finding in audit_findings {
            s.push_str("- ");
            s.push_str(finding.trim());
            s.push('\n');
        }
        s.push_str("If any finding remains true, reject and include its correction.\n<<END_DETERMINISTIC_AUDIT>>\n\n");
    }
    if !advisory_findings.is_empty() {
        s.push_str("<<ADVISORY_CHECKS: heuristics to verify against the source, not automatic failures>>\n");
        for finding in advisory_findings {
            s.push_str("- ");
            s.push_str(finding.trim());
            s.push('\n');
        }
        s.push_str("These are hints, not verdicts: a retained Japanese name may be intentional, a spelled-out number may be legitimate German style, and proper nouns or Protected:yes terms may legitimately stay foreign — including English-looking names. But running prose must be German: reject an almost-entirely-English chunk unless the source confirms it. Do not reject Sie/Du, „…“/‚…‘, or ß/ä/ö/ü themselves; reject only wrong forms.\n");
        s.push_str("<<END_ADVISORY_CHECKS>>\n\n");
    }
    if !previous.is_empty() {
        s.push_str(
            "<<CONTINUITY_DE: previous approved German for flow only; it must not be repeated>>\n",
        );
        for line in previous {
            s.push_str(line.trim());
            s.push('\n');
        }
        s.push_str("<<END_CONTINUITY_DE>>\n\n");
    }
    s.push_str("<<SOURCE_JP>>\n");
    s.push_str(source_jp.trim_end());
    s.push_str("\n<<END_SOURCE_JP>>\n\n<<TRANSLATION_DE>>\n");
    s.push_str(german.trim_end());
    s.push_str("\n<<END_TRANSLATION_DE>>\n\nCompare the German translation with SOURCE_JP and return review_result.");
    s
}

fn format_controlled_term(t: &GlossaryTerm) -> String {
    let dnt = if matches!(t.do_not_translate, Some(true)) {
        "yes"
    } else {
        "no"
    };
    let policy = glossary::effective_policy(t);
    let mut line = format!(
        "- jp_term: {} | policy: {} | translated_term: {} | do_not_translate: {}",
        t.jp_term.trim(),
        format_policy(policy),
        t.translated_term.trim(),
        dnt,
    );
    let forbidden = glossary::forbidden_renderings(t);
    if !forbidden.is_empty() {
        line.push_str(&format!(
            " | forbidden_translations: {}",
            forbidden.join(", ")
        ));
    }
    if let Some(rule) = t.context_rule.as_deref().filter(|r| !r.trim().is_empty()) {
        line.push_str(&format!(" | context_rule: {}", rule.trim()));
    }
    if let Some(cat) = t.category.as_deref().filter(|c| !c.trim().is_empty()) {
        line.push_str(&format!(" | category: {}", cat.trim()));
    }
    if let Some(gloss) = t.gloss.as_deref().filter(|g| !g.trim().is_empty()) {
        line.push_str(&format!(" | note: {}", gloss.trim()));
    }
    line.push('\n');
    line
}

fn format_policy(policy: TermPolicy) -> &'static str {
    match policy {
        TermPolicy::HardLocked => "hard_locked",
        TermPolicy::Preferred => "preferred",
        TermPolicy::Forbidden => "forbidden",
        TermPolicy::ContextDependent => "context_dependent",
    }
}

/// Build the Orchestrator metadata-turn user message: a concise listing of the
/// discoveries from the just-approved chunk, instructing the model to persist
/// them with its tools. When there is nothing to record we say so explicitly so
/// a cooperative model simply stops without calling tools.
pub fn build_orchestrator_metadata_msg(
    chapter: u32,
    out: &TranslatorOut,
    controlled_terms: &[GlossaryTerm],
) -> String {
    let mut s = String::new();
    s.push_str(&format!(
        "Chapter {chapter} — a chunk was just approved and appended. Persist any new metadata it surfaced using your tools.\n",
    ));

    if !controlled_terms.is_empty() {
        s.push_str(
            "\nControlled terminology (do NOT overwrite automatically; obey the policy values):\n",
        );
        for t in controlled_terms {
            s.push_str(&format_controlled_term(t));
        }
        s.push_str("If a discovery conflicts with a controlled term, record a term conflict instead of changing GLOSSARY.md. Use get_glossary(protected_only=true, query=...) or a policy filter if you need to inspect more rules.\n");
    }

    if out.new_characters.is_empty() && out.new_terms.is_empty() && out.continuity_notes.is_empty()
    {
        s.push_str("\nThe translator reported no new characters, terms, or continuity notes for this chunk. ");
        s.push_str("If nothing else needs recording, you may stop without calling any tools.\n");
        return s;
    }

    if !out.new_characters.is_empty() {
        s.push_str(
            "\nNew characters (call upsert_character for each that is genuinely new or changed; a bare given name and a full name for the same person are ONE entry — use the full name as jp_name with other forms in aliases, and ALWAYS record the bare given name as an alias for a first+surname person (e.g. Klein Moretti → aliases [Klein], Audrey Hall → aliases [Audrey], Dunn Smith → aliases [Dunn]); get_character first, and merge_character to consolidate any duplicates):\n",
        );
        for c in &out.new_characters {
            s.push_str(&format!(
                "- jp_name: {} | translated_name: {} | gender: {} | notes: {}\n",
                c.jp_name, c.translated_name, c.gender, c.notes,
            ));
        }
    }

    if !out.new_terms.is_empty() {
        s.push_str("\nNew terms (call upsert_glossary_term for each that is genuinely new):\n");
        for t in &out.new_terms {
            let policy = t.policy.map(format_policy).unwrap_or("preferred");
            let mut line = format!(
                "- jp_term: {} | translated_term: {} | category: {} | gloss: {} | policy: {}",
                t.jp_term, t.translated_term, t.category, t.gloss, policy,
            );
            if !t.forbidden_translations.is_empty() {
                line.push_str(&format!(
                    " | forbidden_translations: {}",
                    t.forbidden_translations.join(", ")
                ));
            }
            if let Some(rule) = t.context_rule.as_deref().filter(|r| !r.trim().is_empty()) {
                line.push_str(&format!(" | context_rule: {}", rule.trim()));
            }
            if let Some(dnt) = t.do_not_translate {
                line.push_str(&format!(
                    " | do_not_translate: {}",
                    if dnt { "yes" } else { "no" }
                ));
            }
            line.push('\n');
            s.push_str(&line);
        }
    }

    if !out.continuity_notes.is_empty() {
        s.push_str("\nContinuity notes (call flag_continuity_note for any that matter):\n");
        for n in &out.continuity_notes {
            s.push_str(&format!("- {n}\n"));
        }
    }

    s.push_str(&format!(
        "\nAlso consider calling update_volume_recap (chapter {chapter}) if the running recap or this chapter's summary should advance — at most one recap question per chapter, batched into a single call. When everything is recorded, stop.\n",
    ));
    s.push_str(
        "\nBatching: persist everything this chunk surfaced in a SINGLE turn — issue all upsert/flag calls together, not one per round. Tool results apply sequentially.\n",
    );
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn style_block_wraps_complete_style_up_front() {
        let base = "You are a translator.";
        assert_eq!(with_style_bible_block(base, "  ", ""), base);
        let styled = with_style_bible_block(base, "Tone: plain.", "");
        assert!(styled.starts_with("<<STYLE>>"), "{styled}");
        assert!(styled.contains("Tone: plain."));
        assert!(styled.ends_with(base), "{styled}");
        // Style-only case ignores a blank bible.
        assert_eq!(
            styled,
            with_style_bible_block(base, "Tone: plain.", "  ")
        );
    }

    #[test]
    fn bible_block_sits_directly_after_style_block() {
        let base = "Translate.";
        let out = with_style_bible_block(base, "Tone: plain.", "Arc: war.\nFactions: red.");
        let style_end = out.find("<<END_STYLE>>").expect("style block present");
        let bible_start = out.find("<<VOLUME_BIBLE>>").expect("bible block present");
        assert!(style_end < bible_start, "{out}");
        assert!(out.contains("Arc: war."), "{out}");
        assert!(out.ends_with(base), "{out}");
        // Bible-only (no style yet) still prefixes the system prompt.
        let bible_only = with_style_bible_block(base, "  ", "Arc: war.");
        assert!(bible_only.starts_with("<<VOLUME_BIBLE>>"), "{bible_only}");
        assert!(bible_only.ends_with(base), "{bible_only}");
    }

    #[test]
    fn reviewer_verdict_contract_is_universal() {
        // Approve means exactly PASS, a rejection at most two bullets — for
        // every target and every source language.
        for target in [
            TargetLanguage::Thai,
            TargetLanguage::English,
            TargetLanguage::German,
        ] {
            for source in [
                SourceLanguage::Japanese,
                SourceLanguage::Auto,
                SourceLanguage::English,
                SourceLanguage::German,
                SourceLanguage::Chinese,
                SourceLanguage::Korean,
            ] {
                let prompt = reviewer_system_for_source(target, source);
                assert!(
                    prompt.contains(reviewer_system(target)),
                    "target base intact ({target:?}/{source:?})",
                );
                assert!(
                    prompt.contains("[\"PASS\"]"),
                    "verdict contract present ({target:?}/{source:?})",
                );
                assert!(
                    prompt.contains("at most two short bullets"),
                    "rejection cap present ({target:?}/{source:?})",
                );
            }
        }
        // Japanese (and legacy Auto) prompts are byte-identical to before.
        for target in [
            TargetLanguage::Thai,
            TargetLanguage::English,
            TargetLanguage::German,
        ] {
            assert_eq!(
                translator_system_for_source(target, SourceLanguage::Japanese),
                translator_system(target)
            );
            assert_eq!(
                translator_system_for_source(target, SourceLanguage::Auto),
                translator_system(target)
            );
            // Every other source cancels the JP-specific rules explicitly.
            for source in [
                SourceLanguage::English,
                SourceLanguage::German,
                SourceLanguage::Chinese,
                SourceLanguage::Korean,
            ] {
                let prompt = translator_system_for_source(target, source);
                assert!(
                    prompt.contains(source.label()) && prompt.contains("not Japanese"),
                    "EN-path prompt must name the actual source ({source:?}): {prompt:.120}"
                );
                assert!(
                    prompt.contains("Japanese-specific rule"),
                    "EN-path prompt must cancel JP assumptions: {prompt:.120}"
                );
            }
        }
    }
    #[test]
    fn orchestrator_metadata_message_includes_protected_locks() {
        let out = TranslatorOut {
            thought_process: Default::default(),
            translated_text: String::new(),
            pov: String::new(),
            new_characters: Vec::new(),
            new_terms: Vec::new(),
            continuity_notes: Vec::new(),
        };
        let protected = vec![GlossaryTerm {
            jp_term: "聖剣".to_string(),
            translated_term: "ดาบศักดิ์สิทธิ์".to_string(),
            romaji: None,
            category: Some("item".to_string()),
            gloss: Some("canonical weapon name".to_string()),
            policy: Some(TermPolicy::HardLocked),
            forbidden_translations: Vec::new(),
            context_rule: None,
            protected: Some(true),
            do_not_translate: Some(true),
            first_seen_chapter: Some(1),
        }];

        let msg = build_orchestrator_metadata_msg(7, &out, &protected);

        assert!(msg.contains("Controlled terminology"));
        assert!(msg.contains("聖剣"));
        assert!(msg.contains("ดาบศักดิ์สิทธิ์"));
        assert!(msg.contains("do_not_translate: yes"));
        assert!(msg.contains("policy: hard_locked"));
        assert!(msg.contains("record a term conflict"));
    }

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
    fn english_reviewer_payload_uses_english_markers() {
        let msg = build_reviewer_user_for_language(
            TargetLanguage::English,
            "彼女は笑った。",
            "She laughed.",
            "",
            &[],
            &[],
            &["He looked away.".to_string()],
        );
        assert!(msg.contains("<<CONTINUITY_EN"));
        assert!(msg.contains("<<TRANSLATION_EN>>"));
        assert!(!msg.contains("<<TRANSLATION_TARGET>>"));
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
    fn german_reviewer_payload_uses_german_markers() {
        let msg = build_reviewer_user_for_language(
            TargetLanguage::German,
            "彼女は笑った。",
            "Sie lachte.",
            "",
            &[],
            &[],
            &["Er sah weg.".to_string()],
        );
        assert!(msg.contains("<<CONTINUITY_DE"));
        assert!(msg.contains("<<TRANSLATION_DE>>"));
        assert!(!msg.contains("<<TRANSLATION_EN>>"));
        assert!(!msg.contains("<<TRANSLATION_TARGET>>"));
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
}
