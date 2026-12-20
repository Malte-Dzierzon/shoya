# Nachtschicht Wave 2–6 — Morgen-Report

Stand: lokale `main`-Commits, **nichts gepusht** (Owner-GO ausstehend). Basis: Night-Audit (`docs/night-audit-*.md`), Measure-Campaign (`docs/wave3-measure-campaign.md`).

## Was diese Nacht erreicht wurde (gemergt, alle Gates grün)

### Qualität / Guard
- **W8 Token-Matching** (Merge `9979e25`): DE-Stem-/Term-Prüfung auf Token-Grenzen. A/B am echten Bestand (48 Kapitel-Sidecars, Shelf nur gelesen): Stem-Findings 110 → 33 Zeilen (−70 %), kapitelweit 161 → 68 Items, **kein exakter Token-Treffer verloren (0)**. Ursache der alten FPs: Kurzbegriffe (≤4 Zeichen) als Substring in Fremdwörtern. Klassen/Schwellen unverändert.
- **W4 Guard-Klassen** (Welle 1): Findings nach Klasse zählbar im Debug-Bus (Basis für alle A/Bs danach).

### Geschwindigkeit (Presync)
- **W9 Union-Klassifikation `buffered(3)`** (Merge `0d19c2e`): Batches overlappen wie die Window-Extraction, Ergebnisse strikt in Batch-Reihenfolge, `max_calls` vorab auf die gefetchen Batches gecappt (kein spekulativer Spend). Deterministisch bewiesen (historisch: Union-Klassifikation 141× Ø26,8 s voll seriell ≈ 80 s/Kapitel → erwartet ~27–40 s/Kapitel [INFERENCE]).
- **W17 Classification-Cache** (Merge `3092855`): Presync-Union-Verdikte pro Kandidat gecacht (Key: System-Prompt/Schema-Hash, Bible-/Style-Salt, Provider/Modell, Ganzkapitel-Hash) — Neustarts zahlen die Klassifikation nicht erneut; Hits werden gegen den aktuellen Kapiteltext revalidiert, Enrichment läuft immer frisch, korrupte Cache-Datei = transparenter Miss. Dokumentierte Annahme: Verdikte sind pro Kandidat unabhängig von der Batch-Nachbarschaft (steht so im Code).

### Ehrlichkeit / Kosten
- **W10 TM-Fuzzy default-aus** (Merge `4edbd96`): Fuzzy-Scores am Korpus praktisch immer 0–7 % (Schwelle 50 %) bei 100–200 ms/Kapitel Kosten — jetzt opt-in (`SHOYA_TM_FUZZY=1`/`--tm-fuzzy`), Kandidaten-Cap 256, exakt der Default-Pfad. AGENT.md-Navigation nachgezogen (`dcf8504`).
- **W12 Log-Spam warn-once** (Merge `70bc969`): 980× dieselbe Auto-Warnung → einmal + Zähler.
- **W11 429-Quota-Park permitfrei** (Merge `f8be94b`): Lange Quota-Fenster parken ohne Permit (kein 60-s-Polling, kein Starvation-Vorsprung), kurze Holds unverändert gedrosselt; Real-429 weiter fail-fast.
- **W15 Effort-A/B — ehrlich negativ** (kein Merge nötig, kein Code): `reasoning.effort=minimal` wird vom Live-Gateway (opencode-go/beam-contributor) mit HTTP 400 `unsupported_parameter` abgelehnt; der Retry sendet ohne Feld → Effort erreicht das Modell nie. Gemessen (Kapitel 3–5, je Arm): Translator-Ø 28,7 s → 27,7 s (−3,6 %, Rauschen), think p50 +4,0 %, Wall +2,4 %, Guard identisch (17 vs. 16 Records, keine neue Klasse). **Default bleibt None.** Nebenbefund: Mit gesetztem Effort zahlte jeder Call einen verworfenen 400-Roundtrip — **W22** (Merge `50a683b`) merkt sich die Ablehnung jetzt pro Route (Provider+Modell) und sendet das Feld danach gar nicht mehr; OpenRouter-Pfad unverändert (untestet, kein Beweis dagegen).

