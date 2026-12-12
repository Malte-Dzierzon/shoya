# Daten-Code-Cleanup — Research (workspace / epub / export / ingest)

- **Scope:** `src/workspace/**` (domain, io), `src/epub/**` (parse, transform),
  `src/export/**`, `src/ingest/**`, `src/fs.rs`, `src/lockfile.rs`.
  Reine Analyse, kein Produktions-Code geändert. Aufrufer ausserhalb der Zone
  nur für Signaturen gelesen (`app/flows/import_flow.rs`, `agents/pipeline/*`).
- **Basis:** `main` @ `c7b3b82e5168b1b1e0b9a508076c2724a6cae6a8`.
  Alle `pfad:zeile` beziehen sich auf diesen Commit (Arbeitsbaum war durch
  andere Arbeiten verschmutzt, daher gegen `main:`-Blobs verifiziert).
- **Methode:** AGENT.md §1–§3; Zone vermessen (66 Dateien, ~10.500 pure-prod
  LOC); Musterzählungen auf prod-Code ohne `#[cfg(test)]`-Anteile
  (u. a. 79× `.clone()`, 35× `read_to_string`, 23× `atomic_write`-Aufrufe,
  nur 1× prod-`.unwrap()` in `cleanse/sanitize.rs:69` im Regex-Makro sowie
  4× `.expect()` an geprüften Stellen — §2.3 ist hier weitgehend eingehalten);
  Top-Dateien vollständig gelesen. Ranking = Ersparnis × Risiko.
  Aufwand/Risiko: S ≤ ½ Tag, M 1–3 Tage, L > 3 Tage.

## Findings (nach Impact)

### 1. Scan liest `translated/ch_NNN.md` pro Kapitel bis zu 4× — Aufwand M, Risiko M

- `src/workspace/io/scan.rs:183` (`derive_status` liest selbst, `:335`),
  `:195-197` → `count_committed_chunks` (`:363-371`), `count_skipped_chunks`
  (`:374-382`), `recorded_total_chunks` (`:385-393`) lesen dieselbe Datei je
  erneut. Jeder Marker-Parser scannt den Text zudem in eigenen `lines()`-/
  `chunk_block_ranges`-Durchläufen (s. Finding 12).
- Befund: Cache-Miss (Erstscan, geänderte Datei) zahlt 4× Read + 4× Parsen
  pro Kapitel; `derive_status` ist ausserdem ein zweiter, paralleler
  Status-Pfad neben den Zählern.
- Vorher: `derive_status(vol_dir,…)` + 3× `read_to_string(path)`.
- Nachher: einmal `let tr_text = read_to_string(&tr_path).unwrap_or_default();`
  in `build_chapter`, daraus `ChapterScan::from_text(&tr_text)`
  (total/committed/skipped/review-needed in einem Durchlauf) an
  `derive_status_from_text(kind, &scan)` übergeben. Signatur von
  `derive_status` (extern aufgerufen?) separat prüfen, alte Hülle ggf.
  einzeilig behalten.
- Ersparnis: ~40 LOC, v. a. −75 % IO/Textscans auf dem Shelf-Öffnungspfad.

### 2. `data_block` liest Body und JSON getrennt — `read_parts` fehlt — Aufwand S–M, Risiko L

- `src/workspace/domain/data_block.rs:17-39` (`read_data_block` und
  `read_body` lesen je die ganze Datei), `:80-87` (`write_body` liest erneut).
- Aufrufer zahlen doppelt: `src/workspace/io/scaffold.rs:62+70`
  (`set_title`), `:125+130` (`set_source_language`), `:173+174` (STYLE in
  `sync_status`) — und `sync_status` liest `PROJECT.md` sogar zweimal
  (`:165` und `:189`), obwohl das Meta schon vorhanden ist.
