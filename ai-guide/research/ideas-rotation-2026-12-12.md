# Ideen: API-Rotation für OpenCode Zen/Go + andere Anbieter — Limits sind konto-, nicht IP-gebunden

- **Scope:** Anbieterrealität (OpenCode Console/Zen + Go, OpenRouter, Cloudflare Workers AI,
  Google Gemini; Tokenrouter nur gestreift, s. u.) × honya-Ist-Zustand (`src/llm/egress/**`,
  `src/llm/client/{client_set,rate_limit,rate_source}.rs`, `src/model/config.rs`,
  `src/app/flows/settings_defs.rs`, `ops/model_rotator.py` + `ops/health_watchdog.py`).
  Keine Code-Änderung, kein Push — reine Recherche.
- **Stand (Basis):** `main` @ `32a764ffb67eafefa8d1528b4e1845482bd80ce6` auf Branch
  `Malte-Dzierzon/research-api-rotator-zen` (per Fast-Forward von `83b6209` auf `main`
  gehoben; der alte Checkout war Ancestor von `main` und kannte weder `ai-guide/` noch
  den Egress-Code). Alle Repo-Zeilenangaben gegen diesen Stand verifiziert.
- **Methode:** `ai-guide/research/*.md` zuerst vollständig gesichtet (9 Dateien:
  `app`, `data`, `llm`, `pipeline`, `problems-scan-A/B`, `ideas-{chunking,epub,llm,pipeline,tui}`;
  Überschneidungen s. §5), dann Primärquellen der Anbieter gelesen (Docs + ToS, Stand
  Abruf 2026-12-12). Unbelegte Aussagen sind als `[INFERENCE]` markiert; was nicht
  verifiziert wurde (v. a. Tokenrouter-Limits, Live-Verhalten ohne eigenen Key), steht
  unter „Unverifiziert/Annahmen".
- **Leitfrage:** „API-Rotator für OpenCode Zen und andere Anbieter (VPN-/Cloudflare-basierte
  Rotation) mit minimalem Enduser-Aufwand" — bewertet gegen (a) reale Limit-Semantik,
  (b) Account-/ToS-Risiko, (c) nötige Enduser-Schritte.

## Empfehlung in einem Satz

**Keinen VPN-/IP-Rotator und keinen Multi-Account-/Multi-Key-Rotator bauen oder als
Setup-Pfad dokumentieren** — die dokumentierten Limits greifen pro Konto/Workspace/
Billing-Account bzw. pro Modell, nicht pro IP oder Key (Ausnahme: Zens Free-Tier war
früher IP-gebunden, wird aber inzwischen per IP-Reputation geflaggt und ist aus honya
per API-Key ohnehin nicht nutzbar); stattdessen die schon vorhandene legitime Kette
(Scheduler-Hold → Lane-/Modell-Failover → bezahlte Stufe) sichtbar machen und um eine
**Cross-Provider-Fallback-Kette** ergänzen.

## Kosten-Nutzen-Ranking (Nutzen ÷ Aufwand, ToS-Risiko als Vetokriterium)

| Rang | Idee | Nutzen | Aufwand | ToS-/Account-Risiko | Erster Schritt (Kosten) |
|---|---|---|---|---|---|
| R1 | Bezahlpfad als dokumentierter Standard + ehrliche 429-UX („Tageslimit: +$10 Credits → 1000/Tag o. Provider wechseln“ statt stillem Hold-Loop) | Hoch (×20 Tagesquota bei OpenRouter; Go-`Use balance`; Console-PAYG ohnehin) | S (Doku + Toast-Text) | Keins | 429-Textpfad im Translator/Pool finden, Remedy-Hinweis je `limit_source` (0 LLM, Stub-Tests) |
| R2 | Cross-Provider-Failover: bei Konto-Quota-429 (nicht Upstream-Pool) auf nächsten *Provider* mit eigenem Kontingent (Go-Allowance → Console-PAYG-Key → OpenRouter) wechseln | Hoch (einzige Rotation, die mehrere getrennte Töpfe legal bündelt) | M | Niedrig (eigene Keys, bezahlte Kontingente) | Experiment E1/E2 (429-Bodies pinnen, Go-Base-URL proben) |
| R3 | Egress-Pool in Settings-UI + `docs/configuration.md` erschließen (heute nur Hand-Edit in `config.json`, dort undokumentiert) — als Health-/Firmenproxy-Feature, nicht als Quota-Rotation | Mittel (5xx-/IP-Block-Skip existiert schon, ist aber unauffindbar) | S–M | Niedrig bei legitimer Proxy-Nutzung; Zweck ist entscheidend (§3) | Settings-Row analog `FallbackModels`/`ExtraLanes` (S) |
| R4 | `ops/model_rotator.py` als Headless-Werkzeug behalten, Lücken schließen (Probe nur OpenRouter, Restart nötig) — kein TUI-Feature | Mittel für Headless-/Systemd-Betreiber, Null für interaktive TUI-Nutzer | S–M | Niedrig (rotiert Modelle im eigenen Config, keine Konten) | Probe auf Go/CF-Endpunkte erweitern od. ehrlich als OpenRouter-only kennzeichnen (S) |
| R5 | Lokales Gateway (z. B. LiteLLM) als optionale Power-User-Doku verlinken statt selbst zu bauen | Mittel (load-balancing/fallbacks/cooldowns als Fremd-Komponente) | S (nur Doku) / M (Betrieb durch Nutzer) | Niedrig mit eigenen bezahlten Keys; hoch, wenn für Free-Key-Rotation missbraucht — Tool ändert die Bewertung nicht | Ein Absatz in `docs/configuration.md` (S) |
| — | verwerfen: VPN-/residential-IP-Rotation pro Request | Fragil/0 (s. §3) | Hoch für Enduser (Proxy-Pool beschaffen/betreiben) | **Hoch** (OpenCode-ToS Punkte 4/„Usage Limits“, Cloudflare-SSA §2.2.1 c/j) | — |
| — | verwerfen: Multi-Account-/Multi-Key-Rotation desselben Free-Tiers | 0 bei OpenRouter (explizit), umgehungsartig bei Go/CF/Google | Hoch (Konten pflegen) | **Hoch** (OpenCode-ToS Punkt 4 wörtlich; Cloudflare §2.2.1 c/e; Google: per Projekt) | — |
| — | verwerfen: eigener Cloudflare-Worker als transparenter Relay zum Quota-Umgehen | 0 bei Konto-Limits; IP-Effekt s. §3 | Hoch (Worker deployen, Geheimnisse dort) | **Hoch** (Cloudflare-SSA §2.2.1 c + j „provide a … proxy services“) | — |