### UI (Web/TUI)
- **W13 Politur-Reste** (Merge `ebf172f`): Current-State ehrlich, Prepass-Anzeige.
- **W16 Adoption** (Merge `ebc2605`): Monitor zeigt die Log-Quelle (strukturiert vs. Fallback-Tail); TM-Fuzzy/429-Park-Texte per Grep+Smoke als ehrlich verifiziert (kein falsches Fuzzy-Versprechen irgendwo).
- **W18 Dead-Code** (Merge `1992291`): toter TypeSafe-Key-Cluster entfernt (0 Caller). SystemOne-Producer-Reste in `src/web/settings.rs` sind **nicht** tot (dynamischer UI-Konsument inkl. `keys_total`) — Entfernung wäre API-Break + UI-Scope → Owner-Entscheid (siehe unten).
- **W19 Web-Politur** (Merge `81a00e6`): 5 Nits gefixt — darunter ein echter Datenverlust-Bug (Synopsis-Dialog rendierte immer leer; Speichern hätte den Text gelöscht), Doctor-Ausgabe mit ESC-Müll, unlesbares Disabled-Label, 420-px-Caption-Abschnitt, fehlender Bible-Leertext.
- **W20 TUI-Politur** (Merge `8500d79`): 16 Views × 2 Größen (170×45, 80×24) per PTY gesichtet, 5 Nits gefixt (RowActions-Glyph-Leak, Log-Leerzustand, About-Truncation, schmale Reserven in Project/Shelf). Kein W19-Analogon in der TUI (Textfelder zeigen Werte korrekt).
- **W21 Workers-A/B** (Merge `d138cbe`): `parallel_workers` 3→6 auf denselben Kapiteln 3–5 gemessen: **Wall −17,3 %** (1051,9 s → 869,8 s), 0× 429 in beiden Armen, queue_wait-p95 79,4 s → 38,3 s, Guard-blocking 19 → 16, needs_review 8/13 → 5/13, keine Deadline-Fehler. Default an allen 5 Stellen konsistent auf 6 gedreht (inkl. Streamlit-Fallback, sonst hätte das Formular wieder 4 geschrieben). Caveat: n=1 Lauf je Arm.

### Verifikation diese Nacht
- Finale Gates auf `main` `d138cbe`: Rust 1983 passed / 0 failed, Clippy −D warnings sauber, Web 106/106, Release-Build neu, Dist-Hash `CMth2qy7` im Binary verifiziert.

## Offen / braucht Owner (Morgen-Briefing)

1. **Push/Release nicht erfolgt** (alles lokal auf `main`) — siehe Owner-Frage unten. Vorgeschlagen: Push + Release v0.16.0 (Changelog aus den Wave-Commits generierbar).
2. **Effort-Setting-Warnung**: Wer `models.*.effort` auf einen Provider setzt, der `reasoning` ablehnt, lernt jetzt pro Route (W22) — der 400-Roundtrip passiert nur noch einmal pro Route und Prozess. Eine UI-Warnung („dieser Provider ignoriert Effort") wäre Folgewelle.
3. **SystemOne-Oberfläche in Web-Settings** (inert seit Welle 2a, aber UI-tragend): behalten, als inert labeln oder API-Feld + UI-Row entfernen (Break)?
4. **Offene Folgewelle** (bewusst nicht gebaut): TM-Suggestions-Anzeige im Monitor, Per-Prefix-Cache-Darstellung, Diagnostics-Duplikate/Gaps in QA, Tiles-Zählsemantik (DONE vs. Total), Enrichment-Fetch/Apply-Split für weiteres Presync-Overlap, `parallel_chapters`-Experiment.

## Zahlen-Anhang (Ist, aus dem historischen Debug-Bus, keine Live-Läufe diese Nacht außer A/B oben)

- Pipeline gesamt: 376,1 min Call-Summe; Translator 81 % (Think 84 % davon), Presync-Kette 34 %.
- TM-Fuzzy: Ø 100–200 ms/Kapitel bei ~0 Nutzen (s. o.).
- Guard: Stem-FPs −70 % (s. o.).