- Vorher: `let meta = read_data_block(p); let body = read_body(p);`
- Nachher: `fn read_parts<T>(path) -> (String /*body*/, T /*default bei Fehler*/)`
  mit einem `read_to_string`, `extract_json`/`find(BLOCK_OPEN)` darauf;
  `read_data_block`/`read_body` bleiben als dünne Hüllen (tolerante
  Default-Semantik §2.1 unverändert).
- Ersparnis: ~30 LOC an Aufrufstellen, −50 % Reads auf jedem Metadata-Write.

### 3. Glossar-Blurb: dreimal derselbe Renderer (TH/EN/DE) + Datei über 700-LOC-Limit — Aufwand M, Risiko M

- `src/workspace/domain/glossary.rs:380-447` (TH inline im Dispatcher),
  `:478-533` (EN), `:537-592` (DE): identische Zeilenlogik, nur Header und
  ~6 Label-Strings verschieden (Forbidden-Text, DNT-/Regel-/Glossar-Präfix).
- `glossary.rs` hat 729 pure-prod LOC auf `main` (AGENT.md §2.2: ≤ 700;
  Inline-Tests liegen in `glossary/tests.rs`, zählen also nicht heraus).
- Vorher: 3 Funktionen à ~55 Zeilen.
- Nachher: `struct BlurbLabels { header, forbidden_empty, forbidden_prefix,
  retain, context_rule, note }` + eine `render_blurb(terms, &labels)`;
  Renderer wie bei characters nach `glossary/render.rs` auslagern (löst
  §2.2 gleich mit). Prompt-Texte müssen byte-identisch bleiben
  (KV-Cache, §2.4) — Golden-Tests auf den drei Ausgaben pinnen.
- Ersparnis: ~110 LOC.

### 4. Charakter-Blurb: Tail-Logik dupliziert, DE-Ausgabe bekommt englische Labels — Aufwand S–M, Risiko M

- `src/workspace/domain/characters/render.rs:105-159` (TH inline inkl.
  eigener `also_called`-Schleife `:137-155`) vs. `push_detail_tail`
  (`:163-192`, EN/DE): dieselbe Alternate-Address-Logik zweimal.
- `push_detail_tail` schreibt hart englisch (`[gender: …]`,
  `[alternate addresses: …]`) — auch für DE (`render_context_blurb_german`,
  `:225-247`), während TH `:124-128` Geschlecht sogar übersetzt.
  [INFERENCE] Vermutlich Drift, kein bewusster Vertrag.
- Nachher: `push_detail_tail(s, c, canonical, &labels)` mit Label-Struct
  wie Finding 3; TH-`also_called`-Block durch denselben Tail ersetzen
  (Gender-Mapping male→ชาย bleibt TH-Sonderlabel).
- Ersparnis: ~40 LOC plus DE-Ausgabe-Korrektheit. Risiko: Prompt-Textänderung
  für DE bewusst — vorher mit Golden-Test als gewollt markieren.

### 5. ZIP-Atomic-Write dreimal handgeschrieben; `ensure_parent_dir` wird umgangen — Aufwand S, Risiko L

- `src/export/epub/render.rs:297-336` (Path A) und `:347-429` (Path B),
  `src/export/docx.rs:64-96`: je `temp_sibling → File::create → ZipWriter →
  finish → replace_through` mit identischem Fehler-Cleanup.
- Daneben `create_dir_all(parent)` von Hand an `render.rs:70-72, 287-289,
  344-346` (Path B wiederholt, was `write_with_options` schon tat), statt
  `crate::fs::ensure_parent_dir` (`src/fs.rs:13-18`, von docx korrekt
  genutzt, `docx.rs:34`; Vorsicht: `fs.rs`-Helfer scheitert bei barem
  Dateinamen mit leerem Parent — `data_block.rs:92-96` behandelt das
  explizit, Helfer ggf. dort angleichen).
