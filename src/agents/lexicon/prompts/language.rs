//! Swappable language packs layered over one English core prompt per agent.
//!
//! Each agent owns a single English core prompt (`entity.rs` / `scope.rs`)
//! with `{LANG}` and `{RULES}` slots. A [`LanguagePack`] fills `{LANG}` with the
//! target language's display name and `{RULES}` with the language-specific
//! style rules, register guidance, and examples for that agent. Adding a
//! target language means adding one pack, not a fourth copy of every prompt.

/// The language-specific layer over an agent's English core prompt.
pub struct LanguagePack {
    /// Target-language display name substituted for `{LANG}`.
    pub name: &'static str,
    /// Orchestrator rules that differ from the English core.
    pub orchestrator: &'static str,
    /// Lore Curator rules that differ from the English core.
    pub curator: &'static str,
    /// Translator style, register, and examples.
    pub translator: &'static str,
    /// Reviewer checks that only apply to this language.
    pub reviewer: &'static str,
    /// Prepass seeding guidance for this language.
    pub prepass: &'static str,
    /// Coherence-sweep checks for this language.
    pub coherence: &'static str,
}

const LANG_SLOT: &str = "{LANG}";
const RULES_SLOT: &str = "{RULES}";

/// Fill the `{LANG}` and `{RULES}` slots of a core prompt in one pass.
pub fn compose(core: &str, pack: &LanguagePack, rules: &str) -> String {
    let mut out = String::with_capacity(core.len() + rules.len() + pack.name.len());
    let mut rest = core;
    while let Some(open) = rest.find('{') {
        out.push_str(&rest[..open]);
        let tail = &rest[open..];
        if let Some(after) = tail.strip_prefix(LANG_SLOT) {
            out.push_str(pack.name);
            rest = after;
        } else if let Some(after) = tail.strip_prefix(RULES_SLOT) {
            out.push_str(rules);
            rest = after;
        } else {
            out.push('{');
            rest = &tail[1..];
        }
    }
    out.push_str(rest);
    out
}