Reihenfolge ist Ranking: R1 vor R2, weil R1 ohne Code die häufigste Blockade
(OpenRouter-Free-Tageslimit / Go-Allowance) mit einem Satz und einem Kauf löst,
während R2 erst nach E1/E2 (echte 429-Semantik von Go/CF) gebaut werden sollte.

---
## 1. Realität der Limits — was begrenzt wen, pro was

Kurzform: **Fast alle dokumentierten Caps sind Konto-/Workspace-/Modell-Caps.
IP ist fast nur noch ein Missbrauchs-Signal (Flagging), kein Kontingent-Schlüssel mehr.**
Details je Anbieter (alle Zahlen gegen die unten verlinkten Primärquellen, Abruf 2026-12-12):

### 1.1 OpenCode Console (ehemals „Zen“, `opencode.ai/docs/console/models`)

- **Bezahlt (PAYG):** Credits, Abrechnung pro Token (Tabelle je 1M Tokens je Modell),
  4,6 % + $0,31 Processing-Fee pro Credit-Kauf; Budgets pro Workspace/Member
  (`/console/budgets`). Ein dokumentierter RPM/RPD-Request-Cap für bezahlte Modelle
  wurde in den gelesenen Docs **nicht gefunden** `[INFERENCE: Fehlen in der Doku ist kein
  Beweis für „unbegrenzt“ — Upstream-Provider der Modelle können eigene 429s liefern]`.
- **Free-Chat-Modelle:** „Free-tier chat models require OpenCode; use paid models or Go
  from other clients“ (Docs, Endpoints-Abschnitt). D. h. die Free-Modelle (Big Pickle,
  DeepSeek V4.1 Flash Free, MiMo-V2.6-Flash Free u. a., alle „for a limited time“)
  sind **aus honya per API-Key gar nicht adressierbar** — ein „Zen-Free-Rotator“ für
  honya hätte keine Ziel-API.