- Nachher: Helfer in `data_block`/`fs`:
  `fn atomic_write_with<T>(path, f: impl FnOnce(&mut File) -> io::Result<T>) -> io::Result<T>`
  (erzeugt Parent, Temp, `flush`+`sync_all`, `replace_through`, Cleanup bei
  Fehler). Alle drei ZIP-Schreiber werden zu Closures. `markdown.rs:36`
  nutzt schon `atomic_write` — hier nichts zu tun.
- Ersparnis: ~50 LOC, ein Ort für Sync-/Rename-Semantik (Finding 15).

### 6. Sidecar-JSON: Read-/Write-Muster an fünf Stellen kopiert — Aufwand S, Risiko L

- Lesen (`read_to_string → from_str → default`):
  `glossary.rs:78-85` (conflicts), `src/workspace/io/backlog.rs:23-30`,
  `src/workspace/io/translation/io.rs:69-72` + `:79-85` (review-reasons),
  `src/workspace/domain/volume_bible.rs:86-91` (digests),
  `src/workspace/io/refine_session.rs:160-163, 203-206`.
- Schreiben (`to_string_pretty → InvalidData-Map → atomic_write`):
  `backlog.rs:43-49`, `refine_session.rs:168-170, 228-230`,
  `data_block.rs:58-59`; dagegen schlucken
  `glossary.rs:97-99` und `volume_bible.rs:230-233` Serialize-Fehler
  still (`"{}"`/Skip) — Fehlerpolitik ist heute uneinheitlich, nicht nur Code.
- Nachher: `data_block::read_json_or_default<T: DeserializeOwned+Default>(path)`
  und `atomic_write_json<T: Serialize>(path, &v) -> io::Result<()>` mit
  propagiertem Fehler; die zwei „Schluck"-Stellen entscheiden explizit
  `let _ = …` statt eigenem `unwrap_or_default`.