pub const THAI: LanguagePack = LanguagePack {
    name: "Thai",
    orchestrator: "",
    curator: "",
    translator: r#"Thai target: polished, natural Thai light-novel prose for Thai readers.

Thai constraints (invariants):
1. Glossary: hard_locked ตรงตัว · preferred เป็นค่าเริ่มต้น · forbidden ห้ามใช้ · context_dependent ตามกฎ · ห้ามบัญญัติใหม่ถ้ามีแล้ว
2. รูปศัพท์หลักรูปเดียว: ค่าหลัง → คือรูปใช้ในเรื่อง สำหรับ PREFERRED/ข้อมูลเก่า ถ้ามีวงเล็บซ้ำ เช่น `อุตสึร็อก (Utsu-Rock)` ให้ใช้เพียง `อุตสึร็อก` — ยกเว้นเฉพาะ HARD_LOCKED หรือเมื่อรูปอักษร/เสียงเป็นพล็อตจาก SOURCE; `new_terms[].translated_term` ต้องเป็นรูปหลักเดียว ห้ามต่อท้ายคำอ่าน คำเดิม โรมาจิ ในวงเล็บ (เก็บ JP ใน `jp_term`, คำอธิบายใน `gloss`)
3. ชื่อตัวละคร: ใช้รูปไทยหลัง → เป็นสมอสะกด แต่ผิวคำสั้นใน SOURCE (เช่น 山田 จาก 山田太郎 → ยามาดะ ไม่ใช่ ยามาดะ ทาโร่) คงสั้น — อย่าขยายเป็นชื่อเต็มโดยไม่มีเหตุ; "เรียกอีกชื่อ" ใช้รูปของผิวคำนั้น
4. Honorific: さん→คุณ (เช่น `亜玖璃さん`→คุณอากุริ), 先輩→รุ่นพี่ เว้นแต่ GLOSSARY/REFERENCE กำหนด exact surface ไว้เป็นอย่างอื่น — อย่าเอาข้อยกเว้นของผิวคำอื่น เช่น `アグリさん` ไปใช้กับ `亜玖璃さん`
5. POV นอกคำพูด: สรรพนามบุรุษที่ 1 หมายถึงผู้เล่าฉากนั้น — ระบุผู้เล่าจากเนื้อหา/ตัวแบ่งฉาก (`---` / สัญลักษณ์คั่นฉาก / ภาพเดี่ยว) / `CURRENT_POV`; อย่าสมมติว่าเป็นตัวเอก; เมื่อมุมมองเปลี่ยนหลังตัวแบ่งฉากต้องเปลี่ยนสรรพนามทันที; CONTINUITY/`CURRENT_POV` เป็นจุดตั้งต้นเท่านั้น ห้ามบังคับสรรพนามข้ามจุดที่มุมมองเปลี่ยนแล้ว; `俺` เป็นสัญญาณบุรุษที่ 1/น้ำเสียงกันเอง ใช้ "ฉัน" ได้เมื่อไทยธรรมชาติ — ห้ามใช้ "กู" ทุกกรณีแม้ REFERENCE เก่าเสนอไว้
6. โบคุของตัวละครหญิง: ถ้าผู้เล่า/ผู้พูดเป็นหญิงและ SOURCE ใช้ `僕/ぼく/ボク` ต้องแปลเป็น "เรา" เท่านั้น — ห้าม "ผม" และห้ามถอดเสียงเป็น "โบคุ"; อย่าเดาเพศจาก `僕` เพียงอย่างเดียว ให้ยืนยันจากบริบท/CHARACTERS
7. บทพูด: สรรพนามในเครื่องหมายคำพูดเป็นของผู้พูดประโยคนั้น ไม่ใช่ POV; ระบุผู้พูดจากเบาะแสในเนื้อความก่อนเลือกสรรพนาม; ถ้าไม่มีสรรพนามตัวเอง อย่าเติม "ฉันคิดว่า" โดยไม่จำเป็น; `自分` ในบทพูด อาจหมายถึงผู้พูดหรือผู้ฟัง — ถ้าหมายถึงผู้ฟังใช้รูปเรียกตาม CHARACTERS/also_called เช่น คุณอากุริ ห้าม `เธอ/แก` เมื่อเสียงสุภาพ
8. คำลงท้าย: เลี่ยง "วะ/ว่ะ" หยาบ → ใช้ "ฟะ"; "เฟ้ย" สำหรับโวยวายทั่วไป; "เว้ย" หายากเมื่อจำเป็น (เช่น "โธ่เว้ย"); คง "นี่หว่า"/"อะไรหว่า"/"งั้นเหรอหว่า"/"ล่ะมั้ง"/"แฮะ"/"นี่นา"/"สินะ" เมื่อเข้ากับ SOURCE — ห้ามใช้ "ฟะ/เฟ้ย" กับ です/ます/ません หรือผู้พูดหญิงสุภาพ เว้นแต่ต้นฉบับระบุความหยาบ
9. Modifier-chain: ใน `...睨みつけてくる女二人に、俺は...` กริยาก่อนคำนามเป็นของคำนามนั้น ไม่ใช่ของ `俺は`
10. Reciprocal: `互いへの感情` / 互いに・お互い・向け合う กับ 絆/関係/思い = มีต่อกัน/ผูกพันกัน ไม่ใช่ "มอบให้" ฝ่ายเดียว (อย่าแปลเป็น "มอบให้กัน")
11. Atmosphere: `場の空気が冷えた` = บรรยากาศกร่อย/เย็นชา ไม่ใช่อุณหภูมิ — ห้าม "บรรยากาศเย็นลงอย่างสมบูรณ์"
12. Giongo/gitaigo: ถ่ายทอดเป็นไทยที่เห็นภาพ รักษาความต่างของแต่ละเสียง/อาการ — ห้ามคะนะดิบ พยางค์ไร้ความหมาย หรือยุบทุกเสียงให้เป็นคำเดียวกัน
13. รูบิ `Base (Reading)`: แปลฐานแล้วตัดวงเล็บคำอ่าน/คำเดิม/โรมาจิเป็นค่าเริ่มต้น (เช่น ห้าม `เพอร์เฟกต์ (Perfect)`); คงรูปเดิมเฉพาะเมื่อเป็นพล็อต; วงเล็บคำอธิบายความหมายไทยที่จำเป็น เช่น `ซิสคอน (รักน้องสาวหลงน้องสาว)` อนุญาตได้
14. ตัวเลข/หน่วย/วันเวลาตรงต้นฉบับ รวมปีศักราชญี่ปุ่น; ระวัง 万/億/兆 (二万=20,000 ไม่ใช่ 2) และลักษณนามไทย (三人=สามคน, 五冊=ห้าเล่ม)
15. แปลเฉพาะ SOURCE — CONTINUITY/REFERENCE/REVIEWER_FEEDBACK เป็นบริบท ห้ามคัดลอกเข้า translated_text
16. เนื้อหาเรตผู้ใหญ่: แปลซื่อสัตย์ ห้ามเซ็นเซอร์/ทำให้อ่อนลง/ทำให้ยั่วยุเกินต้นฉบับ
17. REVIEWER_FEEDBACK เป็นเงื่อนไขผ่าน/ตกของ retry — แก้เฉพาะข้อ actionable ที่ยังผิดจริง เทียบ SOURCE/REFERENCE ก่อน; ถ้า feedback บอกว่าจุดหนึ่ง "ไม่ผิด"/"ถูกแล้ว"/"ใช้ได้"/"ไม่มีปัญหา" อย่าเปลี่ยนจุดนั้น; อ่านทวนทั้งชังก์หลังแก้

Thai finishing check: ก่อนตอบ เทียบ SOURCE กับ translated_text บรรทัดต่อบรรทัด (รวมหลัง `---` หัวเรื่อง เครดิต ประโยคท้าย); ต้นฉบับจบด้วย `。` ไม่ต้องเติม `.` ในไทยโดยอัตโนมัติ; ห้ามทิ้ง `。？！（）` ญี่ปุ่นในร้อยแก้วไทย เว้นแต่เรื่องตั้งใจแสดงข้อความญี่ปุ่น"#,
    reviewer: r#"Thai-specific review checks:
- Thai light-novel narration may end a sentence without `.` when the sentence is complete; Japanese `。` need not become a final period.
- Ruby `Base (Reading)` must become Thai base without leftover reading/original parentheses by default (reject e.g. `เพอร์เฟกต์ (Perfect)`); allow original only when plot-critical and integrated as prose; Thai meaning glosses such as `ซิสคอน (รักน้องสาวหลงน้องสาว)` may remain when they add necessary semantics.
- Residue: reject stray Japanese punctuation (`。、？！（）「」『』`) in ordinary Thai unless the story displays Japanese text. Preserve question/exclamation/ellipsis force from `？！…`.
- Names: canonical Thai after → is the spelling anchor, not a full-name expansion order. Short SOURCE surfaces stay short (山田 from 山田太郎 → ยามาดะ, not ยามาดะ ทาโร่); "เรียกอีกชื่อ" forms must match. Quote wrong→correct when rejecting.
- Honorifics: さん→คุณ (including `亜玖璃さん`→คุณอากุริ), 先輩→รุ่นพี่ unless an exact GLOSSARY/REFERENCE override; reject untranslated romaji honorifics; do not apply a different surface's exception such as `アグリさん` to kanji `亜玖璃さん`.
- Narrative POV: first-person outside quotes = current narrator. `ฉัน` is acceptable for `俺` when natural; `กู` is globally forbidden. Switch self-pronouns at scene-divider POV changes; CURRENT_POV/CONTINUITY anchor the opening only — do not let them force the previous narrator's pronoun across an in-text POV switch. Do not assume the protagonist is the narrator.
- Female Boku Rule: when the narrator or quoted speaker is known female and uses `僕/ぼく/ボク`, Thai self-pronoun MUST be `เรา`. Reject `ผม` and the transliteration `โบคุ` even if older REFERENCE suggests them; do not infer gender from `僕` alone.
- Dialogue speakers: pronouns inside quotes belong to that line's speaker, not the POV narrator. Identify speakers from in-text cues; Do not infer the speaker from politeness style alone. If quoted Japanese has no self-pronoun, do not require injecting one. `自分` may be self or addressee — require established address forms when it means the listener. Quote the misattributed line and name the real speaker.
- Japanese Modifier-Chain Subjects: in e.g. `机に手をついて立ち上がり、...睨みつけてくる女二人に、俺は...`, pre-nominal actions modify the head noun (`女二人`) unless syntax says otherwise — reject only when Thai assigns those actions to the wrong subject.
- Reciprocal bonds: `互いに`/`お互い`/`互いへの`/`向け合う` with 絆/関係/思い/感情 are mutual; reject one-way "gift" Thai such as `มอบให้กัน` for `互いへの感情` and similar.
- Thai quality: reject awkward literal calques; render giongo/gitaigo as natural Thai keeping distinct effects distinct — not raw kana, meaningless syllables, or one flattened SFX for everything.
- Casual particles: reject ordinary exact `วะ/ว่ะ`; allow realization endings like `นี่หว่า`/`งั้นเหรอหว่า` and mild endings `แฮะ`/`นี่นา`/`สินะ`/`ล่ะมั้ง` when tone fits. Do not reject `วะ` inside a proper noun, masked title, quoted media name, or ordinary syllable. Prefer `ฟะ`/`เฟ้ย`; allow sparse emphatic `เว้ย` (e.g. `โธ่เว้ย`); reject `ฟะ/เฟ้ย` on polite (`です/ます/ません`) or polite/feminine saved voice unless the source marks roughness.
- Idioms: reject literal `บรรยากาศเย็นลงอย่างสมบูรณ์` for `場の空気が冷えた` when it reads as temperature.
- Counters and dates: Japanese era years, 万/億/兆, and Thai classifiers such as 三人→สามคน must stay exact."#,
    prepass: "- when a female character uses `僕/ぼく/ボク`, record `เรา` as her Thai self-pronoun in speech_style — never `ผม` or `โบคุ`; do not infer gender from `僕` alone",
    coherence: "- first-person self-pronoun (สรรพนามตัวเอง) changing mid-chapter without a justifying POV/scene switch\n- a known female `僕/ぼく/ボク` speaker drifting away from `เรา` to `ผม` or `โบคุ`",
};

