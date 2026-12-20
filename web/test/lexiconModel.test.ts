import assert from "node:assert/strict";
import { describe, it } from "node:test";
import {
  blankGlossaryRow,
  filterCharacters,
  filterGlossary,
  isSepLine,
  normalizeFlag,
  normalizePolicy,
  entryNotesRows,
  notesRows,
  styleRuleRows,
  parseImportLines,
  splitJpAliases,
  splitMdRow,
  splitTranslated,
  styleBudgetStatus,
  styleTemplatesFor,
  undash,
} from "../src/lexiconModel.ts";
import type { CharacterRow, GlossaryRow } from "../src/api.ts";

describe("normalizePolicy", () => {
  it("maps Rust cells and aliases", () => {
    assert.equal(normalizePolicy("hard locked"), "strict");
    assert.equal(normalizePolicy("forbidden"), "do-not-translate");
    assert.equal(normalizePolicy(""), "preferred");
    assert.equal(normalizePolicy("something hard"), "strict");
    assert.equal(normalizePolicy("DO NOT TRANSLATE"), "do-not-translate");
  });
});

describe("undash / normalizeFlag / splitMdRow / isSepLine", () => {
  it("undashes em-dashes only", () => {
    assert.equal(undash(" — "), "");
    assert.equal(undash(" x "), "x");
  });

  it("flags loose booleans", () => {
    assert.equal(normalizeFlag("✓"), true);
    assert.equal(normalizeFlag("—"), false);
    assert.equal(normalizeFlag(true), true);
  });

  it("splits rows honoring escaped pipes", () => {
    assert.deepEqual(splitMdRow("| a \\| b | c |"), ["a | b", "c"]);
    assert.equal(isSepLine("| --- | :---: |"), true);
    assert.equal(isSepLine("| a | b |"), false);
  });
});

describe("splitJpAliases / splitTranslated", () => {
  it("extracts bracket aliases", () => {
    assert.deepEqual(splitJpAliases("太郎 (タロウ, たろう)"), ["太郎", ["タロウ", "たろう"]]);
    assert.deepEqual(splitJpAliases("太郎"), ["太郎", []]);
    assert.deepEqual(splitTranslated("Taro [太郎]"), ["Taro", ["太郎"]]);
    assert.deepEqual(splitTranslated("Taro"), ["Taro", []]);
  });
});

describe("parseImportLines glossary", () => {
  it("parses triples A | B | C|D", () => {
    const rows = parseImportLines("剣 | sword | item | a blade", "glossary") as GlossaryRow[];
    assert.equal(rows.length, 1);
    assert.equal(rows[0].source, "剣");
    assert.equal(rows[0].target, "sword");
    assert.equal(rows[0].category, "item");
    assert.equal(rows[0].notes, "a blade");
    assert.equal(rows[0].policy, "preferred");
  });

  it("parses full markdown rows with policy mapping", () => {
    const line = "| 剣 | sword | ken | item | hard locked | ✓ | — | 3 | note |";
    const [row] = parseImportLines(line, "glossary") as GlossaryRow[];
    assert.equal(row.policy, "strict");
    assert.equal(row.protected, true);
    assert.equal(row.do_not_translate, true);
    assert.equal(row.first_ch, "3");
  });

  it("skips separators, headers and blank rows", () => {
    const text = ["| Source（日本語） | Target |", "| --- | --- |", "", "— | —"].join("\n");
    assert.deepEqual(parseImportLines(text, "glossary"), []);
  });

  it("keeps a single-cell line as source", () => {
    const [row] = parseImportLines("龍", "glossary") as GlossaryRow[];
    assert.equal(row.source, "龍");
  });
});

describe("parseImportLines characters", () => {
  it("parses triples and full rows with alias folding", () => {
    const [a] = parseImportLines("太郎 | Taro | brother", "characters") as CharacterRow[];
    assert.equal(a.character, "太郎");
    assert.equal(a.notes, "brother");

    const full = "| char-1 | 太郎 (タロウ) | Taro [太郎] | tarou | m | — | Du | — | 1 | note |";
    const [b] = parseImportLines(full, "characters") as CharacterRow[];
    assert.equal(b.character, "太郎");
    assert.equal(b.target, "Taro");
    assert.equal(b.aliases, "タロウ, 太郎");
    assert.equal(b.register, "Du");
  });
});

