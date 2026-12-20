// Pure Lexicon derivations — port of the Streamlit helpers in
// `web_ui/components/fs.py` (`parse_import_lines`, `normalize_policy`, …)
// and `web_ui/views/lexicon.py` (style templates/budget). No Solid/DOM.
import type { CharacterRow, GlossaryRow } from "./api.ts";

export const DASH = "—";
export const STYLE_LINE_CAP = 45;

export const GLOSSARY_POLICIES = ["preferred", "strict", "do-not-translate"];
export const CATEGORY_OPTIONS = [
  "character",
  "title",
  "skill",
  "potion",
  "item",
  "location",
  "organization",
  "concept",
  "honorific",
  "other",
];
export const REGISTERS = ["Du", "Sie", DASH];

/** UI policy from any stored cell (`normalize_policy` mirror). */
export function normalizePolicy(value: string | undefined): string {
  const t = (value ?? "").trim().toLowerCase();
  if (["strict", "hard locked", "hard-locked", "hardlocked"].includes(t)) return "strict";
  if (["do-not-translate", "do not translate", "forbidden"].includes(t)) return "do-not-translate";
  if (["preferred", "context dependent", "context-dependent", ""].includes(t)) return "preferred";
  if (t.includes("hard") || t === "strict") return "strict";
  if (t.includes("forbid") || t.replaceAll("-", " ").includes("not translate")) return "do-not-translate";
  return "preferred";
}

/** Loose bool cell (`normalize_flag` mirror). */
export function normalizeFlag(value: string | boolean | undefined): boolean {
  if (typeof value === "boolean") return value;
  return ["yes", "y", "true", "1", "x", "✓", "on"].includes((value ?? "").trim().toLowerCase());
}

export function undash(value: string | undefined): string {
  const t = (value ?? "").trim();
  return t === "" || t === DASH ? "" : t;
}

/** Split a `| a | b |` row on unescaped pipes (`_split_md_row` mirror). */
export function splitMdRow(line: string): string[] {
  let s = line.trim();
  if (s.startsWith("|")) s = s.slice(1);
  if (s.endsWith("|") && !s.endsWith("\\|")) s = s.slice(0, -1);
  const cells: string[] = [];
  let cur = "";
  let esc = false;
  for (const ch of s) {
    if (esc) {
      cur += ch;
      esc = false;
    } else if (ch === "\\") {
      esc = true;
    } else if (ch === "|") {
      cells.push(cur.trim());
      cur = "";
    } else {
      cur += ch;
    }
  }
  if (esc) cur += "\\";
  cells.push(cur.trim());
  return cells;
}

export function isSepLine(line: string): boolean {
  const s = line.trim();
  if (!s.startsWith("|") || !s.endsWith("|")) return false;
  const inner = s.replaceAll("|", "").replaceAll(" ", "").replaceAll(":", "");
  return inner.length > 0 && [...inner].every((c) => c === "-");
}

/** `Name (a, b)` -> (Name, [a, b]); also full-width parens. */
export function splitJpAliases(cell: string): [string, string[]] {
  const t = undash(cell);
  for (const [op, cl] of [["(", ")"], ["（", "）"]] as const) {
    if (t.endsWith(cl) && t.includes(op)) {
      const idx = t.slice(0, -cl.length).lastIndexOf(op);
      const name = t.slice(0, idx).trim();
      if (name) {
        const aliases = t
          .slice(idx + op.length, -cl.length)
          .split(",")
          .map((a) => a.trim())
          .filter(Boolean);
        return [name, aliases];
      }
    }
  }
  return [t, []];
}

/** `Target [jp→tr, …]` -> (Target, [jp, …]). */
export function splitTranslated(cell: string): [string, string[]] {
  const t = undash(cell);
  if (t.endsWith("]") && t.includes(" [")) {
    const idx = t.slice(0, -1).lastIndexOf(" [");
    const name = t.slice(0, idx).trim();
    if (name) {
      const jps = t
        .slice(idx + 2, -1)
        .split(",")
        .map((e) => e.split("→")[0].trim())
        .filter(Boolean);
      return [name, jps];
    }
  }
  return [t, []];
}

export function blankGlossaryRow(): GlossaryRow {
  return {
    key: "",
    source: "",
    target: "",
    romaji: "",
    category: "",
    policy: "preferred",
    protected: false,
    do_not_translate: false,
    forbidden: "",
    first_ch: "",
    notes: "",
    term_policy: "",
    context_rule: "",
  };
}

export function blankCharacterRow(): CharacterRow {
  return {
    key: "",
    id: "",
    character: "",
    target: "",
    aliases: "",
    register: "",
    notes: "",
    romaji: "",
    gender: "",
    honorific: "",
    first_ch: "",
    relations_text: "",
    relationships: [],
    also_called: [],
  };
}