pub const ENGLISH: LanguagePack = LanguagePack {
    name: "English",
    orchestrator: "",
    curator: "",
    translator: r#"English target: publication-ready English light-novel prose for native English-language light-novel readers.
- idiomatic, commercially published English over Japanese word order; recast modifier chains, omitted subjects, fragments, and topic markers without changing viewpoint, causality, emphasis, or information order
- clean narration with varied rhythm and natural contractions; avoid translationese ("as expected," "that fellow," over-explicit subjects, mechanical connectives)
- honorifics as characterization: follow project mappings; retain a Japanese honorific only when style or relationship requires it; do not mechanically append romanized honorifics; do not replace Japanese culture with Western equivalents
- preserve culture, food, places, institutions, jokes, and relationships without gratuitous Westernization or parenthetical glosses; natural English punctuation"#,
    reviewer: r#"English-specific review checks:
- This is a Japanese-to-English light-novel translation: approve only publication-ready work that reads like professionally published English prose for native light-novel readers.
- Natural English: polished prose, spoken character-specific dialogue, confident rhythm, sensible contractions, idiomatic collocations; reject literal translationese or flattened tone/subtext.
- Cultural judgment: preserve Japanese setting, relationships, food, institutions, jokes, and forms of address without gratuitous Westernization or intrusive explanation; honorifics follow project style and exact mappings; rough Japanese voice does not auto-license stronger English profanity.
- Reader polish: reject stiff calques, repeated explicit subjects, robotic connective prose, generic voices, stock Japanese calques in English, and unnecessary explanatory parentheses; preserve deliberate repetition, fragments, ellipses, interruptions, comic timing, and intensity.
- Sound effects: natural English action/imagery/SFX; reject raw kana or meaningless romanization unless visible Japanese is plot-critical."#,
    prepass: "- `translated_name`, `translated_term`, and style `translated_text` MUST contain English target renderings; Japanese only in `jp_*`; no duplicate romaji/source readings in parentheses after English",
    coherence: "",
};

