# Ideen: EPUB-Export-Qualität (Path A Faithful Clone · Path B Builder)

- **Scope:** EPUB-Export (`src/export/epub/**`, `src/export/book.rs`,
  `src/export/blocks.rs`, `src/export/html.rs`) und das Patching, das
  Path A antreibt (`src/epub/transform/patch/**`, `relink.rs`) — nur als
  *Qualitäts-Ideen mit Experimenten*, kein Produktions-Code geändert.
- **Basis:** `main` @ `f243a01027bbba9ac976cc7563bc88e7f4c6b75e`. Alle
  `pfad:zeile` beziehen sich auf diesen Commit.
- **Abgrenzung (kein Problemscan-Duplikat):** `ai-guide/research/data.md`
  deckt F5 (ZIP-Atomic-Write ×3), F7 (O(n²)-Scanner in `patch/inline`),
  F8 (zwei Inline-Grammatiken), F14 (Clones in `render.rs`:
  `blocks.clone()`, OPF-Kopie) und F15 (Crash-Safety/Sync) ab. Diese
  Ideen wiederholen das nicht; sie behandeln **Ausgabe-Treue und
  Sichtbarkeit**: Was im exportierten Buch landet oder fehlt, ob der
  Leser es öffnet, und ob der Nutzer erfährt, wenn etwas nicht
  gestimmt hat. Wo eine Idee auf dortigen Fixes aufsetzt (z. B.
  gemeinsamer ZIP-Helfer für E1), ist das benannt. Die
  Scanner-Vereinheitlichung (data.md F7c) wird hier nur insoweit
  zitiert, als E3 eine *semantische* Rolle für dieselbe Naht braucht.
- **Regeln, die jede Idee einhalten muss** (AGENT.md §2): Path-A-Treue
  (unberührte Einträge byte-identisch, `mimetype` first + Stored),
  ≤700 pure LOC/Datei, kein `unwrap`/`expect` in Prod, atomare Writes.
  Validierung darf unberührte Einträge nie reserialisieren.
- **Aufwand:** S ≤ ½ Tag, M 1–3 Tage, L > 3 Tage. **Nutzen:** Wirkung
  auf Lesbarkeit/Korrektheit des Artefakts, nicht auf LOC.

## Kosten-Nutzen-Ranking (Nutzen ÷ Aufwand)

| # | Idee | Aufwand | Nutzen | Kern-Fundstelle |
|---|------|---------|--------|-----------------|
| E1 | Fallback + unpatched Kapitel sichtbar machen | S–M | hoch | `export/epub/render.rs:73-79,291-296` |
| E2 | Modified-Zeitstempel bei Re-Export erneuern (Path B) | S | mittel | `export/epub/xhtml.rs:9,139` |
| E3 | Post-Patch-Reparse-Gate (Well-Formedness) | M | hoch | `export/epub/render.rs:243-284` (fehlt) |
| E4 | Teil-Kapitel: Gate oder In-Book-Marker statt stillem Export | S–M | mittel | `export/book.rs:117-125` |
| E5 | Semantisches Container-Mapping statt globaler Reihenfolge | L | hoch | `epub/transform/patch/inline.rs:235-240,326-385` |
| E6 | Bilingual-Pairing gegen Drift robust machen | M | mittel | `export/epub/render.rs:100-165` |
| E7 | Nav/NCX-Titel: Pfad- statt Stem-Matching, Tag-Boundary | S–M | mittel–niedrig | `epub/transform/patch/title.rs:23-70` |
| E8 | Inline-Parität A↔B: Links, Bilder, Überschriften | M | mittel–niedrig | `export/blocks.rs:159-205`, `patch/inline.rs:143-185,207-233` |

### E1 — Path A fällt still auf Path B zurück; unpatched Kapitel sind unsichtbar — Aufwand S–M, Nutzen hoch