function filled(textFields: string[], flags: boolean[]): boolean {
  return flags.some(Boolean) || textFields.some((f) => f.trim() !== "" && f.trim() !== DASH);
}

export function isBlankGlossaryRow(row: GlossaryRow): boolean {
  return !filled(
    [row.source, row.target, row.romaji, row.category, row.forbidden, row.first_ch, row.notes],
    [row.protected, row.do_not_translate],
  );
}

export function isBlankCharacterRow(row: CharacterRow): boolean {
  return !filled(
    [row.id, row.character, row.target, row.aliases, row.register, row.notes, row.romaji, row.gender, row.honorific, row.first_ch],
    [],
  );
}

function importGlossary(cells: string[]): GlossaryRow {
  const p = cells.map(undash);
  if (p.length >= 9) {
    const pol = normalizePolicy(p[4]);
    return {
      ...blankGlossaryRow(),
      source: p[0],
      target: p[1],
      romaji: p[2],
      category: p[3],
      policy: pol,
      protected: pol === "strict",
      do_not_translate: normalizeFlag(p[5]),
      forbidden: p[6],
      first_ch: undash(p[7]),
      notes: p[8],
    };
  }
  while (p.length < 4) p.push("");
  return { ...blankGlossaryRow(), source: p[0], target: p[1], category: p[2], notes: p[3] };
}

function importCharacter(cells: string[]): CharacterRow {
  const p = cells.map(undash);
  if (p.length >= 10) {
    const [char, a0] = splitJpAliases(cells[1]);
    const [tgt, a1] = splitTranslated(cells[2]);
    const seen = [...new Set([...a0, ...a1])];
    return {
      ...blankCharacterRow(),
      id: p[0],
      character: char,
      target: tgt,
      romaji: p[3],
      gender: p[4],
      honorific: p[5],
      register: p[6],
      relations_text: p[7],
      first_ch: undash(p[8]),
      notes: p[9],
      aliases: seen.join(", "),
    };
  }
  while (p.length < 3) p.push("");
  return { ...blankCharacterRow(), character: p[0], target: p[1], notes: p[2] };
}

/**
 * Pasted lines -> row dicts (`parse_import_lines` mirror). Accepts
 * `A | B | C` triples and full Markdown rows; header/separator lines
 * and blank rows are dropped.
 */
export function parseImportLines(text: string, kind: "glossary" | "characters"): GlossaryRow[] | CharacterRow[] {
  const glossary: GlossaryRow[] = [];
  const characters: CharacterRow[] = [];
  for (const raw of (text || "").split("\n")) {
    const line = raw.trim();
    if (!line || isSepLine(line) || line.includes("日本語")) continue;
    const cells = line.includes("|") ? splitMdRow(line) : [line];
    if (kind === "characters") characters.push(importCharacter(cells));
    else glossary.push(importGlossary(cells));
  }
  return kind === "characters"
    ? characters.filter((r) => !isBlankCharacterRow(r))
    : glossary.filter((r) => !isBlankGlossaryRow(r));
}

/** Glossary grid filter: search text + scope + category (`_filter_glossary` mirror). */
export function filterGlossary(
  rows: GlossaryRow[],
  args: { query: string; scope: "all" | "protected"; category: string },
): GlossaryRow[] {
  const q = args.query.trim().toLowerCase();
  return rows.filter((row) => {
    if (args.scope === "protected" && !row.protected) return false;
    if (args.category !== "all" && row.category !== args.category) return false;
    if (!q) return true;
    return [row.source, row.target, row.romaji, row.notes].some((f) => f.toLowerCase().includes(q));
  });
}

/** Characters grid filter: search over name/target/aliases. */
export function filterCharacters(rows: CharacterRow[], query: string): CharacterRow[] {
  const q = query.trim().toLowerCase();
  if (!q) return rows;
  return rows.filter((row) =>
    [row.character, row.target, row.aliases].some((f) => f.toLowerCase().includes(q)),
  );
}

/** 45-line style budget: green < cap−7, orange ≤ cap, red above. */
export function styleBudgetStatus(count: number, cap: number = STYLE_LINE_CAP): "ok" | "warn" | "bad" {
  if (count < cap - 7) return "ok";
  return count <= cap ? "warn" : "bad";
}

/** Normalize a stored target language to a style-template key (`_artifact_lang`). */
export function artifactLang(raw: string | undefined): string {
  const value = (raw ?? "").trim().toLowerCase();
  const byLong: Record<string, string> = {
    german: "de",
    english: "en",
    french: "fr",
    japanese: "ja",
    chinese: "zh",
    korean: "ko",
    thai: "th",
  };
  if (value in byLong) return byLong[value];
  const code = value.slice(0, 2);
  return ["de", "en", "fr", "ja", "zh", "ko", "th"].includes(code) ? code : "en";
}