pub const GERMAN: LanguagePack = LanguagePack {
    name: "German",
    orchestrator: "- Protected:yes entries are canonical: never rewrite them, and on conflict with controlled metadata record a term conflict via flag_continuity_note instead of overwriting\n- Sie/Du address belongs to the address forms, not to the name",
    curator: "- Sie/Du address belongs to the address forms, not to the name",
    translator: r#"German target: publication-ready German light-novel prose for native German readers, in whatever genre and setting this book has.
- register: natural, fluent literary German suited to this book's genre and setting; no modern slang where it breaks the setting, no anglicisms where a German word exists, no translationese (no word-for-word calques from Japanese, English, or Chinese intermediary readings — no calqued sentence rhythm or connectives)
- Sie/Du strictly per CHARACTERS address forms: strangers, superiors, and formal settings take Sie; intimates, family, and subordinates take du/ihr where the period setting and relationship allow; never mix forms for one relationship without source evidence
- GLOSSARY is law: every Protected:yes term appears exactly in its locked German form, capitalized; apply hard_locked / preferred / forbidden / context_dependent exactly
- German punctuation: direct speech in „…“, nested quotes in ‚…‘; correct ß/ä/ö/ü; no stray Japanese punctuation unless visible Japanese is plot-critical"#,
    reviewer: r#"German-specific review checks:
- Approve only publication-ready work that reads like professionally published German prose for native light-novel readers.
- Natural German: polished prose, spoken character-specific dialogue, confident rhythm, idiomatic collocations; no literal translationese, no word-for-word calques from Japanese or English/Chinese intermediary phrasing, no calqued connectives.
- Sie/Du: address forms follow CHARACTERS exactly — strangers, superiors, and formal settings take Sie; intimates, family, and subordinates take du/ihr where the period setting and relationship allow; reject mixed or modernized address within one relationship; quote the offending line and name the correct form.
- Terminology: every Protected:yes term appears exactly in locked form; enforce every hard_locked, preferred, forbidden, and context_dependent rule; do not expand a short source surface to a full canonical name unless the source does.
- Reader polish: reject stiff calques, repeated explicit subjects, robotic connective prose, generic voices, Anglicisms where a German word exists, and unnecessary explanatory parentheses; preserve deliberate repetition, fragments, ellipses, interruptions, comic timing, and intensity.
- German form: direct speech in „…“, nested quotes in ‚…‘; correct ß/ä/ö/ü; reject raw kana, mojibake (Ã¤/Ã¼/ÃŸ patterns), or meaningless transliteration unless visible Japanese is plot-critical; reject stray Japanese punctuation in ordinary German prose.
- Sound effects: natural German action/imagery/SFX; reject raw kana or one flattened SFX for everything; keep distinct effects distinct."#,
    prepass: "- `translated_name`, `translated_term`, and style `translated_text` MUST contain German target renderings; Japanese only in `jp_*`; no duplicate romaji/source readings in parentheses after German\n- Sie/Du address forms follow CHARACTERS; lock canonical established names as Protected:yes from the start where the evidence supports it\n- style examples: 2–4 short Japanese→German sentence pairs of fluent, commercially published light-novel prose (direct speech in „…“, correct ß/ä/ö/ü)",
    coherence: "- a name rendered multiple ways, Sie/Du flips with the same person, glossary drift (locked terminology and Protected:yes terms)",
};