- **Fundstelle:** `write_with_options` schluckt *jeden* Path-A-Fehler:
  `original.is_file() && let Ok(telemetry) = write_path_a(...)`
  (`export/epub/render.rs:73-79`) — korruptes Original, nicht
  unterstützte Kompression beim Entpacken (`:173-188` liest das ganze
  Archiv), ein Patch-Fehler: Das Ergebnis ist ein komplett anderes,
  neu gebautes Buch (Path B), ohne dass der Nutzer den Grund erfährt;
  die Telemetry (`:36-53`) meldet nur Pfad + Zähler. Dasselbe Muster bei
  einzelnen Kapiteln: Findet `entries.iter().find(|(n,_,_)| n == href)`
  (`:246`) den Spine-Href nicht (prozentkodierte Namen, `./`-Segmente,
  case-abweichende Archivnamen), bleibt das Original-Kapitel
  unübersetzt im Buch — „partial-export safe“ laut Modul-Doku
  (`export/epub/mod.rs:4-8`), aber die Zahl gepatchter Kapitel wird nur
  im Log gezählt (`render.rs:291-295`), fehlende Hrefs nirgends
  gelistet. Die Warn-Infrastruktur existiert bereits: `ExportBook.warnings`
  (`export/book.rs:101,112-124`) und die Relink-Warnungen in
  `export/mod.rs:90-104` — nur der Renderer füllt sie nicht.
- **Nachher:** `EpubTelemetry` um `fallback_reason: Option<String>` und
  `missing_hrefs: Vec<String>` erweitern; `write_path_a` gibt die Fehler
  statt `Ok/Err`-Verlust zurück (Signatur bleibt `io::Result`, die
  Variante trägt den Grund), `write_with_options`/Aufrufer hängen
  Warnungen an den bestehenden Kanal. Zusätzlich Href-Normalisierung
  an der einen Vergleichsstelle (`:246`, `:271`, `:279`): Prozent-
  Dekodierung + `.`/`..`-Auflösung gegen die Archivnamen — erst dann
  ist „missing“ eine echte Aussage.
- **Risiko:** L. Reine Anzeige-/Datenfluss-Änderung; der Fallback
  selbst bleibt Verhalten (bewusst so lassen, nur sichtbar machen).
- **Experiment E1:** Fixtures: (a) korruptes `original.epub`, (b)
  Spine-Href prozentkodiert (`chapter%201.xhtml` vs. Archiv
  `chapter 1.xhtml`), (c) ein Kapitel-Href ohne Archiv-Eintrag.
  Erwartung: Warnliste nennt Grund bzw. Href, Telemetry zählt
  `missing=1` bei (c), (b) patcht nach Normalisierung. Bestehende
  E2E-Exporttests (`export/tests.rs:18,92,211`) als Regression.

### E2 — Re-Exporte sind für Reader unsichtbar (fixer Modified-Stempel) — Aufwand S, Nutzen mittel

- **Fundstelle:** Path B schreibt `const MODIFIED = "2024-01-01T00:00:00Z"`
  (`export/epub/xhtml.rs:9,139`) und einen stabilen Identifier
  (`urn:honya:{project}:vol{NN}`, `:131-137`). Korrigierter Re-Export ⇒
  identisches `dcterms:modified` + identische ID: Reader-Bibliotheken,
  die auf `modified` cachen (OPF-Spec: das Datum *muss* sich bei
  Änderung ändern), zeigen weiterhin das alte Buch. Path A erbt den
  Stempel aus dem Original — dort ist das unvermeidbar bzw. korrekt,
  Path B hat keine Ausrede.
- **Nachher:** `MODIFIED` durch Export-Zeitpunkt ersetzen (Aufrufzeit
  in `content_opf` durchreichen) — Identifier bleibt stabil (das ist
  die richtige Identität; geändert wird nur das Änderungsdatum).
- **Risiko:** L. Einziger Effekt: Re-Exporte sind nicht mehr
  byte-stabil — für ein Deliverable-Artefakt vertretbar, für Tests
  ggf. Zeit injizieren (Parameter statt `SystemTime` direkt).
- **Experiment E2:** Zwei Exporte im Abstand > 1 s desselben Bands ⇒
  OPF-`modified` differiert, `dc:identifier` gleich, übrige Einträge
  gleich. Trivialer Fixture-Test.

### E3 — Kein Reparse: Gepatchtes XHTML kann invalid im Buch landen — Aufwand M, Nutzen hoch