- Ersparnis: ~60 LOC. Risiko klein, ausser bewusste Fehlerpolitik-Änderung
  bei conflicts/digests (vorher prüfen, ob „{}"-Fallback je greift).

### 7. `patch/inline`: O(n²)-Allokationen beim Scannen + vierter handgerollter XHTML-Scanner — Aufwand M, Risiko M

- `src/epub/transform/patch/inline.rs:92-95`: `s_starts_url` sammelt den
  kompletten Rest als `String`, pro Zeichen in `german_typography` (`:55`).
- `inline.rs:306`: `find_containers` lowercased den gesamten Rest neu pro
  Container (`to_ascii_lowercase` über `xhtml[open_end..]`).
- `inline.rs:242-251`: `is_media_inner` lowercased jeden Inner-Block.
- Parallel existieren vier Byte-Scanner für Tags: `find_containers`
  (`inline.rs:262-324`), `para_ranges`/`para_open_at`
  (`src/export/epub/render.rs:129-165`), Anker-Lauf in
  `src/epub/transform/patch/title.rs:39-…`, `set_html_lang`/
  `set_xhtml_title` (`inline.rs:388-444`), dazu `set_opf_language`
  (`title.rs:6-15`). Alle suchen `<tag …>` mit Quote-Beachtung neu.
- Nachher (gestuft): (a) S: `s_starts_url` über `chars[i..]`-Prefix statt
  Collect; (b) Doc einmal `to_ascii_lowercase()` (längenstabil für ASCII)
  und darin suchen; (c) kleiner gemeinsamer `find_open_tag`/`tag_end_in_quotes`
  in `patch/inline`, von dem `find_containers` und `para_ranges` zehren.
  Byte-identische Ausgaben per bestehender Patch-Tests absichern.
- Ersparnis: Laufzeit (quadratisch → linear) bei grossen Kapiteln; ~80 LOC
  Scanner-Duplikat. Risiko M wegen XHTML-Treue (Entities/Quotes).

### 8. Zwei Implementierungen derselben Inline-Markdown-Grammatik — Aufwand L, Risiko M–H

- `src/export/blocks.rs:159-252` (`parse_inline`, `scan_image`, `scan_delim`:
  `**`/`*`/`![alt](url)` → IR) und
  `src/epub/transform/patch/inline.rs:109-203` (`image_spans_to_alt`,
  `markdown_inline_to_xml_lang`, `find_close`: dieselbe Grammatik direkt
  nach XML). Dazu `split_markdown_blocks` (`inline.rs:207-233`) vs.
  `parse_blocks` (`blocks.rs:97-126`) — beide splitten auf `\n\n`, trimmen,
  verwerfen Regeln; nur Heading-Strip/Join gegen `filter` differieren.
- Nachher: Path A rendert aus demselben IR (`blocks_to_xhtml`-Logik in
  `src/export/html.rs:60-85` existiert), statt eigenem Scanner; Differenzen
  (linke Titelzeile, `---` im Fliesstext, Alt-Text-Reduktion `:109-129`)
  als explizite Optionen des IR-Renderers führen.
- Ersparnis: ~150 LOC, ein Ort für Emphasis-Semantik. Risiko M–H:
  Path-A-Treue (AGENT §1.6) byte-genau per Export-Golden-Tests sichern.

### 9. Kleine Helfer-Duplikate: `cell/opt`, Basename, Archiv-Pfad-Join, Namespace-Match — Aufwand S, Risiko L

- `cell`: `src/workspace/domain.rs:10-20` sagt selbst „the character roster
  renderer keeps its own identical copy" — `characters/render.rs:250-263`
  ist diese Kopie; Glossar-`opt` (`glossary.rs:875-880`) und Character-`opt`
  (`render.rs:258-263`) sind identisch. Dritte Variante:
  `escape_table_cell` (`src/ingest/document_import.rs:548-556`, inkl.
  Backslash-Escape + `<br>` — bewusst anders, nur dokumentieren).
- Archiv-Join: `src/epub/parse/media.rs:118-126` == `disk_path_for` in
  `src/epub/parse/import.rs:149-157` (Segment-für-Segment-`push`).
- Basename: `media.rs:128-130`, `src/ingest/cleanse/sanitize.rs:55-59`
  (zuzüglich `?`/`#`-Strip), `src/export/blocks.rs:39-46` (allokierend).
- Namespace: `ns_matches` wortgleich in `src/epub/parse/opf.rs:27-32` und
  `src/epub/parse/toc.rs:27-32`; `is_opf_elem`/`is_dc_elem` (`opf.rs:35-50`)
  und `is_ncx_elem`/`is_xhtml_elem` (`toc.rs:34-40, 101-107`) sind ein
  Prädikat mit vier Namen; `document_import.rs:588-597` (`local`/`attr_local`)
  ignoriert Namespaces ganz (dort ok für DOCX, aber als dritte Semantik
  benannt).
- Nachher: `pub(crate) fn cell/opt_cell` in `domain.rs` für alle Renderer;
  ein `join_archive_path(base, &str)` in `epub/parse/paths.rs`; ein
  `basename(&str) -> &str` (blocks nutzt ihn + `.to_string()` nur am Rand);
  ein `elem(node, Option<&str>/*ns*/, local)` in `epub::ns` bzw. `paths`.
- Ersparnis: ~70 LOC. Risiko L (reine Umbenennung/Verschiebung).
- Anhang (Fassade): `relocate_images_move` (`media.rs:53-61`) hat keinen
  Aufrufer auf `main`; `import_with_media` (`import.rs:29-36`) ebenso
  (App nutzt nur `import_with_media_prefixed`, Relink nur `import_epub`).
  Toter Parameter `_images_rel` wird durch drei Ebenen geschleift
  (`import.rs:33,55,62`, `media.rs:67`). Nach Aufrufer-Check (`lsp`
  references) löschen oder als bewusste API markieren. S/L.

### 10. `volume::render_body` — 200-Zeilen-Funktion mit 7× gleichem Section-Muster — Aufwand M, Risiko L

- `src/workspace/domain/volume.rs:392-595`: sieben Abschnitte im selben
  Muster („Wenn leer Platzhalter, sonst Tabelle"), Sortierung nach
  numerischem Kapitel-Key zweimal identisch (`:455-456`, `:470-471`).
- Nachher: `fn sorted_num<'a,T>(iter, key) ` Helfer (oder
  `sort_by_cached_key`) und `fn push_table_section(out, title,
  empty_hint, header, rows)`; `render_body` wird zur Aufzählung der
  Abschnitte. Ausgabe byte-identisch (VOLUME.md ist gerenderte Sicht,
  Datenblock bleibt Quelle der Wahrheit).
- Ersparnis: ~70 LOC, Datei wird wartbarer. Risiko L.

### 11. `document_import`: HTML mehrfach geparst, Text doppelt gecleansed — Aufwand M, Risiko L–M

- `src/ingest/document_import.rs:159-179`: `extract_html_title` parst mit
  `Html::parse_document` (`:485-491`, Selector bei jedem Aufruf neu
  kompiliert statt `OnceLock` wie `cleanse/markdown.rs:77-81`),
  `needs_honya_html_cleanse` lowercased das ganze Dokument in eine neue
  Allokation (`:493-496`), danach parst Cleanse bzw. htmd ein drittes Mal.
- Fünf Konverter wiederholen `fs::read + decode_bytes`
  (`:161-162, 183-184, 203-204, 218-220`).
- `convert_markitdown_path` cleansed das Gesamt-Markdown (`:83`), und
  `chapter()` cleansed jeden Abschnitt danach erneut (`:266-270`) —
  `post_process` fährt 5 Regexe pro Kapitel doppelt.
- Nachher: `read_decoded_text(path)` Helfer; case-insensitive Suche ohne
  Vollkopie (z. B. `memchr`-basiert oder fensterweises
  `eq_ignore_ascii_case`); Titel aus dem einzigen Parse ziehen
  (`Html::parse_fragment` und Titel-Selektion in einem Durchlauf);
  `chapter()` bekommt bereits-gecleansen Text bzw. explizites
  `already_clean: bool`.
- Ersparnis: ~40 LOC, −2 Parses und −1 Lowercase-Kopie pro HTML-Import.
  Risiko L–M (Titel-Extraktionssemantik `<title>`-Tag gleich halten).

### 12. Cleanse parst denselben HTML-Text bis zu dreimal; `sanitize_external_chars` allokiert immer — Aufwand M, Risiko L

- `src/ingest/cleanse/markdown.rs:59` (`xhtml_to_markdown`),
  `:68` (`leading_image_title`), `:82` (`leading_prose_title`) —
  `Html::parse_fragment` je Aufruf. Aufrufer
  (`app/flows/import_flow.rs:280-281`, `epub/transform/relink.rs:139-140`
  auf `main`) kaskadieren `leading_image_title.or_else(leading_prose_title)`
  und parsen dasselbe Dokument zweimal (plus Cleanse-Pass danach).
- `src/ingest/cleanse/sanitize.rs:13-18`: `sanitize_external_chars` gibt
  auch ohne PUA-Treffer `s.to_string()` zurück (Kopie), während
  `push_sanitized` (`:31-37`) den Fast-Path schon korrekt vermeidet.
- Titel-Pfade sammeln zusätzlich `split_whitespace().collect::<Vec<_>>().join(" ")`
  (`markdown.rs:86-89, 169-172`).
- Nachher: ein `parse_fragment`-Einstieg, der `(markdown, image_title,
  prose_title)` in einem Walk liefert (neue API
  `xhtml_to_markdown_with_titles`, alte Hüllen delegieren);
  `sanitize_external_chars -> Cow<'_, str>` (Aufrufer: `gaiji.rs:49`,
  `markdown.rs:86,126,169` — alle nur lesend).
- Ersparnis: −2/3 der Parse-Kosten pro Spine-Dokument im Import-Fallback-
  Pfad. Risiko L.

### 13. Marker-Parser: drei Präfix/Suffix-Paare, ein generischer Helfer — Aufwand S, Risiko L

- `src/workspace/io/translation/markers.rs:6-19` (drei Konstantenpaare),
  `parse_source_hash_marker` (`:38-53`), `parse_total_marker` (`:114-121`),
  `parse_chunk_marker` (`:132-139`): alle `trim → strip_prefix →
  strip_suffix → trim → parse`.
- `chunk_block_ranges` (`body.rs:168-184`) baut `starts`-Vec und indiziert
  dann per Schleife; `review_needed_*`/`skipped_*` (`markers.rs:154-235`)
  laufen je über die volle Range-Liste (im Scan-Kontext s. Finding 1).
- Nachher: `fn marker_inner<'a>(line, prefix, suffix) -> Option<&'a str>`;
  `chunk_block_ranges` via `starts.windows(2)`/zip mit Sentinel-Endindex;
  ein `scan_chapter_markers(text) -> ChapterScan` (Finding 1) ersetzt die
  Einzel-Iterationen für total/committed/skipped/review.
- Ersparnis: ~35 LOC, Parser-Semantik an einem Ort. Risiko L
  (Roundtrip-Tests in `markers.rs:246-282` decken ab).

### 14. Überflüssige Clones an Block-Grenzen — Aufwand S–M, Risiko L–M

- `src/export/epub/render.rs:205`: `blocks.clone()` pro Spine-Href (ganze
  `Vec<String>` je Mehrfach-Spine-Kapitel); Titel-Map wird in zweiter
  Schleife (`:210-217`) separat aufgebaut — in einem Durchlauf füllbar,
  `Rc<Vec<String>>` vermeidet die Kopien.
- `render.rs:220`: `String::from_utf8(entries[i].2.clone())` — komplette
  OPF-Kopie nur fürs Manifest-Parsing, obwohl `:247-248` sonst
  referenzbasiert arbeitet; `:261` decodiert die OPF danach erneut.
- `src/epub/parse/opf.rs:91` (`author.clone()` für `creator`, danach Push),
  `:142-151` (drei Clones pro Manifest-Item, weil Checks `item.*` lesen —
  locals vor dem Move prüfen), `:188-189` (SpineEntry cloned Pfad/Mediatyp
  statt Index/Referenz — `SpineEntry`-API ausserhalb prüfen).
- `src/workspace/io/scan.rs:159` + `:256`: Chapter wird beim Put geklont
  und beim Get erneut geklont (Cache-Design: `Arc<Chapter>` gäbe einen
  Clone pro Hit statt zweier Tree-Clones).
- `glossary.rs:475`: `top_k_terms_for_chunk` gibt `Vec<GlossaryTerm>` per
  `.cloned()` zurück (Aufrufer `agents/pipeline/attempt.rs:170` auf `main`
  — Signatur-Check nötig; `Vec<&GlossaryTerm>` wäre referenzbasiert).
- Ersparnis: vor allem Speicher/Zeit bei grossen Büchern (Path A hält
  sonst OPF + Bodies + Patched parallel). Risiko L einzeln, M bei
  SpineEntry-/Top-K-Signaturänderungen.

### 15. Crash-Safety: nur reporten (AGENT.md §2.3) — Aufwand S–M, Risiko M

Befunde auf `main`, keine Freigabe zur stillen Änderung — Reihenfolge ist
Empfehlung, Umsetzung braucht je eigenes Ticket:

Kanonisches §2.3-Inventar: `pipeline.md` §2.3-Inventar (Scan B, D1) — unten nur die Data-zone eigenen Befunde.

1. **Kein Directory-Sync nach Rename.** `data_block.rs:91-114` synced die
   Datei (`flush`+`sync_all`, `:102-103`), aber nie das Parent-Verzeichnis
   nach `replace_through` — bei Stromausfall kann der Rename selbst
   verloren gehen (Datei neu/alt ist dann unbestimmt, „old-or-new" gilt
   nicht). Skizze: nach erfolgreichem Replace `File::open(parent)?.sync_all()`
   best-effort (Unix; Windows no-op/`cfg`), in Finding 5s Helfer einbauen.
2. **Temp-Name nur PID.** `data_block.rs:135-145` (`format!(".{name}.{pid}.tmp")`,
   `:140`): zwei Threads desselben Prozesses, die dieselbe Zieldatei
   schreiben, teilen sich eine Temp-Datei. Heute durch Single-Writer-
   Disziplin abgedeckt (`translation/io.rs:119-120` dokumentiert das —
   aber nur dort). Skizze: `AtomicU64`-Sequenz oder Zufallssuffix wie im
   Test-`temp_file` (`data_block.rs:157-163`) schon üblich.
3. **ZIP-Exporte ohne `sync_all` vor Rename.** `render.rs:300-330`,
   `docx.rs:67-90`: `zip.finish()` flusht den Writer, synced aber nicht;
   Rename ist nur auf Dateisystem-Ebene atomar, nicht stromausfallsicher.
   Durch Finding 5 (`atomic_write_with` inkl. Sync) mitgelöst.
4. **Nicht-atomare Reste.** `epub/parse/extract.rs:48` schreibt Entpacktes
   direkt (`fs::write`); `epub/parse/import.rs:136-139` schreibt die
   Fingerprint-Sidecar über fixen `.epub_fingerprint.tmp`-Namen ohne
   Flush/Sync. Beides durch Re-Extract-/Freshness-Gate
   (`import.rs:90-119`, prüft nur Existenz, nicht Inhalt) selbstheilend —
   Risiko niedrig, aber der feste Temp-Name kollidiert bei parallelen
   Importen desselben Work-Dirs. Skizze: `atomic_write` (braucht
   Byte-Variante für Extract) bzw. Finding-5-Helfer wiederverwenden.
5. **Lockfile** (`src/lockfile.rs:59-107`): exklusives `create_new` ist
   sauber; `check_live` löscht eine tote Lockdatei unbedingt (`:48`) —
   Race-Fenster zwischen zwei Startern bleibt dokumentiert akzeptiert
   (zweiter `create_new`-Versuch fängt es). Kein Handlungsbedarf ausser
   Kommentar; `Result<_, String>` statt `io::Result` ist hier bewusst
   (Menschen-Text an der UI-Grenze).

Positiv vermerkt: `atomic_write` ist der zentrale, gut getestete Pfad
(`data_block.rs:235-256` Crash-Test), Secrets/Literale in der Zone:
keine harten Schlüssel gefunden (prod `.unwrap()` nur im Regex-Makro,
s. Kopf); `anyhow` bleibt auf `document_import` begrenzt, EPUB nutzt
`thiserror` (`epub/mod.rs:35-…`), Rest `io::Result` — Mischung ist Grenz-Muster, kein Wildwuchs. (Fehlermodell kanonisch: `app.md` #13, Scan B D2.)

## Nicht empfohlen / bewusst so lassen

- Die drei `parse_*`-Markerfunktionen und `resolve_image`-Fallback-Kette
  (`sanitize.rs:43-52`) sind trotz Ähnlichkeit semantisch verschieden
  (Hash-Validierung, Basename-Fallback) — nur Finding 13s Inner-Helfer
  vereinheitlichen, keine Semantik angleichen.
- `render_context_blurb(#[cfg(test)])`-Hülle
  (`characters/render.rs:85-88`) und weitere `#[cfg(test)]`-Facaden sind
  Test-Ballast mit Zweck; nicht als Prod-Duplikat zählen.
- `gaiji`-Walk (`cleanse/gaiji.rs`, `ruby.rs`) nutzt `scraper`/`ego_tree`
  getrennt vom `roxmltree`-Pfad der EPUB-Parser — unterschiedliche
  Eingabearten (HTML-Fragment vs. XML), keine Vereinheitlichung empfohlen.