const STYLE_TEMPLATES: Record<string, Record<string, string>> = {
  de: {
    "Erzählstimme & Tempus": "- Erzählstimme und Tempus dieses Buchs hier festhalten.",
    "Anrede (Du/Sie)": "- Anrede: …",
    "Deutsche Typografie": "- Wörtliche Rede in „…“, Zitate im Zitat in ‚…‘.",
    "Eigennamen & Titel": "- Eigennamen und Titel: …",
  },
  en: {
    "Voice & tense": "- Record this book's narrative voice and tense here.",
    "Address forms": "- Address forms: … (honorifics, self-pronouns, forms of address)",
    "Typography": "- Direct speech in “…” quotes; keep punctuation consistent.",
    "Names & titles": "- Names and titles: … (spelling, order, established forms)",
  },
  fr: {
    "Voix et temps": "- Consignez ici la voix narrative et le temps de ce livre.",
    "Formes d'adresse": "- Formes d'adresse : … (honorifiques, pronoms, appellations)",
    "Typographie": "- Discours direct entre « … » ; ponctuation uniforme.",
    "Noms et titres": "- Noms et titres : … (orthographe, ordre, formes établies)",
  },
  ja: {
    "語り口と時制": "- 本書の語り口と時制をここに記録してください。",
    "呼称": "- 呼称：…（敬称、自称、呼びかけ）",
    "表記": "- 会話文と引用符の規則、句読点を統一してください。",
    "名前と題名": "- 名前と題名：…（表記、順序、定型）",
  },
  zh: {
    "叙述声音与时态": "- 在此记录本书的叙述声音与时态。",
    "称呼形式": "- 称呼形式：…（敬称、自称、称谓）",
    "排版标点": "- 直接引语与嵌套引号保持统一，标点一致。",
    "名称与标题": "- 名称与标题：…（拼写、顺序、既定形式）",
  },
  ko: {
    "서술 목소리와 시제": "- 이 책의 서술 목소리와 시제를 여기에 기록하세요.",
    "호칭 형태": "- 호칭 형태: …(경어, 1인칭, 호칭)",
    "타이포그래피": "- 직접 화법과 중첩 인용 부호를 통일하고 구두점을 일관되게 유지하세요.",
    "이름과 제목": "- 이름과 제목: …(철자, 순서, 확립된 형태)",
  },
  th: {
    "น้ำเสียงและกาล": "- บันทึกน้ำเสียงการเล่าและกาลของเรื่องไว้ที่นี่",
    "รูปแบบการเรียกขาน": "- รูปแบบการเรียกขาน: … (คำลงท้าย สรรพนามบุรุษที่ 1)",
    "ตัวพิมพ์และเครื่องหมายวรรคตอน": "- บทพูดใช้เครื่องหมายอัญประกาศอย่างสม่ำเสมอ",
    "ชื่อและชื่อเรื่อง": "- ชื่อและชื่อเรื่อง: … (การสะกด ลำดับ รูปแบบที่กำหนด)",
  },
};

/** Starter rule snippets in the project's target language. */
export function styleTemplatesFor(targetLanguage: string | undefined): Record<string, string> {
  return STYLE_TEMPLATES[artifactLang(targetLanguage)] ?? STYLE_TEMPLATES.en;
}

/**
 * Textarea rows for a Notes cell: estimated wrapped lines, clamped to
 * 1–8 rows so empty/short notes stay one row tall (dense grid, Scheibe
 * 4) and long notes remain fully visible without a drag. Manual resize
 * stays allowed. `charsPerLine` is the measured Notes-cell capacity
 * (~189px at 13px ≈ 24 chars) — 36 underestimated wraps and clipped
 * second lines once the minimum dropped to 1.
 */
export function notesRows(text: string, charsPerLine = 24): number {
  const wrapped = (text ?? "")
    .split("\n")
    .reduce((sum, line) => sum + Math.max(1, Math.ceil(line.length / charsPerLine)), 0);
  return Math.min(8, Math.max(1, wrapped));
}

/**
 * Textarea rows for a Notes field in the full-width entry list
 * (Scheibe 5): the field spans the whole entry block, so it fits far
 * more per line than the old grid cell — ~72 chars at typical widths,
 * deliberately conservative (narrow windows wrap sooner; an extra
 * row beats a clipped second line). Clamped to 1–6 rows: short notes
 * stay one row tall, long ones grow but never dominate the block.
 * Manual resize stays allowed.
 */
export function entryNotesRows(text: string): number {
  return Math.min(6, notesRows(text, 72));
}

/** Textarea rows for a Style rule: its own line count, at least 4 visible. */
export function styleRuleRows(text: string): number {
  return Math.min(8, Math.max(4, (text ?? "").split("\n").length));
}