- **Fundstelle:** Path A spliced Zeichenbereich für Zeichenbereich
  (`patch/inline.rs:329-385`, `find_containers:262-324`,
  `export/epub/render.rs:243-284`) und schreibt das Ergebnis ungeprüft
  in den ZIP. Es gibt **keinen** Well-Formedness-Check im Exportpfad
  (Suche nach `Document::parse`/`epubcheck`/Validierung in
  `src/export/**` und `src/epub/transform/**`: 0 Treffer). String-
  Splicing-Angriffsfläche ist real: Phantom-Container in Kommentaren
  (`find_containers` überspringt `<!` nur um ein Byte, `:271-275`),
  verschachtelte Container (`<blockquote><p>`, `:321` springt über den
  Blockquote hinaus), `<p>` im CDATA — jeder erzeugt still
  falsch-verspleißtes, ggf. nicht wohlgeformtes XHTML, das einzelne
  Reader komplett ablehnen. Die Escaper (`escape_xml`, `:12-29`) sichern
  nur den übersetzten Text selbst, nicht die Splice-Geometrie.
- **Nachher:** Gate pro gepatchtem Eintrag: `roxmltree::Document::parse`
  (schon Dependency, genutzt in `epub/parse/**`) über die *neuen* Bytes;
  bei Fehler ⇒ dieses Kapitel im Original belassen (Buch bleibt
  gültig), Href in die E1-Warnliste. Unberührte Einträge werden nicht
  angefasst (Path-A-Treue bleibt). Zusätzlich OPF nach `set_opf_language`
  parsen (billig, ein Eintrag).
- **Risiko:** M. `roxmltree` akzeptiert Entitäten wie `&nbsp;` nicht
  (nur die 5 XML-Entities) — moderne EPUBs sind XHTML (XML), sollte
  passen; der Gate darf bei Parse-Fehler *des Originals* nicht
  eskalieren (Original-Fehler ⇒ wie heute durchgehen + warnen, nicht
  blockieren). Kein `epubcheck`-Binary zur Laufzeit (externe
  Abhängigkeit, Java) — bewusst nur interner Reparse.
- **Experiment E3:** Adversariale Fixtures durch den echten Export:
  Übersetzung mit `&`, `<`, `>`; Original mit `<!-- <p>x</p> -->`
  vor echtem Container; `<blockquote><p>`-Verschachtelung; `<P>`
  Großschreibung. Metrik: exportiertes ZIP lässt sich Eintrag für
  Eintrag neu parsen; betroffene Kapitel fallen auf Original zurück
  und stehen in der Warnliste. Erfolg: 0 invalide Einträge im Output.

### E4 — Teil-übersetzte Kapitel werden als vollständige Kapitel exportiert — Aufwand S–M, Nutzen mittel

- **Fundstelle:** `gather_for_language` exportiert `Failed`/`Partial`/
  `Pending`/`NeedsReview`-Kapitel mit (Warnungen nur als UI-Text,
  `export/book.rs:117-125`); leere Kapitel werden übersprungen
  (`:109-115`). In Path A heißt „Partial“ konkret: Die wenigen
  übersetzten Blöcke ersetzen die Container von vorn, übrige
  Prose-Container werden *gelöscht* (`patch/inline.rs:347-354`) — das
  exportierte Kapitel endet mitten im Satz, ohne Marker, und der
  Leser kann das nicht von einer bewussten Kürzung unterscheiden.
  Reviews-Marker wie `[REVIEW NEEDED]` werden gestrippt
  (`strip_review_markers`, `inline.rs:4-8` genutzt in `render.rs:202`),
  d. h. auch der Rest an Sichtbarkeit wird entfernt.
- **Nachher (zwei Stufen, kleinste zuerst):** (1) In-Book-Endmarke für
  nicht-Done Kapitel: `<p class="honya-incomplete">…</p>` am Kapitelende
  (beide Pfade), plus Zähler in der E1-Telemetrie. (2) Optional:
  Export-Option „only complete chapters“ (Default aus — heutiges
  Verhalten bleibt wählbar). Stufe 1 allein schließt die Täuschung.
- **Risiko:** L. Marker-Sichtbarkeit ist Geschmackssache; als Klasse
  markiert, per CSS im Reader ausblendbar.
- **Experiment E4:** Fixture-Band mit Partial-Kapitel (3 von 10
  Containern übersetzt): Export enthält Markierung bzw. (Stufe 2)
  Kapitel fehlt im Spine; Done-Kapitel byte-gleich zu heute.

