<div align="center">

# {{project-name}}

**{{tagline}}**

![](https://img.shields.io/github/last-commit/{{owner}}/{{repo}}?style=flat-square&color=16242d&labelColor=070e15)
![](https://img.shields.io/badge/license-{{license-badge}}-{{license-color}}?style=flat-square&logo=apache&logoColor=ffffff&labelColor=070e15)
![](https://img.shields.io/github/v/release/{{owner}}/{{repo}}?style=flat-square&color=6A8258&labelColor=070e15)

</div>

---

## Quick start

<!-- 1 premise sentence (what the install gives you), then the minimal
copy-pasteable block so the reader runs something in 30 seconds. -->
{{One sentence premise: installs the `{{binary}}` binary plus the `{{launcher}}` launcher, checksum-verified.}}

```bash
curl -fsSL https://raw.githubusercontent.com/{{owner}}/{{repo}}/main/install.sh | sh
```

```powershell
irm https://raw.githubusercontent.com/{{owner}}/{{repo}}/main/install.ps1 | iex
```

<!-- Only genuine exceptions to the block above. Delete if none. -->
From a checkout, in the directory that holds your {{books / data / projects}}:

```bash
./{{launcher}}            # {{what the bare launcher does}}
{{launcher}} {{command}}  # {{second most common command}}
```

---

## {{project-name}} stack

<!-- 2-column overview: aspect → choice. 5–10 rows. Link upstream projects. -->
| Layer | Software |
|---|---|
| Language | {{e.g. Rust 2024 core}} |
| Interface | {{e.g. Ratatui TUI}} |
| LLM | {{e.g. OpenAI-compatible: OpenRouter, Tokenrouter}} |
| Import | {{e.g. EPUB (+ Markdown chapters)}} |
| Export | {{e.g. Markdown, EPUB3}} |
| Ops | {{e.g. `ops/` helpers + systemd units}} |
| Upstream | [{{upstream}}]({{upstream-url}}) |

---

## {{Area-1}}

<!-- Group content into ≤3 collapsible blocks. Bullets: `path/` — one line. -->

<details>
<summary><b>{{Group name}}</b></summary>

- `{{path}}/` — {{what it is / does}}

</details>

<details>
<summary><b>{{Group name}}</b></summary>

- `{{path}}/` — {{what it is / does}}

</details>

---

## {{Area-2}}

<details>
<summary><b>{{Group name}}</b></summary>

- `{{path}}/` — {{what it is / does}}

</details>

---

## Configuration

<details>
<summary><b>{{Config group, e.g. Providers & keys}}</b></summary>

- `{{config path}}` — {{what lives there, one line}}

</details>

<details>
<summary><b>{{Second config group, e.g. Model slots}}</b></summary>

- `{{source file}}` — {{what it declares, one line}}

</details>

Full reference (every key + default): [{{config-doc}}]({{config-doc-url}}).

---

## Documentation

Start at [{{docs}}]({{docs-url}}): {{page list, one line}}.

{{Optional second line: offline manual builder, e.g. mdBook. Delete if none.}}

---

## License

{{License}} ([LICENSE](LICENSE)){{. Fork of [{{upstream}}]({{upstream-url}}) — {{what originates upstream; what is this repo's own work}}. Delete the fork sentence if not a fork.}}

---

<!-- Optional: keep only with 3+ visuals, else delete the whole section. -->
## Gallery

<details>
<summary><b>Gallery</b> ({{N}} images, click for full size)</summary>

<a href="{{assets/full-1.png}}"><img src="{{assets/thumb-1.webp}}" width="220" alt="{{name}}"></a>
<a href="{{assets/full-2.png}}"><img src="{{assets/thumb-2.webp}}" width="220" alt="{{name}}"></a>

</details>