- **Free-Enforcement ist (weiterhin) IP-sichtbar:** Issue #59257 (2026-10-26): Neue
  Nutzer hinter derselben Firmen-IP (je eigener Account) sofort „Free usage limit
  reached“; Bot-Antwort: Limit wird vom Zen/Console-Service gezählt und durchgesetzt,
  nicht vom App-Client. Issue #57102: Fehlermeldung „…abusive traffic from this IP
  address“ (Maintainer: „Shared VPN addresses are often flagged … can't make exceptions“).
  Einzelne Free-Modelle haben zusätzlich ein „own daily request limit“ (Docs: Muse
  Ember 1.1 Free, SubQ Savant 1.4 Free).

### 1.2 OpenCode Go (honyas `Provider::OpenCodeGo`, Basis-URL im Repo noch legacy s. §5/G4)

- **Ein gemeinsamer Allowance-Topf für alle bezahlten Modelle**: 5-h-Limit = 20 % der
  Monats-Allowance (Fenster ab erster Nutzung), Wochenlimit = 50 % (Reset Mo 00:00 UTC),
  Monats-Reset mit Billing-Cycle. Modellwechsel zieht **denselben** Topf ab (gewichtet
  über die modellbezogenen Monatslimits, z. B. Kimi K3: $15 Go / $60 Go Plus pro Monat
  bei Alleinnutzung). Pläne: Go $10, Go Plus $40, Go Teams $20/Member (dort eigenes
  Kontingent pro Member). **Folge: Modell-Rotation innerhalb von Go kauft kein
  zusätzliches Kontingent** — exakt die Fehlannahme, die ein naiver „Free-Model-Rotator“
  für Go nahelegen würde.
- **Legitime Eskalation ist eingebaut:** Nach Limit sind Free-Modelle weiter nutzbar,
  oder „Use balance“ fällt auf das PAYG-Guthaben (Console-Preise) zurück statt zu
  blockieren. Das ist die vom Anbieter vorgesehene „Rotation“ Go → PAYG.
- **Missbrauchs-Monitoring:** „Traffic is monitored for abuse“; Client soll typischen
  Agent-Traffic, eigene User-Agent und stabile Session-ID (`x-opencode-session`)
  senden (honya sendet die Session-ID für opencode.ai-URLs bereits,
  `src/llm/client/wire_flags.rs`/`client.rs` `opencode_session_for_url`).
- **Was ein zweiter Key/Acct im selben Workspace bringt:** Go deckt „the member who
  subscribes and the workspace's API keys“ — Keys teilen sich das Kontingent
  `[INFERENCE: aus der Workspace-Formulierung; ein Live-Test mit eigenem Key steht aus (E3)]`.

### 1.3 OpenRouter (honyas Default-Provider; `:free`-Varianten)

- **Free `:free`-Modelle:** 20 Requests/Minute; Tageslimit **50/Tag** bei <10
  lifetime gekauften Credits, **1000/Tag** ab ≥10 (Abrundung: 9). Zähler ist
  konto-global: `GET /api/v1/key` liefert `free_model_daily_requests` (used/limit/
  remaining) „for the account that owns the key“ (Limits-Doku). **Wörtlich in der Doku:
  „Making additional accounts or API keys will not affect your rate limits, as we
  govern capacity globally“** — Multi-Key-Rotation ist hier also nicht nur riskant,
  sondern nachweislich wirkungslos; Lastverteilung geht nur über *Modelle* (unterschiedliche
  modellbezogene Limits) `[INFERENCE: der Account-Tageszähler selbst ist modellübergreifend;
  die Doku sagt „different rate limits for different models“ vor allem zum Per-Minute-/
  Upstream-Kontext — E3 misst das mit 1–2 Requests nach]`.
- **Bezahlte Modelle:** kein plattformseitiges Request-Cap; 429 kommt dann vom
  Upstream-Provider → OpenRouter retried automatisch über andere Provider desselben
  Modells (Fallback-Routing) und unterstützt konfigurierbare Fallback-Modelle.
  Genau diesen Marker nutzt honya (§5).
- **Per-IP gilt nur für Key-Management** (`/keys`, `/key`, `/credits`-Bursts),
  nicht für Inference; plus Cloudflare-DDoS-Schutz. VPN-Wechsel ändert am
  Free-Tageskontingent nichts.
- **honya-Größenordnung** `[INFERENCE aus Pipeline-Zahlen]`: ~3–5 Requests pro Chunk
  (Translator inkl. Retry, Reviewer, Orchestrator-Metadaten) → 50/Tag ≈ ein halbes
  Kapitel, 1000/Tag ≈ 6–8 Kapitel. Der $10-Kauf ist damit der billigste „Rotator“,
  der existiert (R1).

### 1.4 Cloudflare Workers AI (honyas `Provider::Cloudflare` — als *Anbieter*, nicht als Relay)

- **Free-Allokation pro Account:** 10.000 Neurons/Tag (Reset 00:00 UTC), darüber
  $0,011/1.000 Neurons (Workers Paid). Einige Modelle erfordern Paid-Plan bzw.
  Prepaid-AI-Gateway-Credits.
- **Raten:** Text-Generation Default 300/min; Modelle, die Workers Paid erfordern:
  **20/min pro Account und Modell** (50/min mit Prepaid-AI-Gateway-Credits).
- **Größenordnung:** 10.000 Neuronen/Tag ≈ `@cf/meta/llama-3.1-8b-instruct`:
  75.147 Neuronen/1M Output-Tokens → ~133k Output-Tokens/Tag frei (Input:
  25.608/1M → ~390k); bei 70b-Modellen (204.805/1M Output) nur ~49k/Tag. Ein
  Volumen-Kapitel sprengt das schnell — der legale Weg ist Paid ($5/Monat Workers
  Paid + ~$0,83 pro 1M Output-Tokens beim 8b-Modell), nicht Account-Vermehrung (§3).
- Der **Repo-Pool (`src/llm/egress/**`) nutzt Cloudflare nicht als Relay**; „Cloudflare-
  basierte Rotation“ als Anbieter-Rotation (mehrere CF-Accounts) ist ein anderes,
  verworfenes Konzept (§2, §3).

### 1.5 Google Gemini (honyas `Provider::Google`, Interactions API)

- „**Rate limits are applied per project, not per API key**“ (RPM/TPM/RPD je nach
  Modell); Usage-Tiers (Free → Tier 1 ab $5 Prepay → Tier 3) werden am **Billing
  Account** bestimmt, alle verknüpften Projekte erben Tier + Caps.
- Folge: Key-Rotation *innerhalb* eines Projekts ist definitionsgemäß wirkungslos;
  Projekt-Vermehrung zur Free-Quota-Multiplikation ist Umgehung (Google-APIs-ToS
  verbietet das Umgehen dokumentierter API-Limits — Sekundärzitat aus
  Google-Developer-Forum, Abruf 2026-12-12, als solches markiert).

### 1.6 Tokenrouter

Kein Primärbeleg für Limit-Semantik in dieser Recherche gefunden (nur Repo-interne
Aussagen: „Same wire format as OpenRouter, different base URL and key“,
`settings_defs.rs:305`). **Keine Empfehlung wird auf angenommene Tokenrouter-Limits
gestützt**; Behandlung wie „eigener Provider-Topf mit eigenem Key“ ist
`[INFERENCE]` und gehört in E1/E2.

---
## 2. Warum IP-/Key-/Account-Rotation die falsche Ebene trifft

| Limit-Typ (Beispiel) | Wirkt IP-Wechsel? | Wirkt zweiter Key (gleiches Konto)? | Wirkt zweiter Account? | Legitimes Gegenmittel |
|---|---|---|---|---|
| Konto-Tagesquota Free (OpenRouter `:free` 50/1000 pro Tag) | Nein | Nein (Doku wörtlich, §1.3) | Nein (Doku wörtlich) | ≥$10 Credits kaufen (1000/Tag) oder bezahlte Variante/Provider (R1/R2) |
| Geteilter Allowance-Topf (OpenCode Go 20 %/50 %/100 %) | Nein | Nein (Workspace-Topf, §1.2) | Umgehung (§3) | „Use balance“ PAYG-Fallback ist eingebaut; danach Providerwechsel (R2) |
| Tagesallokation pro Account (Cloudflare 10k Neuronen) | Nein | Nein (Account-Ebene) | Umgehung (§3) | Workers Paid + Neuronen-Preis (§1.4) |
| Per-Projekt-Limits (Gemini RPM/TPM/RPD) | Nein | Nein (per Projekt, nicht per Key) | Umgehung (§3) | Billing-Tier heben (ab $5 Prepay Tier 1) |
| Per-IP Free-Tier (Zen Free, historisch) | **Früher ja**, heute flagging-gefährdet (s. u.) | n/a (ohne OpenCode-Client gar nicht nutzbar) | Umgehung (§3) | Go oder PAYG-Key aus honya; für OpenCode-Nutzer: eigener Provider-Key |
| Upstream-Shared-Pool-429 (OpenRouter-Marker) | Nein | Nein | Nein | Modell-/Provider-Fallback ohne Warten — honya tut das schon (§5) |
| Per-Minute-Burst (20 RPM Free) | Nein (konto-/modellbezogen) | Nein | Nein | Pacing: Scheduler-`Retry-After`-Gate + AIMD (existiert, §5) |
| IP-Reputation/WAF/Regional-Block, Slot-5xx | Ja (anderer Egress) | Nein | Nein | Egress-Pool mit eigenem legitimen Proxy + Cooldown-Skip (existiert, §5) |

### 2.1 Der Zen-Free-IP-Fall — der einzige, wo IP-Wechsel je „funktionierte“, und warum er kein Produkt trägt

- **Historie:** Gelöschter GitHub-Thread #34344 (via Socket-Bericht, 2026-10-29,
  archiviert): Limits an IP gebunden; VPN-Wechsel stellte Zugriff wieder her,
  Autor automatisierte IP-Wechsel über Wochen; HN-Kommentar (2026-09-05): „high-quality
  proxies → basically unlimited agent compute“. Später widersprüchliche Berichte,
  ob der Wechsel noch hilft; OpenCode-Changes im Oktober 2026 (neuer Inference-Service,
  sichtbarere Budgets in v2.2.0) — Fix-Status laut Socket **unklar**.
- **Header-Spoofing ist zu:** PR #55120 (2026-10-13) „stop stripping legacy Zen headers“:
  Inference ignoriert `x-zen-ip`/`x-zen-model`; Cloudflare überschreibt `x-real-ip`
  und lehnt client-gesendetes `CF-Connecting-IP` mit 403 ab. Gefälschte Forwarding-
  Header als „Rotation“ sind damit technisch tot — nur echte andere Egress-IPs blieben.