### E5 — Container-Mapping nach globaler Reihenfolge verwürfelt Semantik — Aufwand L, Nutzen hoch

- **Fundstelle:** `patch_xhtml` bildet übersetzte Blöcke auf *alle*
  Container in Dokumentreihenfolge ab (`patch/inline.rs:235-240`:
  `p|h1..h6|li|blockquote` gleichberechtigt; `:326-349` Mapping,
  `:347-354` Surplus-Container-Löschung, `:360-381` Extra-Blöcke vor
  `</body>`). Ob das stimmt, hängt daran, dass die Blockliste des
  Markdown exakt der Containerfolge entspricht — `split_markdown_blocks`
  (`:207-233`) plättet aber: Überschriften werden zu Textzeilen
  gestrippt (`:224`), Regeln gedroppt (`:215-217`), Zeilen mit Space
  verbunden (`:227`). Folgen: Kapitel-`<h1>` bekommt den ersten
  Fließtext-Absatz (wenn die Übersetzung ihre Titelzeile nicht als
  Block 0 führt), ist der Blockturnus um eins versetzt, landet alles
  im falschen Tag-Typ; Listenpunkte (`<li>`) werden zu Absätzen und
  umgekehrt; Extra-Blöcke landen außerhalb der Kapitel-Section
  (`:368-381`) und erben ggf. falsche Klassen des letzten `<p>`.
  Der heutige Schutz ist nur „kein `<img>` injizieren“
  (`image_spans_to_alt`, `:107-129`) bzw. Media-Container behalten
  (`:349-350`) — Semantik-Treue ist nicht Teil des Vertrags.
- **Nachher:** Rollen-bewusstes Mapping entlang der Block-Typen, die
  Path B schon kennt (`export/blocks.rs:97-126`: Heading/Rule/Image/
  Para): Heading-Blöcke (Markdown-`#`-Ebene) nur auf `h1..h6`-Container,
  Listen-Items auf `li`, Fließtext auf `p`; `split_markdown_blocks`
  liefert die Typen statt nur `String`. Reihenfolge bleibt der
  Anker *innerhalb* einer Rolle; Zähl-Differenzen pro Rolle werden
  gezählt und über E1 gemeldet statt still umverteilt. Das ist die
  größere Schwester von data.md F7/F8 (Scanner/Grammatik-Vereinigung):
  Erst Rollen-Labels, dann ggf. der gemeinsame IR — in dieser
  Reihenfolge ist E5 auch ohne F8-Fix lieferbar (Mapping-Ebene).
- **Risiko:** M–H. Jede Abweichung vom heutigen Reihenfolge-Deckblatt
  kann bestehende Exporte ändern; Golden-Tests auf Fixture-Kapiteln
  (Titel+Besatz, Liste, Blockquote, mehr/weniger Blöcke) sind Pflicht,
  bevor umgestellt wird. Media-/Figure-Treue (Path-A-Kernversprechen)
  bleibt unberührter Spleiß.
- **Experiment E5:** Fixture-Matrix (je ein Kapitel: nur Prosa;
  Titel+Prosa; Prosa+Liste; Blockquote-mit-p; mehr Blöcke als
  Container; weniger), Assertions auf Tag-Treue: Headings bleiben
  Headings, `<li>`-Zahl bleibt, kein Block außerhalb `<body>`-Section,
  Media-Container byte-gleich. Erfolg: alle Fixtures tag- und
  texttreu; zusätzlich Zähler „Rollen-Mismatch" in der E1-Telemetrie.

### E6 — Bilingual-Pairing driftet global und scheitert still — Aufwand M, Nutzen mittel

- **Fundstelle:** `inject_bilingual_src` paart übersetztes `<p>` und
  Original-`<p>` per *globaler Dokumentreihenfolge*
  (`export/epub/render.rs:100-125`): Teilt der Übersetzer einen Absatz
  oder verschmilzt er zwei, sind alle folgenden Paare um eins
  versetzt — das Spiegel-Original steht unter dem falschen Absatz.
  `para_ranges` (`:129-165`) ist ein naiver Byte-Scan: nur Kleinbuch-
  staben-`<p>`, erstes `</p>` gewinnt (Phantom-`<p>` in Kommentaren
  inklusive), Attribute mit `>` im Wert brechen die Suche (`:136`).
  Scheitert der Scan (z. B. `<P>`-Originale), ist das Ergebnis ein
  stilles No-Op (`:105-107`) — der Nutzer wählt „bilingual“, bekommt
  ein normales EPUB und erfährt es nicht.