describe("filters", () => {
  const rows: GlossaryRow[] = [
    { ...blankGlossaryRow(), source: "剣", target: "sword", category: "item", protected: true, notes: "blade" },
    { ...blankGlossaryRow(), source: "龍", target: "dragon", category: "concept", notes: "rises" },
  ];

  it("glossary: scope/category/query combine", () => {
    assert.equal(filterGlossary(rows, { query: "", scope: "protected", category: "all" }).length, 1);
    assert.equal(filterGlossary(rows, { query: "", scope: "all", category: "concept" })[0].source, "龍");
    assert.equal(filterGlossary(rows, { query: "BLADE", scope: "all", category: "all" }).length, 1);
    assert.equal(filterGlossary(rows, { query: "nope", scope: "all", category: "all" }).length, 0);
  });

  it("characters: query over name/target/aliases", () => {
    const chars: CharacterRow[] = [
      { ...blankGlossaryChar(), aliases: "タロウ" },
      { ...blankGlossaryChar(), character: "花子", target: "Hanako" },
    ];
    assert.equal(filterCharacters(chars, "hanako").length, 1);
    assert.equal(filterCharacters(chars, "").length, 2);
  });

  function blankGlossaryChar(): CharacterRow {
    return {
      key: "",
      id: "",
      character: "太郎",
      target: "Taro",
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
});

describe("styleBudgetStatus", () => {
  it("green below cap−7, orange to cap, red above", () => {
    assert.equal(styleBudgetStatus(10), "ok");
    assert.equal(styleBudgetStatus(37), "ok");
    assert.equal(styleBudgetStatus(38), "warn");
    assert.equal(styleBudgetStatus(45), "warn");
    assert.equal(styleBudgetStatus(46), "bad");
  });
});

describe("styleTemplatesFor", () => {
  it("selects by code and long form, falls back to English", () => {
    assert.equal(styleTemplatesFor("de")["Anrede (Du/Sie)"], "- Anrede: …");
    assert.equal(styleTemplatesFor("german")["Anrede (Du/Sie)"], "- Anrede: …");
    assert.equal(styleTemplatesFor("xx")["Typography"], "- Direct speech in “…” quotes; keep punctuation consistent.");
  });
});

describe("notesRows", () => {
  it("keeps empty/short notes one row tall (dense grid)", () => {
    assert.equal(notesRows(""), 1);
    assert.equal(notesRows("short note"), 1);
  });

  it("grows with wrapped length and explicit line breaks, capped at 8", () => {
    assert.equal(notesRows("x".repeat(72)), 3);
    assert.equal(notesRows("x".repeat(200)), 8);
    assert.equal(notesRows("a\nb\nc\nd"), 4);
    assert.equal(notesRows("x".repeat(1000)), 8);
  });
});

describe("entryNotesRows", () => {
  it("keeps empty/short notes one row tall and assumes ~72 chars per line", () => {
    assert.equal(entryNotesRows(""), 1);
    assert.equal(entryNotesRows("short note"), 1);
    assert.equal(entryNotesRows("x".repeat(72)), 1);
    assert.equal(entryNotesRows("x".repeat(73)), 2);
  });

  it("grows with explicit lines and caps at 6", () => {
    assert.equal(entryNotesRows("a\nb\nc"), 3);
    assert.equal(entryNotesRows("x".repeat(1000)), 6);
  });
});

describe("styleRuleRows", () => {
  it("shows at least 4 rows and follows the rule's own lines", () => {
    assert.equal(styleRuleRows("one line"), 4);
    assert.equal(styleRuleRows("a\nb\nc\nd\ne"), 5);
    assert.equal(styleRuleRows("a\n".repeat(20)), 8);
  });
});