- **Echte VPN-/Datacenter-IPs werden aktiv geflaggt:** „abusive traffic from this IP“
  (Issue #57102, Maintainer-Tarquinen: geteilte VPN-Adressen werden oft geflaggt,
  keine Ausnahmen). Ein Rotator bräuchte also residential/mobile Proxies in Zahl —
  Kosten + Betriebsaufwand beim Enduser, exakt gegen „minimaler Enduser-Aufwand“.
- **Für honya ohnehin gegenstandslos:** Free-Chat-Modelle erfordern den OpenCode-Client
  (§1.1). Wer Zen-Free per IP rotieren wollte, müsste OpenCode als Proxy missbrauchen
  oder dessen Client-Verhalten nachbauen — beides außerhalb jeder dokumentierten API
  und ToS-relevant (§3).
- **MAC-Spoofing-Vorwurf (#63931) ist ungeklärt/beweisfrei:** Issue wurde ohne Log-Belege
  geschlossen; Bot fand keinen MAC-Code. Wird hier **nicht** als Fakt verwendet.

### 2.2 Cloudflare-Worker als Relay — was er technisch ändert (und was nicht)

- Ein eigener Worker vor OpenRouter/OpenCode ändert die **Egress-IP** (Cloudflare-
  Datacenter-Range, von vielen Kunden geteilt) — nicht Konto, Key, Modell oder
  Allowance. Gegen Konto-Caps (§1.3–§1.5) wirkungslos; gegen IP-Reputation
  eher kontraproduktiv (geteilte, als Proxy erkennbare Adressen, §2.1).
- Für legitime Zwecke (Region/WAF/Datacenter-Block, Firmenproxy) leistet honyas
  Egress-Pool (`reqwest`-Proxy-Slots, §5) dasselbe ohne Fremd-Deploy — der Worker
  wäre Doppel-Infrastruktur mit Secrets im fremden Konto.
- Vertraglich ist der Worker-Relay zusätzlich die schlechteste der Optionen (§3,
  Cloudflare-SSA §2.2.1 j).

---
## 3. Account-/ToS-Risiken — die Klauseln, die den Rotator verbieten

Sinngemäß zitiert, Fundstellen in den Quellen (§9); keine Rechtsberatung.

- **OpenCode Terms of Use (effektiv 2026-11-25), Abschnitt „Are there restrictions…“ Nr. 4:**
  verboten ist, „creates, maintains, or uses accounts in bulk, or creates, maintains, or
  uses **multiple accounts to circumvent usage limits**, access restrictions, billing
  obligations, promotions, suspensions, or any other restriction“. Nr. 14 verbietet
  Resale/Weitergabe von „account, API key, credentials, or Credits“ ohne schriftliche
  Freigabe. „Usage Limits“ erlaubt OpenCode, Limits jederzeit anzupassen; bei
  Verstoß droht Termination/Suspension — bei Verstoß durch den Nutzer inkl.
  Verfall vorausbezahlter Credits ohne Refund. Ein als Feature gebauter IP-Rotator mit
  dem dokumentierten Zweck „Free-Limit umgehen“ fällt `[INFERENCE]` unter den
  Umgehungs-Tatbestand (die Klausel nennt „multiple accounts“ wörtlich; VPN-Wechsel
  ohne Multi-Account ist dort nicht namentlich genannt, aber Zweck + „any other
  restriction“ + Fraud/Abuse-Kündigung decken ihn plausibel ab — Titel-/Risikoangabe
  dieses Dokuments folgt dieser Lesart).
- **Cloudflare Self-Serve Subscription Agreement (2025-09-12), §2.2.1:** verboten ist
  (c) Nutzung „intended to circumvent Service-specific usage limits, quotas, or other
  restrictions“, (e) Software/Agenten, „so as to produce multiple accounts“, und
  (j) die Services zu nutzen, „to provide a virtual private network or other similar
  proxy services“. §8: Cloudflare kann bei Verstoß gegen §2.2 sofort suspendieren/
  terminieren, generell auch ohne Grund und ohne Notice. Trifft sowohl CF-Account-
  Rotation (Workers-AI-Free-Allokation ×N) als auch den selbstgebauten Relay-Worker
  als Produktmuster. `[INFERENCE: Ein rein privater Worker nur für den eigenen Client
  ist schwächer als „provide proxy services“ an Dritte zu lesen — für eine an Endnutzer
  ausgelieferte Anleitung bleibt das Muster angreifbar; honya sollte es nicht lehren.]`
- **OpenRouter:** Die Limits-Doku entwertet Multi-Account/Key-Rotation faktisch
  („govern capacity globally“, §1.3) — hier ist das Risiko weniger Ban als
  erwiesene Nutzlosigkeit; die ToS sehen Suspension bei Verstoß vor (Abschnitt 5.5,
  nur als Suchauszug gesichtet, daher keine Klausel-Zitate daraus). Der ehrliche
  Support-Pfad der Doku lautet: Credits kaufen oder bezahlte Variante/Fallback-Modelle.
- **Google:** Limits per Projekt/Billing-Account (§1.5); Umgehung dokumentierter
  Limits über Projekt-Vermehrung nach Google-APIs-ToS unzulässig (Sekundärzitat, §1.5).
- **Praktische Konsequenz für honya als Auslieferer:** Ein Rotator, dessen *beworbener
  Zweck* Umgehung ist, gefährdet die Konten der Nutzer (Termination, Credit-Verfall) —
  und würde in Doku/Issues als Anleitung dazu auftreten. Neutrale Infrastruktur
  (Proxy-Slots für einen vom Nutzer ohnehin betriebenen Firmen-/Relay-Proxy, Health-
  Cooldown) ist davon zu trennen: Die Klauseln knüpfen an den **Umgehungszweck**
  („intended to circumvent“) und an Account-Vermehrung an, nicht an HTTP-Proxies
  schlechthin. Genau deshalb gehört der Egress-Pool als Health-Feature dokumentiert
  (R3), aber nie als „Quota-Rotator“ vermarktet.

## 4. Legitime Alternativen mit minimalem Enduser-Aufwand (Einordnung)

- **Multi-Key-Fallback über *bezahlte, getrennte* Kontingente (R2):** Go-Allowance,
  Console-PAYG-Balance und OpenRouter-Credits sind drei ökonomisch getrennte Töpfe
  desselben Anbieters bzw. verschiedener Anbieter. Ein Fallback über diese Töpfe ist
  normaler Provider-Wechsel mit eigenen Keys — kein Umgehungsmuster. Das ist die
  einzige „Rotation“, die honya als Feature anbieten sollte.
- **Vorhandene Free-Model-Rotation (`ops/model_rotator.py`):** Repo-eigenes
  Headless-Werkzeug (Pool aus den config-Modellen geseedet, nie erfunden; Log-Scan/
  Probe auf Erschöpfung; Cooldown 6 h; `config.json`-Rewrite nur `models`-Objekt;
  Reload nur mit `--signal` via systemd/SIGTERM). Für interaktive TUI-Nutzer wertlos
  (Restart nötig, kein Live-Failover), für den Headless-Betrieb legitim (eigene
  Modelle/Kontingente) — als solches behalten (R4), nicht zum TUI-Rotator ausbauen.
- **Externe Gateways (LiteLLM als Vertreter):** Router mit Load-Balancing über
  mehrere Deployments, Fallbacks und Cooldowns ist ausgereift — aber ein
  selbst zu betreibendes Gateway widerspricht „minimaler Enduser-Aufwand“ im Produkt
  und ändert an der ToS-Bewertung nichts: Mit eigenen bezahlten Keys legitimer
  Provider-Fallback, zur Free-Key-Vermehrung eingesetzt dieselbe Umgehung wie
  Hand-Rotation. Höchstens dokumentieren (R5), nicht einbetten.
- **Pacing statt Rotation:** Per-Minute-Bursts (der häufigste 429 in Pool-Läufen)
  löst weder IP noch Key, sondern Zurückhaltung: honyas zentraler Scheduler mit
  `Retry-After`-Gate, Lane-Priorität und AIMD existiert (§5). Offen ist nur die
  AIMD-Episoden-Semantik (Ideas-Pipeline P4) — das ist die ehrliche Baustelle,
  nicht ein Rotator.

---
## 5. Ist-Zustand auf `main` — was honya schon kann (und die echten Lücken)

Abgrenzung: `ai-guide/research/llm.md` beschreibt Cleanup-Duplikate dieser Zone
(F6 60-s-Hold-Konstante 5×, F7 drei Hold-Gates, F1/F2 doppelte 429-Klassifikation);
`ideas-llm-2026-12-11.md` verwirft „Egress-Stickiness für Cache“ als Nicht-Idee;
`ideas-pipeline-2026-12-11.md` P4 behandelt die AIMD-Episoden-Semantik. **Nichts davon
wird hier wiederholt.** Neu ist nur die produkt-/anbieterbezogene Bewertung unten.

### 5.1 Vorhanden (verifiziert gegen `main` @ 32a764f)

- **Zentraler Scheduler** (`src/llm/client/rate_limit.rs:1-18,196-239`): ein
  `ProviderScheduler` pro Endpoint (`base_url`), `Retry-After`-Gate (`not_until`),
  In-Flight-Cap (Default 1024 = praktisch unbegrenzt), Lane-Priorität
  Translation > Background. Verhindert Retry-Stürme paralleler Worker.
- **429-Klassifikation mit zwei Routen** (`src/llm/client/rate_source.rs:1-16,273-308`):
  OpenRouter-`limit_source=upstream_provider_shared_pool` → sofort Failover, nie
  blockieren; alles andere (v. a. Free-Tier pro Minute) → Hold `min(reset, 60 s)`
  über Scheduler/AIMD. Reset-Hinweise aus Header/Body in drei Datumsformaten.
- **FailoverClient** (`src/llm/client/client_set.rs:34-133,219-236`): nur bei
  `is_failover_route()` (Upstream-Pool) wird einmalig auf Extra-Lanes (eigene
  `base_url`, eigener Scheduler-Key, **gleicher OpenRouter-Key**, `:294-341`)
  und danach auf `fallback_models` am Primär-Endpoint gewechselt; Stream-Failover
  nur vor dem ersten Delta (kein Doppel-Feed). Test
  `free_tier_429_never_fails_over` pinnt: Free-Tier-429 hält, failovert nie.
  UI-Zeilen existieren: „Fallback models“ / „Extra lanes“ als Textfelder
  (`src/app/flows/settings_defs.rs:335-348`), Config `fallback_models`/`extra_lanes`
  (`src/model/config.rs:158-167`).
- **Egress-Pool** (`src/llm/egress/{config,pool,health}.rs`): optionale
  `reqwest`-Proxy-Slots **nur für den Default-(OpenRouter-)Client**
  (`client_set.rs:238-292`); Strategien `Sticky`/`Spread`, Cooldown Default 30 s
  (geclampt 1…60 s), Health aus 429/5xx/Stall/Transport pro Slot, Direct-Fallback
  wenn alle Proxies kühlen. Slots teilen den `scheduler_key` der direkten Endpoint
  (`pool.rs:176-182`) — Kontoquota unverändert, genau wie `ideas-llm` festhält.
  Leere Config = byte-identischer Direktpfad. Installiert beim ClientSet-Bau,
  Reload = neuer Pool (kein Watcher).
- **Headless-Rotator** (`ops/model_rotator.py`, `ops/README.md`): Pool
  `~/.config/honya/free_models.json`, Seed nur aus config-Modellen
  (`seed_pool_from_config`, `:102-116`), Erschöpfung per Log-Tail-Scan
  (429 erst mit HTTP-/Quota-Kontext, `:40-53`) oder 1-Token-Probe
  (**nur OpenRouter**, `:197-204`); Rotation schreibt Rollen in `config.json`
  (`apply_roles`, `:237-267`), Wirkung im laufenden Headless-Prozess nur mit
  `--signal` (systemd-Restart oder SIGTERM an Lock-PIDs, `:16-19,315-338`).
  `ops/health_watchdog.py` kann ihn per Hook periodisch aufrufen.

### 5.2 Lücken (die eigentlichen, neuen Befunde)

- **G1 — Kein Cross-Provider-Failover.** Der Provider eines Agenten ist fix
  (`AgentModel.provider`, `ClientSet::for_provider/for_agent`); `fallback_models`
  und `extra_lanes` bleiben im OpenRouter-Key-Universum (Lanes teilen
  `resolve_api_key`). Ist der Go-Topf leer, wechselt nichts automatisch auf
  Console-PAYG oder OpenRouter — obwohl das die einzige legale „Rotation“ mit
  mehreren Töpfen wäre (R2). Go/CF-429-Bodies tragen keinen OpenRouter-`limit_source`;
  sie klassifizieren heute als `Unknown` → Hold, auch wenn Warten sinnlos ist
  (Monats-Allowance) `[INFERENCE aus rate_source.rs-Logik; Live-Bodies unverifiziert (E1)]`.
- **G2 — Keine ehrliche Tageslimit-UX.** Ein Free-Tages-429 (Reset in Stunden) wird
  als Rate-Limit-Hold in 60-s-Schritten weitergereicht (`capped_wait`,
  `rate_source.rs:300-308`); Nutzer sehen Druck, aber kein Remedy („+$10 Credits →
  1000/Tag“, „Use balance an“, „Provider wechseln“). Der Pool markiert Druck nur über
  String-Präfixe weiter (Pipeline-F7, dort behandelt — hier nur die UX-Folge).
- **G3 — Egress ist unsichtbar.** Kein Settings-Row für `egress`
  (Suche in `settings_defs.rs`: 0 Treffer — anders als bei `FallbackModels`/`ExtraLanes`),
  kein Wort in `docs/configuration.md` (Suche: 0 Treffer). Hand-Edit in `config.json`
  ist für Endnutzer der Maximalaufwand für eine vorhandene Funktion (R3).
- **G4 — OpenCodeGo-Basis-URL ist legacy.** Repo: `https://opencode.ai/zen/go/v1`
  (`src/llm/client/wire_flags.rs:6`); aktuelle Go-Doku nennt
  `https://opencode.ai/inference/go` als API-Zugang (mit models-endpoint
  `/inference/go/v1/models`). Ob der Legacy-Pfad per Kompatibilitäts-Layer noch
  antwortet, ist ohne Key-Probe unverifiziert (E2) — vor jedem Go-Rotator-Thema
  zuerst E2.
- **G5 — Rotator deckt nur OpenRouter + nur Headless.** Probe verweigert
  Nicht-OpenRouter (`None` = nicht rotieren, `:203-204`); Rotation braucht
  Prozess-Neustart. Interaktive TUI-Läufe profitieren von `ops/` gar nicht (R4).

---
## 6. Ideen im Detail (R1–R5)

### R1 — Bezahlpfad dokumentieren + 429-Remedy-UX (S / niedrig) — sofort

- **Fundstelle:** `rate_source.rs` klassifiziert nur Upstream-Pool vs. Rest;
  `route_for`/`capped_wait` (60-s-Decke) kennt kein „Tageslimit erreicht“.
- **Vorschlag:** (a) Doku-Abschnitt „Wenn Free nicht reicht“: OpenRouter ≥$10 Credits
  (50→1000/Tag), Go-„Use balance“ anschalten, Console-PAYG-Key — je ein Satz mit
  Kosten (20× Tagesquota für einmalig $10 ist die stärkste Zahl). (b) UX: Bei
  wiederholtem Hold ohne Reset < Fensterende einen Remedy-Toast/Log zeigen
  („Free-Tageslimit erreicht — Credits/Provider wechseln statt zu warten“).
  Kein automatischer Failover auf Tagesbasis (Warten auf 1000er-Reset ist
  Provider-Sache, nicht honya-Sache).
- **Aufwand/Risiko:** S / niedrig. Reine Text-/Doku-Änderung + ggf. ein Zähler
  im Scheduler; kein Wire-Verhalten.

### R2 — Cross-Provider-Failover-Kette (M / niedrig–mittel) — nach E1/E2

- **Hypothese:** Go-Allowance leer ≠ „alle Anbieter leer“. Console-PAYG und
  OpenRouter (bezahlte Variante) haben eigene Budgets. Ein einmaliger Wechsel
  `Go → Console-PAYG-Key → OpenRouter` (gleiche Modell-IDs, wo verfügbar) rettet
  Läufe, ohne Konten zu vermehren.
- **Fundstelle/Umbau:** `FailoverClient` (`client_set.rs:34-133`) kennt heute nur
  Lanes (gleicher Key) + `fallback_models` (primärer Endpoint). Erweiterung:
  konfigurierbare Provider-Kette pro Agent (z. B. `provider_fallbacks:
  [opencodego, openrouter]`), ausgelöst nur bei als „Konto-Quota“ klassifizierten
  429s (Marker aus E1, nicht bei Per-Minute-Holds und nicht mid-stream nach
  erstem Delta — bestehende Stream-Garantie bleibt). Jeder Ziel-Provider 1×,
  kein Loop (Bestandsmuster).
- **Aufwand/Risiko:** M / mittel-niedrig. Qualitätssprünge zwischen Providern sind
  sichtbar (anderes Modell ⇒ anderer Stil) — darum opt-in per Config, Default aus,
  und im Log als Wechsel markieren (wie `log_switch` heute).

### R3 — Egress-Pool auffindbar machen (S–M / niedrig)

- **Fundstelle:** `EgressConfig` (`egress/config.rs:30-46`, `model/config.rs:186-189`)
  ohne Settings-Row und ohne Doku-Eintrag (G3).
- **Vorschlag:** Settings-Textfeld „Egress proxies“ analog `ExtraLanes`
  (URL-Liste) + Hilfezeile, die den legitimen Zweck benennt (Firmenproxy,
  IP-Block/WAF umgehen, Slot-5xx überspringen) und ausdrücklich sagt: ändert
  kein Konto-Limit. Dazu 5 Zeilen in `docs/configuration.md`.
- **Aufwand/Risiko:** S–M / niedrig. Deklarations-getriebenes Formular
  (`settings_defs.rs`) + Verdrahtung wie bei `FallbackModels`; Pool-Logik bleibt.

### R4 — `ops/model_rotator.py` ehrlich abgrenzen statt ausbauen (S–M / niedrig)

- **Fundstelle:** Probe nur OpenRouter (`:203-204`), Log-Scan-Muster, `--signal`-Restart.
- **Vorschlag:** (a) In `ops/README.md` als Headless-/Systemd-Werkzeug kennzeichnen
  (schon fast so), mit Satz „kein TUI-Feature“. (b) Optional: Probe für
  `opencodego`/`cloudflare`-Einträge über deren dokumentierte Endpunkte, sonst
  `None` wie heute (nie raten). Kein Live-Failover im laufenden Prozess versprechen —
  das kann nur der Rust-Pfad (FailoverClient), der Pool-429s schon behandelt.
- **Aufwand/Risiko:** S (Doku) bis M (Proben je Provider, braucht E1-Bodies) / niedrig.

### R5 — Fremd-Gateway nur verlinken (S Doku / M Nutzer-Betrieb)

- **Vorschlag:** Ein Absatz in `docs/configuration.md`: „Wer mehrere eigene
  Provider-Keys zentral routen will, kann ein LiteLLM-Gateway vor honya hängen
  (`extra_lanes` auf `http://127.0.0.1:4000/v1`)“ — `extra_lanes` kann das schon
  (`client_set.rs:300-341`, teilt aber den OpenRouter-Key für Lane-Clients;
  Gateway-Key wäre ein Config-Feld — kleine Lücke, falls je Bedarf).
- **Grenze:** Keine Anleitung zur Free-Key-Rotation über das Gateway (§3/§4).
- **Aufwand/Risiko:** S / niedrig (nur Doku); Gateway-Betrieb liegt beim Nutzer.

---

## 7. Experimente (falsifizierbar, alle ohne ToS-Bruch; kein VPN-/Multi-Account-Test)

### E1 — Echte 429-Bodies pinnen (S, 0–wenig LLM-Kosten)

- **Frage:** Wie klassifizieren Go-, Console- und Cloudflare-429s in
  `rate_source.rs` (heute: OpenRouter-Marker oder `Unknown`→Hold)?
- **Vorgehen:** Mit eigenen Keys je 1–3 provozierte 429s mitholen (Go: Allowance
  künstlich nicht erschöpfen — stattdessen Doku-/Fehlerform aus Console-Usage-API
  ablesen bzw. bei echtem Limit sanitisierte Bodies aus Debug-Log eines normalen
  Laufs übernehmen), Bodies anonymisiert als `tests_wire`-Fixtures einchecken,
  Klassifikation + `Retry-After` gegen `route_for` testen.
- **Falsifikation:** Zeigt ein Go-Monats-429 denselben Hold-Pfad wie ein
  Per-Minute-429 (60-s-Schritte bis Fensterende), ist G1 empirisch bestätigt und
  R2 braucht den neuen Klassifikator. Kosten: nur Fixtures + Tests, keine Requests
  über die ohnehin anfallenden hinaus.

### E2 — Go-Basis-URL: legacy vs. `/inference/go` (S, 2 Requests mit eigenem Key)

- **Frage:** Antwortet `https://opencode.ai/zen/go/v1/chat/completions` (Repo-Stand)
  noch, oder nur `https://opencode.ai/inference/go/...` (aktuelle Doku, G4)?
- **Vorgehen:** Je ein 1-Token-Chat-Request mit eigenem Go-Key an beide Pfade
  (Session-Header wie honya ihn setzt), Status/Fehlerform vergleichen.
- **Entscheid:** 404/leerer Legacy-Pfad ⇒ Basis-URL-Migration als Bugfix-Ticket
  vor jeder Go-Feature-Arbeit; beidseitiges 200 ⇒ Legacy ist Kompatibilitätspfad.

### E3 — OpenRouter: zweiter Key / zweites Modell am Tageszähler (S, wenige Free-Requests)

- **Frage:** Bestätigt `free_model_daily_requests` den Doku-Satz empirisch?
- **Vorgehen:** Mit Testaccount (<10 Credits): `GET /api/v1/key` → ein Free-Request
  mit Key A / Modell X → Zähler; ein Request mit Key B (gleiches Konto) und einem
  mit Modell Y → Zähler. Erwartung: ein Konto-Zähler für alle `:free`-Modelle.
- **Entscheid:** Zeigen sich getrennte Zähler, ist die Doku-Formulierung enger zu
  lesen („different limits for different models“) und R1-Text muss das abbilden.
  Kosten: 3 Free-Requests des eigenen Testkontos.

### E4 — Egress-Pool-Soak ohne externe Kosten (S–M, lokal)

- **Frage:** Trägt der Pool den versprochenen Slot-Wechsel im Live-Lauf?
- **Vorgehen:** Lokaler Stub-LLM (bestehende Test-/Mock-Infrastruktur) hinter
  2 Proxy-Slots (z. B. `tinyproxy` lokal oder Stubs, die 429/5xx je Slot
  zurückgeben); Slot 0 killen → Cooldown-Skip, Direct-Fallback, kein Chunk-Doppel-
  Append (Ordered-Commit), `count_429` je Slot.
- **Entscheid:** Lücken im Health-Feeding (z. B. Google-Pfad ohne `note_health`,
  `llm.md` F2) werden sichtbar; Pool bleibt OpenRouter-only, bis F2 geschlossen ist.

### E5 — Tageslimit-UX im Stub-Lauf (S, 0 LLM)

- **Frage:** Hilft der Remedy-Hinweis (R1b) messbar statt Hold-Schleife?
- **Vorgehen:** Stub-Client, der nur Free-Tages-429s mit fernem Reset liefert;
  Lauf mit/ohne Hinweis fahren; Metriken: Zeit bis Nutzer-Entscheid (Abbruch/
  Providerwechsel), Fehlertext-Score in QA. Kein Live-Account nötig.

### E6 — Zen-Free per API-Key: Erwartungswert „Abweisung“ (S, 1 Request)

- **Frage:** Bestätigt die API die Doku-Aussage „Free-tier chat models require
  OpenCode“ auch für honya-artige Clients (eigener Console-Key, UA `honya/…`)?
- **Vorgehen:** Ein Request an einen Free-Modell-Endpunkt mit eigenem (Paid-)
  Console-Key; Fehlerform dokumentieren, **kein** Workaround bauen.
- **Entscheid:** 200 hieße: Doku verkürzt (dann Free-Modelle ehrlich als
  „limited time, kann jederzeit entfallen“ einordnen, immer noch kein Rotator);
  401/403 bestätigt G-/§1.1-Befund. Kein zweiter Account, keine IP-Tricks.

**Ausdrücklich keine Experimente:** VPN-Wechsel-Soaks, Residential-Proxy-Pools,
Cloudflare-Multi-Account-Läufe, MAC-/Header-Tricks. Sie wären Umgehungen nach
§3-Klauseln und sind als Produktwissen wertlos, weil ein „Erfolg“ die ToS-Lage
nicht ändert und der nächste Enforcement-Schritt (Flagging wie in #57102) ihn
ohnehin entwertet.

---
## 8. Empfohlene Reihenfolge

1. **E2** (Go-Basis-URL, 2 Requests) — entscheidet, ob ein Go-Thema überhaupt
   auf lebender API steht (G4). **E1** parallel dazu (429-Fixtures aus echten
   Läufen, 0 Zusatz-Requests).
2. Falsifikation E3 (eigener Testaccount, 3 Free-Requests) — präzisiert den
   R1-Doku-Satz zu OpenRouter-Zählern.
3. **R1** umsetzen (Doku + Remedy-Text) — S, sofortiger Nutzen für jeden
   Free-Nutzer, kein Risiko.
4. **R3** (Egress-UI + Doku) — macht Vorhandenes auffindbar; E4-Soak als Gate.
5. **R2** erst mit E1-Klassifikator + E2-Ergebnis bauen (opt-in, Default aus).
6. **R4/R5** nur Doku-Schärfung; `ops/model_rotator.py` bleibt Headless-Werkzeug.

Bewusst **nicht** gebaut (geprüft, §2/§3): VPN-/IP-Rotation, Multi-Account-/
Multi-Key-Vermehrung, Cloudflare-Worker-Relay zum Umgehen, MAC-/Header-Tricks.
Sollte ein Nutzer das heute per Hand tun, beschreibt honya es in keiner Anleitung
als Setup-Pfad; der Egress-Pool bleibt neutrale Proxy-Infrastruktur mit
Health-Semantik (R3), kein Quota-Feature.

## 9. Quellen (Primärquellen, Abruf 2026-12-12)

- OpenCode Console/Modelle (Zen-Nachfolger, PAYG, „Free-tier chat models require
  OpenCode“, Free-Modelle „limited time“): https://opencode.ai/docs/console/models
- OpenCode Go (Pläne $10/$40/$20, 20 %/50 %-Fenster, gemeinsamer Topf, „Use balance“,
  Abuse-Monitoring): https://opencode.ai/docs/console/go
  (Kurz-URL https://opencode.ai/docs/go leitet dorthin)
- OpenCode Terms of Use (Nr. 4 Multi-Account-Umgehung, Nr. 14 Weitergabe,
  Usage Limits, Kündigung/Credit-Verfall): https://opencode.ai/legal/terms-of-service
- OpenCode Issue #59257 (Free-Limit hinter Firmen-IP, Service-seitig gezählt):
  https://github.com/anomalyco/opencode/issues/59257
- OpenCode Issue #57102 („abusive traffic from this IP“, VPN-Flagging, Maintainer):
  https://github.com/anomalyco/opencode/issues/57102
- OpenCode PR #55120 (Legacy-Zen-Header ignoriert, `x-real-ip`/`CF-Connecting-IP`
  nicht spoofbar): https://github.com/anomalyco/opencode/pull/55120
- OpenCode Issue #63931 (MAC-Vorwurf, ohne Belege geschlossen — nur als
  *ungeklärter* Vorwurf geführt): https://github.com/anomalyco/opencode/issues/63931
- Socket, „OpenCode User Hit with Hostile Backlash After Reporting Free AI Loophole“
  (2026-10-29; Historie #34344/IP-Bypass, Fix-Status unklar):
  https://socket.dev/blog/opencode-free-usage-bypass
- OpenRouter Limits (Free 20/min, 50 vs. 1000/Tag ab $10, „additional accounts or
  API keys will not affect your rate limits“, `free_model_daily_requests`,
  Upstream-Fallback, Per-IP nur Key-Mgmt):
  https://openrouter.ai/docs/api-reference/limits
- Cloudflare Workers AI Pricing (10.000 Neuronen/Tag frei, $0,011/1k, Modellpreise):
  https://developers.cloudflare.com/workers-ai/platform/pricing/
- Cloudflare Workers AI Limits (300/min TextGen; Paid-Modelle 20/min pro
  Account/Modell, 50/min mit Prepaid-AI-Gateway):
  https://developers.cloudflare.com/workers-ai/platform/limits/
- Cloudflare Self-Serve Subscription Agreement (§2.2.1 c/e/j, §8 Suspension):
  https://www.cloudflare.com/terms
- Google Gemini Rate Limits („per project, not per API key“, Tiers):
  https://ai.google.dev/gemini-api/docs/rate-limits
- Google Gemini Billing (Tiers am Billing Account, $5 Prepay → Tier 1):
  https://ai.google.dev/gemini-api/docs/billing
- LiteLLM Router/Load-Balancing + Fallbacks (nur Vertreter für R5):
  https://docs.litellm.ai/docs/proxy/load_balancing ,
  https://docs.litellm.ai/docs/proxy/reliability
- Repo-intern: `src/llm/egress/{config,pool,health}.rs`,
  `src/llm/client/{client_set,rate_limit,rate_source,wire_flags}.rs`,
  `src/model/config.rs`, `src/app/flows/settings_defs.rs`, `ops/model_rotator.py`,
  `ops/README.md` (alle gegen `main` @ 32a764f gelesen);
  Bestandsschutz: `ai-guide/research/{llm,ideas-llm,ideas-pipeline}.md`.

## Unverifiziert / Annahmen

- **Tokenrouter-Limits:** keine Primärquelle gefunden (§1.6) — R2-Kette sollte
  Tokenrouter erst nach E1-Evidenz einbeziehen.
- **Go-Legacy-Basis-URL** `opencode.ai/zen/go/v1` vs. aktuelle
  `/inference/go`-Doku: Kompatibilität ohne Key-Probe unbekannt (E2, G4).
- **Go/CF-429-Klassifikation** in `rate_source.rs`: `[INFERENCE]` aus der
  Marker-Logik; echte, sanitisierte Bodies stehen aus (E1).
- **Console-PAYG ohne dokumentiertes Request-Cap:** nur als „nichts gefunden“
  vermerkt, nicht als „unbegrenzt“ behauptet (§1.1).
- **OpenRouter-Tageszähler modellübergreifend:** Doku-Lesart, E3 misst nach (§1.3).
- **Google-ToS-Umgehungsverbot:** Sekundärzitat (Developer-Forum), keine
  Primärstellen-Prüfung der Google-APIs-ToS in dieser Recherche.
- **„130 agents“/IP-Wechsel-Erfolge** aus #34344: nur über den Socket-Bericht
  (Thread gelöscht/archiviert) — als Historie, nicht als Wirksamkeitsbeweis geführt.