- **Nachher:** Paaren an der Struktur, die `patch_xhtml` schon
  ankert: Das Mapping (Container-Index ↔ Block-Index, siehe E5) gibt
  die Paare vor; die Spiegelung wird Teil des Splice statt
  Nachbearbeitung auf dem String. Übergangslösung ohne E5:
  Anker-Resync — Paarung nur, wenn normalisierte Anfangszeichen
  (ersetzter Textanfang vs. Originaltextanfang des Containers)
  übereinstimmen, sonst Lücke markieren statt durchzuzählen;
  No-Op-Fall in die E1-Warnliste („bilingual: 0 Spiegelungen").
- **Risiko:** M (nur Bilingual-Modus betroffen; Default-Pfad
  unberührt). Komplexität ehrlich in der Übergangslösung begrenzen.
- **Experiment E6:** Fixtures: (a) Übersetzung verschmilzt 2 Absätze
  zu 1, (b) teilt 1 in 2, (c) Original mit `<P>`, (d) Kommentar mit
  `<p>` vor echtem Absatz. Assertion: Spiegel-`<p class="honya-src">`
  steht direkt nach dem zugehörigen übersetzten Absatz und enthält
  dessen Originaltext; Zähler je Kapitel in Telemetrie/Warnung.

### E7 — Nav/NCX-Titel-Matching per Dateistem als Kollisionsquelle — Aufwand S–M, Nutzen mittel–niedrig

- **Fundstelle:** `lookup_title` vergleicht zuletzt per nacktem
  Dateistem (`epub/transform/patch/title.rs:23-37`):
  `Text/ch1.xhtml` und `Annex/ch1.xhtml` kollidieren — der falsche
  Titel gewinnt. `update_nav_xhtml` sucht `<a` als Substring
  (`:42`) — trifft auch `<article>`/`<abbr>`; eine `<span>`-verschach-
  telte Anchor-Beschriftung wird durch reinen Text ersetzt (`:59-66`),
  innere Markup-Struktur des Nav geht verloren. In `render.rs:235-241`
  ist `resolve()` reine String-Konkatenation (keine `../`-Auflösung,
  keine Prozent-Dekodierung) — dort wie in E1.
- **Nachher:** (1) Nav-Href gegen OPF-Dir relativ normalisieren
  (Punkte/Segmente + Prozent) und gegen den *vollen* Archivpfad
  matchen; Stem-Fallback nur bei eindeutigem Treffer, sonst
  unverändert + Warnzähler. (2) Anchor-Suche mit Tag-Boundary
  (`<a` gefolgt von Whitespace/`>`), Textersetzung nur auf dem
  Textknoten-Inhalt bei genau einem Kind-Textknoten — sonst Anker
  unverändert lassen.
- **Risiko:** L–M. NCX-Pfad (`:87-127`) hat dieselbe Stem-Logik —
  synchron ändern, sonst bleibt Inkonsistenz zwischen nav/ncx.
- **Experiment E7:** Fixtures: zwei Kapitel gleichen Stems in
  verschiedenen Ordnern; Nav mit `<article>` und `<a><span>`; Href mit
  `../Text/ch1.xhtml` und `%20`. Erwartung: korrekte Titel je Eintrag,
  Struktur sonst unverändert (byte-Vergleich der Nicht-Titel-Teile).

### E8 — Gleiche Übersetzung, zwei Bücher: Inline-Parität A↔B — Aufwand M, Nutzen mittel–niedrig

- **Fundstelle:** Path B parst strukturiert (Headings, Regeln, Bilder,
  `export/blocks.rs:97-126`) und bettet Bilder ein
  (`render.rs:387-400`); Path A plättet Überschriften/Regeln weg und
  ersetzt Bilder durch Alt-Text (`patch/inline.rs:107-129,207-233`).
  Ob der Nutzer ein layout-treues oder ein neutrales Buch bekommt,
  hängt nur an der Anwesenheit von `original.epub` — die Relink-
  Logik (`export/mod.rs:82-105`, `epub/transform/relink.rs`) kann
  dasselbe Band heute auf Path B und morgen auf Path A rendern.
  Beide Pfade kennen kein Markdown-Link (`[text](url)` bleibt
  Literal: `blocks.rs:159-205` ohne Link-Fall;
  `patch/inline.rs:143-185` dito) — Fußnoten-/Quellenlinks erscheinen
  als rohe Syntax im Buch. Beide plätten Zeilen per Space-Join
  (`blocks.rs:122`, `inline.rs:227`) — Verse/Briefe verlieren ihre
  Zeilenbrüche auf beiden Wegen gleichermaßen.
- **Nachher:** Ein Inline-Vertrag, getestet auf beiden Pfaden:
  (1) Links: `<a href>` nur für Allowlist-Schemata (`http/https/#`),
  sonst Text ohne Klammern — kein Pfad darf rohe `](`-Syntax leaken.
  (2) Überschriften- und Bildbegriffe (E5) sind die dokumentierte
  Path-A-Abweichung; alles andere (Emphasis, Links, Zeilenbrüche
  bei `<br>`-Originalen) identisch aus beiden Renderern. Die
  Grammatik-Vereinigung selbst bleibt data.md F8 (hier nur die
  *Vertrags*-Tests, keine zweite Grammatik).
- **Risiko:** L–M. `<a>` in Path A ist ein Eingriff ins Original —
  nur für echte Markdown-Links im *übersetzten* Text, nie für
  Original-Anker; Scheme-Allowlist gegen `javascript:`-Müll.
- **Experiment E8:** Inline-Fixture-Matrix (Bold/Italic, Link extern/
  Anker/böses Schema, Bild inline vs. standalone, Zeilenbruch-Strophe)
  durch `write_with_options` mit und ohne `original.epub` ⇒
  Diff-Liste der Inline-Ergebnisse; Erfolg: nur die dokumentierten
  Path-A-Differenzen (Bild nicht einbetten, ggf. Heading-Glättung bis
  E5), kein rohes Markdown mehr im Output.

## Experiment-Übersicht

| ID | Aufbau | Primärmetrik | Erfolgskriterium | LLM-Kosten |
|----|--------|--------------|------------------|------------|
| E1 | Korruptes Original · %-Href · fehlender Spine-Eintrag | Warnliste/Telemetry-Vollständigkeit | Grund + Href sichtbar; (b) patcht | keine |
| E2 | Zwei Exporte, OPF-Diff | `dcterms:modified` differiert | ja, ID stabil | keine |
| E3 | Adversariale XHTML-Fixtures durch Echt-Export | Reparse aller Einträge | 0 invalide im Output, Fallback+Warnung | keine |
| E4 | Partial-Kapitel-Fixture | Marker/Gate im Output | sichtbar oder übersprungen | keine |
| E5 | Container-Fixture-Matrix (6 Fälle) | Tag-Treue, Section-Lage | alle Zellen treu, Mismatch gezählt | keine |
| E6 | Merge/Split/` <P>`/Kommentar-Fixtures | Spiegel-Paar-Korrektheit | kein Versatz, Zähler je Kapitel | keine |
| E7 | Stem-Kollision · `<article>` · `../`/`%20`-Hrefs | Titel-Zuordnung | korrekt + strukturtreu | keine |
| E8 | Inline-Matrix über beide Pfade | A↔B-Diff-Liste | nur dokumentierte Differenzen | keine |

**Reihenfolge-Empfehlung:** E1 + E2 zuerst (klein, rein additiv:
Telemetrie/Warnungen und ein Zeitparameter — sie sind zugleich die
Messbasis für alles Weitere), dann E3 (Gate, bevor E5 die Splice-
Geometrie anfässt), E4, E7, E8 als kleine Treue-Schritte, E5 als
der eine strukturelle Schritt (erst Fixtures aus E3/E5 grün, dann
umstellen), E6 danach auf der E5-Struktur statt auf dem String.
Kein Experiment braucht LLM-Kosten; alle laufen über Fixture-EPUBs
wie die bestehenden Tests in `export/epub/mod.rs` und `export/tests.rs`.
