import { For, Show, createEffect, createMemo, createSignal } from "solid-js";
import type { JSX } from "@solidjs/web";
import { api } from "../api";
import type { CharacterRow, GlossaryRow } from "../api";
import {
  Badge,
  BookIcon,
  Button,
  CellInput,
  CellTextArea,
  CheckLine,
  ChevronDownIcon,
  ChevronUpIcon,
  EmptyState,
  Field,
  Notice,
  PageHeader,
  PopoverPanel,
  ProgressBar,
  PlusIcon,
  RefreshIcon,
  SearchIcon,
  SegmentedControl,
  SelectInput,
  TextArea,
  TextInput,
  TrashIcon,
  UploadIcon,
} from "../components";
import { createQuery, createStaticQuery } from "../query";
import {
  CATEGORY_OPTIONS,
  GLOSSARY_POLICIES,
  REGISTERS,
  STYLE_LINE_CAP,
  blankCharacterRow,
  blankGlossaryRow,
  filterCharacters,
  filterGlossary,
  notesRows,
  styleRuleRows,
  normalizePolicy,
  parseImportLines,
  styleBudgetStatus,
  styleTemplatesFor,
} from "../lexiconModel";
import { volumeLabel } from "../projectModel";

type Section = "glossary" | "characters" | "style";
type Mode = "grid" | "raw";

const FILES: Record<Section, string> = {
  glossary: "GLOSSARY.md",
  characters: "CHARACTERS.md",
  style: "STYLE.md",
};

const SECTION_ITEMS = [
  { value: "glossary", label: "Glossary" },
  { value: "characters", label: "Characters" },
  { value: "style", label: "Style" },
];
const MODE_ITEMS = [
  { value: "grid", label: "Grid" },
  { value: "raw", label: "Raw Markdown" },
];

function errorText(err: unknown): string {
  return err instanceof Error ? err.message : String(err);
}

function thClass(): string {
  return "px-2 py-2 text-left text-[11px] font-semibold uppercase tracking-[0.07em] text-(--fg-secondary) whitespace-nowrap";
}
function tdClass(): string {
  return "px-2 py-2 align-top";
}

export function Lexicon(props: { projectId?: string }): JSX.Element {
  const [projects, projectsState] = createStaticQuery(() => api.projects());
  const [selectedId, setSelectedId] = createSignal<string>("");
  const [scope, setScope] = createSignal<string>("root");
  const [section, setSection] = createSignal<Section>("glossary");
  const [mode, setMode] = createSignal<Mode>("grid");

  // Selection follows the global shell context (`projectId` prop).
  createEffect(
    () => projects(),
    (list) => {
      if (!list || list.length === 0) return;
      if (props.projectId && list.some((p) => p.id === props.projectId)) {
        if (selectedId() !== props.projectId) {
          setSelectedId(props.projectId);
          setScope("root");
        }
      } else if (!selectedId() || !list.some((p) => p.id === selectedId())) {
        setSelectedId(list[0].id);
      }
    },
  );

  const [overview] = createQuery(
    () => selectedId(),
    (id) => (id ? api.overview(id) : Promise.reject(new Error("No project selected"))),
  );
  const volumes = createMemo(() => overview()?.volumes ?? []);
  const scopeVol = createMemo(() => (scope().startsWith("vol:") ? Number(scope().slice(4)) : undefined));

  const [lexicon, lexiconState] = createQuery(
    () => [selectedId(), scope(), section()] as const,
    ([id, sc, sec]) => {
      const vol = sc.startsWith("vol:") ? Number(sc.slice(4)) : undefined;
      return id
        ? api.lexicon(id, { vol, file: FILES[sec] })
        : Promise.reject(new Error("No project selected"));
    },
  );

  // ------------------------------------------------------------- drafts ---
  const [glossaryRows, setGlossaryRows] = createSignal<GlossaryRow[]>([]);
  const [deletedGlossary, setDeletedGlossary] = createSignal<string[]>([]);
  const [characterRows, setCharacterRows] = createSignal<CharacterRow[]>([]);
  const [deletedCharacters, setDeletedCharacters] = createSignal<string[]>([]);
  const [styleRules, setStyleRules] = createSignal<string[]>([]);
  const [rawBody, setRawBody] = createSignal("");
  const [baseline, setBaseline] = createSignal("");

  createEffect(
    () => lexicon(),
    (dto) => {
      if (!dto) return;
      setGlossaryRows((dto.glossary ?? []).map((r) => ({ ...r })));
      setDeletedGlossary([]);
      setCharacterRows((dto.characters ?? []).map((r) => ({ ...r })));
      setDeletedCharacters([]);
      setStyleRules([...(dto.style?.rules ?? [])]);
      setRawBody(dto.body);
      setBaseline(JSON.stringify([dto.glossary ?? [], dto.characters ?? [], dto.style?.rules ?? []]));
    },
  );

  const currentSnapshot = () =>
    JSON.stringify([
      glossaryRows().map((r) => ({ ...r })),
      characterRows().map((r) => ({ ...r })),
      styleRules(),
    ]);
  const dirty = createMemo(
    () =>
      currentSnapshot() !== baseline() ||
      deletedGlossary().length > 0 ||
      deletedCharacters().length > 0,
  );

  // -------------------------------------------------------------- filters ---
  const [gQuery, setGQuery] = createSignal("");
  const [gScope, setGScope] = createSignal<"all" | "protected">("all");
  const [gCategory, setGCategory] = createSignal("all");
  const [cQuery, setCQuery] = createSignal("");
  const [advanced, setAdvanced] = createSignal(false);

  const glossaryVisible = createMemo(() => {
    const keep = new Set(filterGlossary(glossaryRows(), { query: gQuery(), scope: gScope(), category: gCategory() }));
    return glossaryRows().map((row, index) => ({ row, index })).filter(({ row }) => keep.has(row));
  });
  const characterVisible = createMemo(() => {
    const keep = new Set(filterCharacters(characterRows(), cQuery()));
    return characterRows().map((row, index) => ({ row, index })).filter(({ row }) => keep.has(row));
  });
  const glossaryCategories = createMemo(() => [...new Set(glossaryRows().map((r) => r.category).filter(Boolean))]);

  // -------------------------------------------------------------- helpers ---
  const [notice, setNotice] = createSignal<{ message: string; ok: boolean } | undefined>(undefined);
  const [busy, setBusy] = createSignal(false);

  const updateGlossary = (index: number, patch: Partial<GlossaryRow>) =>
    setGlossaryRows((prev) => prev.map((r, i) => (i === index ? { ...r, ...patch } : r)));
  const deleteGlossary = (index: number) =>
    setGlossaryRows((prev) => {
      const row = prev[index];
      if (row?.key) setDeletedGlossary((d) => [...d, row.key]);
      return prev.filter((_, i) => i !== index);
    });
  const updateCharacter = (index: number, patch: Partial<CharacterRow>) =>
    setCharacterRows((prev) => prev.map((r, i) => (i === index ? { ...r, ...patch } : r)));
  const deleteCharacter = (index: number) =>
    setCharacterRows((prev) => {
      const row = prev[index];
      const key = row?.key || row?.id;
      if (key) setDeletedCharacters((d) => [...d, key]);
      return prev.filter((_, i) => i !== index);
    });

  const save = async () => {
    const id = selectedId();
    setBusy(true);
    setNotice(undefined);
    try {
      const sec = section();
      const base = { vol: scopeVol(), file: FILES[sec] };
      let res;
      if (mode() === "raw") {
        res = await api.putLexiconRaw(id, base, rawBody());
        setNotice({ message: res.message, ok: true });
      } else if (sec === "glossary") {
        res = await api.putLexicon(id, base, { glossary: glossaryRows(), deleted_keys: deletedGlossary() });
        setNotice({ message: res.message, ok: true });
      } else if (sec === "characters") {
        res = await api.putLexicon(id, base, { characters: characterRows(), deleted_keys: deletedCharacters() });
        setNotice({ message: res.message, ok: true });
      } else {
        res = await api.putLexicon(id, base, { style_rules: styleRules(), deleted_keys: [] });
        setNotice({ message: res.message, ok: true });
      }
      lexiconState.refetch();
    } catch (err) {
      setNotice({ message: errorText(err), ok: false });
    } finally {
      setBusy(false);
    }
  };

  // ------------------------------------------------------------- subforms ---
  const GlossaryAddForm = (props: { onAdd: (row: GlossaryRow) => void }): JSX.Element => {
    const [source, setSource] = createSignal("");
    const [target, setTarget] = createSignal("");
    const [category, setCategory] = createSignal("other");
    const [policy, setPolicy] = createSignal("preferred");
    const [prot, setProt] = createSignal(false);
    const [notes, setNotes] = createSignal("");
    const [error, setError] = createSignal<string | undefined>(undefined);
    return (
      <div class="flex flex-col gap-3">
        <Show when={error()}>
          {(msg) => <Notice message={msg()} tone="bad" />}
        </Show>
        <Field label="Source *">
          <TextInput value={source()} placeholder="Source term" invalid={source().trim() === "" && error() !== undefined} onInput={(e) => setSource(e.currentTarget.value)} />
        </Field>
        <Field label="Target">
          <TextInput value={target()} placeholder="Target term" onInput={(e) => setTarget(e.currentTarget.value)} />
        </Field>
        <div class="grid grid-cols-2 gap-3">
          <Field label="Category">
            <SelectInput value={category()} onChange={(e) => setCategory(e.currentTarget.value)}>
              <For each={CATEGORY_OPTIONS}>{(c) => <option value={c}>{c}</option>}</For>
            </SelectInput>
          </Field>
          <Field label="Policy">
            <SelectInput value={policy()} onChange={(e) => setPolicy(e.currentTarget.value)}>
              <For each={GLOSSARY_POLICIES}>{(p) => <option value={p}>{p}</option>}</For>
            </SelectInput>
          </Field>
        </div>
        <CheckLine label="Protected" checked={prot()} onChange={(e) => setProt(e.currentTarget.checked)} />
        <Field label="Notes">
          <TextArea rows={4} value={notes()} onInput={(e) => setNotes(e.currentTarget.value)} />
        </Field>
        <Button
          variant="primary"
          onClick={() => {
            if (!source().trim()) {
              setError("Source is required.");
              return;
            }
            setError(undefined);
            props.onAdd({
              ...blankGlossaryRow(),
              source: source().trim(),
              target: target().trim(),
              category: category(),
              policy: policy(),
              protected: prot(),
              notes: notes().trim(),
            });
            setSource("");
            setTarget("");
            setNotes("");
          }}
        >
          <PlusIcon size={15} /> Add term
        </Button>
      </div>
    );
  };

  const CharacterAddForm = (props: { onAdd: (row: CharacterRow) => void }): JSX.Element => {
    const [character, setCharacter] = createSignal("");
    const [target, setTarget] = createSignal("");
    const [aliases, setAliases] = createSignal("");
    const [register, setRegister] = createSignal("");
    const [notes, setNotes] = createSignal("");
    const [error, setError] = createSignal<string | undefined>(undefined);
    return (
      <div class="flex flex-col gap-3">
        <Show when={error()}>
          {(msg) => <Notice message={msg()} tone="bad" />}
        </Show>
        <Field label="Character *">
          <TextInput value={character()} placeholder="Character name" invalid={character().trim() === "" && error() !== undefined} onInput={(e) => setCharacter(e.currentTarget.value)} />
        </Field>
        <Field label="Target name">
          <TextInput value={target()} placeholder="Translated name" onInput={(e) => setTarget(e.currentTarget.value)} />
        </Field>
        <Field label="Aliases" hint="Comma-separated">
          <TextInput value={aliases()} onInput={(e) => setAliases(e.currentTarget.value)} />
        </Field>
        <Field label="Register">
          <SelectInput value={register()} onChange={(e) => setRegister(e.currentTarget.value)}>
            <option value="">—</option>
            <For each={REGISTERS.filter((r) => r !== "—")}>{(r) => <option value={r}>{r}</option>}</For>
          </SelectInput>
        </Field>
        <Field label="Notes">
          <TextArea rows={4} value={notes()} onInput={(e) => setNotes(e.currentTarget.value)} />
        </Field>
        <Button
          variant="primary"
          onClick={() => {
            if (!character().trim()) {
              setError("Character is required.");
              return;
            }
            setError(undefined);
            props.onAdd({
              ...blankCharacterRow(),
              character: character().trim(),
              target: target().trim(),
              aliases: aliases().trim(),
              register: register(),
              notes: notes().trim(),
            });
            setCharacter("");
            setTarget("");
            setAliases("");
            setNotes("");
          }}
        >
          <PlusIcon size={15} /> Add character
        </Button>
      </div>
    );
  };

  const PasteImport = (props: {
    kind: "glossary" | "characters";
    onAppend: (count: number) => void;
  }): JSX.Element => {
    const [text, setText] = createSignal("");
    return (
      <div class="flex flex-col gap-3">
        <p class="m-0 text-[12.5px] leading-[1.55] text-(--muted)">
          One entry per line: <span class="num">A | B | C</span> triples or full Markdown rows
          ({props.kind === "glossary" ? "Source | Target | Category | Notes" : "Character | Target | Notes"}).
        </p>
        <TextArea
          rows={6}
          class="num text-[12.5px]"
          placeholder={props.kind === "glossary" ? "剣 | sword | item | a blade" : "太郎 | Taro | brother"}
          value={text()}
          aria-label="Paste import text"
          onInput={(e) => setText(e.currentTarget.value)}
        />
        <Button
          variant="primary"
          disabled={!text().trim()}
          onClick={() => {
            const parsed = parseImportLines(text(), props.kind);
            if (props.kind === "glossary") {
              setGlossaryRows((prev) => [...prev, ...(parsed as GlossaryRow[])]);
            } else {
              setCharacterRows((prev) => [...prev, ...(parsed as CharacterRow[])]);
            }
            props.onAppend(parsed.length);
            setText("");
          }}
        >
          <UploadIcon size={15} /> Parse &amp; append
        </Button>
      </div>
    );
  };

  // --------------------------------------------------------------- style ----
  const [styleDraftText, setStyleDraftText] = createSignal("");
  const styleTotalLines = createMemo(
    () =>
      (lexicon()?.style?.fixed_lines.length ?? 0) +
      styleRules().reduce((sum, rule) => sum + rule.split("\n").length, 0),
  );
  const styleStatus = createMemo(() => styleBudgetStatus(styleTotalLines()));
  const moveRule = (index: number, dir: -1 | 1) =>
    setStyleRules((prev) => {
      const next = [...prev];
      const target = index + dir;
      if (target < 0 || target >= next.length) return prev;
      [next[index], next[target]] = [next[target], next[index]];
      return next;
    });

  return (
    <div>
      <PageHeader
        title="Lexicon"
        subtitle="Glossary, characters and style rules — edits merge into the on-disk stores on save."
        actions={
          <Button variant="secondary" size="sm" onClick={() => lexiconState.refetch()}>
            <RefreshIcon size={14} /> Refresh
          </Button>
        }
      />

      <Show
        when={(projects() ?? []).length > 0}
        fallback={
          <div class="mt-6">
            <Show when={!projectsState.loading()} fallback={<p class="text-[14px] text-(--muted)">Loading projects…</p>}>
              <EmptyState icon={<BookIcon size={28} />} title="No projects" detail="No projects found — import a book on the Overview page first." />
            </Show>
          </div>
        }
      >
        <div class="mt-5 flex flex-wrap items-end gap-3">
          <label class="flex w-full max-w-[200px] flex-col gap-1.5">
            <span class="text-[12px] font-medium text-(--fg-secondary)">Scope</span>
            <SelectInput class="w-full max-w-[200px]" value={scope()} onChange={(e) => setScope(e.currentTarget.value)} aria-label="Scope">
              <option value="root">Project root</option>
              <For each={volumes()}>{(v) => <option value={`vol:${v.number}`}>{volumeLabel(v)}</option>}</For>
            </SelectInput>
          </label>
          <SegmentedControl
            items={SECTION_ITEMS}
            value={section()}
            ariaLabel="Lexicon section"
            onChange={(v) => setSection(v as Section)}
          />
          <SegmentedControl
            items={MODE_ITEMS}
            value={mode()}
            ariaLabel="Edit mode"
            size="sm"
            onChange={(v) => setMode(v as Mode)}
          />
        </div>

        <Show when={lexicon()?.rel_path}>
          <p class="num m-0 mt-2.5 text-[12.5px] text-(--muted)">{lexicon()?.rel_path}</p>
        </Show>

        <Show when={notice()}>
          {(n) => (
            <div class="mt-4">
              <Notice message={n().message} tone={n().ok ? "ok" : "bad"} />
            </div>
          )}
        </Show>
        <Show when={lexiconState.error()}>
          {(msg) => (
            <div class="mt-4">
              <Notice
                message={`Could not load lexicon: ${msg()}`}
                tone="bad"
                action={
                  <Button variant="secondary" size="sm" onClick={() => lexiconState.refetch()}>
                    Retry
                  </Button>
                }
              />
            </div>
          )}
        </Show>

        <Show
          when={lexicon()}
          fallback={<p class="mt-6 text-[14px] text-(--muted)">Loading lexicon…</p>}
        >
          {(dto) => (
            <>
              <Show
                when={dto().exists}
                fallback={
                  <div class="mt-5">
                    <EmptyState
                      icon={<BookIcon size={28} />}
                      title={`${FILES[section()]} not found`}
                      detail={`No ${FILES[section()]} in this scope yet (${dto().rel_path}). It is created by the pipeline or an import.`}
                    />
                  </div>
                }
              >
                <Show when={mode() === "raw"}>
                  <section class="mt-5 rounded-(--radius-md) border border-(--border) bg-(--surface) px-5 py-4 shadow-(--shadow-sm)">
                    <h2 class="m-0 text-[15px] font-semibold text-(--fg)">Raw Markdown</h2>
                    <p class="m-0 mt-1 text-[12.5px] text-(--muted)">
                      Body edit only — the <span class="num">honya:data</span> block is preserved byte-identical.
                    </p>
                    <div class="mt-3">
                      <TextArea
                        rows={18}
                        class="num text-[12.5px] leading-[1.6]"
                        value={rawBody()}
                        aria-label="Raw markdown body"
                        onInput={(e) => setRawBody(e.currentTarget.value)}
                      />
                    </div>
                  </section>
                </Show>

                <Show when={mode() === "grid" && section() === "glossary"}>
                  <section class="mt-5 rounded-(--radius-md) border border-(--border) bg-(--surface) px-5 py-4 shadow-(--shadow-sm)">
                    <div class="flex flex-wrap items-center gap-3">
                      <div class="relative flex-1 min-w-[180px] max-w-[320px]">
                        <span class="absolute left-2.5 top-1/2 -translate-y-1/2 text-(--muted) pointer-events-none">
                          <SearchIcon size={15} />
                        </span>
                        <TextInput class="pl-9" placeholder="Search source, target, notes…" value={gQuery()} aria-label="Search glossary" onInput={(e) => setGQuery(e.currentTarget.value)} />
                      </div>
                      <SegmentedControl
                        items={[
                          { value: "all", label: "All" },
                          { value: "protected", label: "Protected only" },
                        ]}
                        value={gScope()}
                        ariaLabel="Glossary scope filter"
                        size="sm"
                        onChange={(v) => setGScope(v as "all" | "protected")}
                      />
                      <SelectInput class="w-[170px]" value={gCategory()} aria-label="Category filter" onChange={(e) => setGCategory(e.currentTarget.value)}>
                        <option value="all">All categories</option>
                        <For each={glossaryCategories()}>{(c) => <option value={c}>{c}</option>}</For>
                      </SelectInput>
                      <span class="num text-[12.5px] text-(--muted)">
                        Showing {glossaryVisible().length} of {glossaryRows().length}
                      </span>
                      <span class="ml-auto flex items-center gap-2">
                        <PopoverPanel label="Add term" icon={<PlusIcon size={14} />} widthClass="w-[min(400px,94vw)]">
                          <GlossaryAddForm
                            onAdd={(row) => {
                              setGlossaryRows((prev) => [...prev, row]);
                              setNotice({ message: `Added “${row.source}” — save to persist.`, ok: true });
                            }}
                          />
                        </PopoverPanel>
                        <PopoverPanel label="Paste import" variant="ghost" icon={<UploadIcon size={14} />} widthClass="w-[min(460px,94vw)]">
                          <PasteImport
                            kind="glossary"
                            onAppend={(count) => setNotice({ message: `Imported ${count} term${count === 1 ? "" : "s"} — save to persist.`, ok: true })}
                          />
                        </PopoverPanel>
                      </span>
                    </div>
                    <Show when={gQuery() || gScope() !== "all" || gCategory() !== "all"}>
                      <p class="m-0 mt-2 text-[12.5px] text-(--muted)">
                        Filtered view — hidden rows are kept locally and written back unchanged on save.
                      </p>
                    </Show>

                    <div class="lexicon-grid-wrap mt-3 overflow-x-auto rounded-(--radius-md) border border-(--border)">
                      <table class="lexicon-grid w-full table-fixed border-collapse min-w-[1020px]">
                        <colgroup>
                          <col class="w-[15%]" />
                          <col class="w-[15%]" />
                          <col class="w-[11%]" />
                          <col class="w-[10%]" />
                          <col class="w-[12%]" />
                          <col class="w-[27%]" />
                          <Show when={advanced()}>
                            <col class="w-[10%]" />
                            <col class="w-[11%]" />
                            <col class="w-[12%]" />
                            <col class="w-[9%]" />
                          </Show>
                          <col class="w-[44px]" />
                        </colgroup>
                        <thead>
                          <tr class="bg-(--surface-subtle)">
                            <th class={thClass()}>Source *</th>
                            <th class={thClass()}>Target *</th>
                            <th class={thClass()}>Category</th>
                            <th class={thClass()}>Protected</th>
                            <th class={thClass()}>Policy</th>
                            <th class={thClass()}>Notes</th>
                            <Show when={advanced()}>
                              <th class={thClass()}>Romaji</th>
                              <th class={thClass()}>DoNotTranslate</th>
                              <th class={thClass()}>Forbidden</th>
                              <th class={thClass()}>FirstCh</th>
                            </Show>
                            <th class={thClass()} aria-label="Row actions" />
                          </tr>
                        </thead>
                        <tbody>
                          <For
                            each={glossaryVisible()}
                            fallback={
                              <tr>
                                <td colspan={advanced() ? 11 : 7} class="px-3 py-8 text-center text-[13.5px] text-(--muted)">
                                  No terms match — add one above or clear the filters.
                                </td>
                              </tr>
                            }
                          >
                            {({ row, index }) => (
                              <tr class="border-b border-(--border) last:border-b-0 hover:bg-(--surface-subtle)">
                                <td class={tdClass()}>
                                  <CellInput value={row.source} invalid={!row.source.trim()} aria-label="Source" onInput={(e) => updateGlossary(index, { source: e.currentTarget.value })} />
                                </td>
                                <td class={tdClass()}>
                                  <CellInput value={row.target} aria-label="Target" onInput={(e) => updateGlossary(index, { target: e.currentTarget.value })} />
                                </td>
                                <td class={tdClass()}>
                                  <SelectInput value={row.category} aria-label="Category" class="h-8 text-[13px]" onChange={(e) => updateGlossary(index, { category: e.currentTarget.value })}>
                                    <For each={[...new Set([row.category, ...CATEGORY_OPTIONS].filter(Boolean))]}>
                                      {(c) => <option value={c}>{c}</option>}
                                    </For>
                                  </SelectInput>
                                </td>
                                <td class={tdClass()}>
                                  <CheckLine
                                    label="Protected"
                                    checked={row.protected}
                                    onChange={(e) => updateGlossary(index, { protected: e.currentTarget.checked })}
                                  />
                                </td>
                                <td class={tdClass()}>
                                  <SelectInput value={normalizePolicy(row.policy)} aria-label="Policy" class="h-8 text-[13px]" onChange={(e) => updateGlossary(index, { policy: e.currentTarget.value })}>
                                    <For each={GLOSSARY_POLICIES}>{(p) => <option value={p}>{p}</option>}</For>
                                  </SelectInput>
                                </td>
                                <td class={tdClass()}>
                                  <CellTextArea rows={notesRows(row.notes)} value={row.notes} aria-label="Notes" onInput={(e) => updateGlossary(index, { notes: e.currentTarget.value })} />
                                </td>
                                <Show when={advanced()}>
                                  <td class={tdClass()}>
                                    <CellInput value={row.romaji} aria-label="Romaji" onInput={(e) => updateGlossary(index, { romaji: e.currentTarget.value })} />
                                  </td>
                                  <td class={tdClass()}>
                                    <CheckLine
                                      label="DoNotTranslate"
                                      checked={row.do_not_translate}
                                      onChange={(e) => updateGlossary(index, { do_not_translate: e.currentTarget.checked })}
                                    />
                                  </td>
                                  <td class={tdClass()}>
                                    <CellInput value={row.forbidden} aria-label="Forbidden" onInput={(e) => updateGlossary(index, { forbidden: e.currentTarget.value })} />
                                  </td>
                                  <td class={tdClass()}>
                                    <CellInput value={row.first_ch} aria-label="First chapter" onInput={(e) => updateGlossary(index, { first_ch: e.currentTarget.value })} />
                                  </td>
                                </Show>
                                <td class={tdClass()}>
                                  <Button variant="ghost" size="sm" aria-label={`Delete term ${row.source || index}`} onClick={() => deleteGlossary(index)}>
                                    <TrashIcon size={14} />
                                  </Button>
                                </td>
                              </tr>
                            )}
                          </For>
                        </tbody>
                      </table>
                    </div>
                    <div class="mt-2.5">
                      <Button variant="ghost" size="sm" onClick={() => setAdvanced(!advanced())}>
                        {advanced() ? <ChevronUpIcon size={14} /> : <ChevronDownIcon size={14} />} Advanced columns
                      </Button>
                    </div>
                  </section>
                </Show>

                <Show when={mode() === "grid" && section() === "characters"}>
                  <section class="mt-5 rounded-(--radius-md) border border-(--border) bg-(--surface) px-5 py-4 shadow-(--shadow-sm)">
                    <div class="flex flex-wrap items-center gap-3">
                      <div class="relative flex-1 min-w-[180px] max-w-[320px]">
                        <span class="absolute left-2.5 top-1/2 -translate-y-1/2 text-(--muted) pointer-events-none">
                          <SearchIcon size={15} />
                        </span>
                        <TextInput class="pl-9" placeholder="Search character, target, aliases…" value={cQuery()} aria-label="Search characters" onInput={(e) => setCQuery(e.currentTarget.value)} />
                      </div>
                      <span class="num text-[12.5px] text-(--muted)">
                        Showing {characterVisible().length} of {characterRows().length}
                      </span>
                      <span class="ml-auto flex items-center gap-2">
                        <PopoverPanel label="Add character" icon={<PlusIcon size={14} />} widthClass="w-[min(400px,94vw)]">
                          <CharacterAddForm
                            onAdd={(row) => {
                              setCharacterRows((prev) => [...prev, row]);
                              setNotice({ message: `Added “${row.character}” — save to persist.`, ok: true });
                            }}
                          />
                        </PopoverPanel>
                        <PopoverPanel label="Paste import" variant="ghost" icon={<UploadIcon size={14} />} widthClass="w-[min(460px,94vw)]">
                          <PasteImport
                            kind="characters"
                            onAppend={(count) => setNotice({ message: `Imported ${count} character${count === 1 ? "" : "s"} — save to persist.`, ok: true })}
                          />
                        </PopoverPanel>
                      </span>
                    </div>

                    <div class="lexicon-grid-wrap mt-3 overflow-x-auto rounded-(--radius-md) border border-(--border)">
                      <table class="lexicon-grid w-full table-fixed border-collapse min-w-[920px]">
                        <colgroup>
                          <col class="w-[17%]" />
                          <col class="w-[17%]" />
                          <col class="w-[19%]" />
                          <col class="w-[11%]" />
                          <col class="w-[30%]" />
                          <col class="w-[44px]" />
                        </colgroup>
                        <thead>
                          <tr class="bg-(--surface-subtle)">
                            <th class={thClass()}>Character *</th>
                            <th class={thClass()}>Target name</th>
                            <th class={thClass()}>Aliases</th>
                            <th class={thClass()}>Register</th>
                            <th class={thClass()}>Notes</th>
                            <th class={thClass()} aria-label="Row actions" />
                          </tr>
                        </thead>
                        <tbody>
                          <For
                            each={characterVisible()}
                            fallback={
                              <tr>
                                <td colspan={6} class="px-3 py-8 text-center text-[13.5px] text-(--muted)">
                                  No characters match — add one above or clear the search.
                                </td>
                              </tr>
                            }
                          >
                            {({ row, index }) => (
                              <tr class="border-b border-(--border) last:border-b-0 hover:bg-(--surface-subtle)">
                                <td class={tdClass()}>
                                  <CellInput value={row.character} invalid={!row.character.trim()} aria-label="Character" onInput={(e) => updateCharacter(index, { character: e.currentTarget.value })} />
                                </td>
                                <td class={tdClass()}>
                                  <CellInput value={row.target} aria-label="Target name" onInput={(e) => updateCharacter(index, { target: e.currentTarget.value })} />
                                </td>
                                <td class={tdClass()}>
                                  <CellInput value={row.aliases} aria-label="Aliases" onInput={(e) => updateCharacter(index, { aliases: e.currentTarget.value })} />
                                </td>
                                <td class={tdClass()}>
                                  <Show
                                    when={!row.register || REGISTERS.includes(row.register)}
                                    fallback={
                                      <CellInput value={row.register} aria-label="Register (free text)" onInput={(e) => updateCharacter(index, { register: e.currentTarget.value })} />
                                    }
                                  >
                                    <SelectInput value={row.register} aria-label="Register" class="h-8 text-[13px]" onChange={(e) => updateCharacter(index, { register: e.currentTarget.value })}>
                                      <option value="">—</option>
                                      <For each={REGISTERS.filter((r) => r !== "—")}>
                                        {(r) => <option value={r}>{r}</option>}
                                      </For>
                                    </SelectInput>
                                  </Show>
                                </td>
                                <td class={tdClass()}>
                                  <CellTextArea rows={notesRows(row.notes)} value={row.notes} aria-label="Notes" onInput={(e) => updateCharacter(index, { notes: e.currentTarget.value })} />
                                </td>
                                <td class={tdClass()}>
                                  <Button variant="ghost" size="sm" aria-label={`Delete character ${row.character || index}`} onClick={() => deleteCharacter(index)}>
                                    <TrashIcon size={14} />
                                  </Button>
                                </td>
                              </tr>
                            )}
                          </For>
                        </tbody>
                      </table>
                    </div>
                  </section>
                </Show>

                <Show when={mode() === "grid" && section() === "style"}>
                  <section class="mt-5 rounded-(--radius-md) border border-(--border) bg-(--surface) px-5 py-4 shadow-(--shadow-sm)">
                    <div class="flex flex-wrap items-center justify-between gap-3">
                      <h2 class="m-0 text-[15px] font-semibold text-(--fg)">Style rules</h2>
                      <Badge variant={styleStatus() === "ok" ? "ok" : styleStatus() === "warn" ? "warn" : "bad"}>
                        {styleTotalLines()} / {STYLE_LINE_CAP} lines used
                      </Badge>
                    </div>
                    <div class="mt-3 max-w-[520px]">
                      <ProgressBar fraction={styleTotalLines() / STYLE_LINE_CAP} />
                    </div>
                    <p class="m-0 mt-2 text-[12.5px] text-(--muted)">
                      Rules enter the model prompt — stay within the {STYLE_LINE_CAP}-line budget. Fixed header lines
                      are preserved on save.
                    </p>

                    <div class="mt-4 flex flex-col gap-2.5">
                      <For
                        each={styleRules()}
                        fallback={<p class="m-0 text-[13.5px] text-(--muted)">No style rules yet — add the first one below.</p>}
                      >
                        {(rule, index) => (
                          <div class="rounded-(--radius-md) border border-(--border) bg-(--surface-subtle) px-3.5 py-3">
                            <TextArea
                              rows={styleRuleRows(rule)}
                              value={rule}
                              aria-label={`Style rule ${index() + 1}`}
                              onInput={(e) =>
                                setStyleRules((prev) => prev.map((r, i) => (i === index() ? e.currentTarget.value : r)))
                              }
                            />
                            <div class="mt-2 flex items-center gap-1.5">
                              <Button variant="ghost" size="sm" disabled={index() === 0} onClick={() => moveRule(index(), -1)} aria-label="Move rule up">
                                <ChevronUpIcon size={14} /> Up
                              </Button>
                              <Button
                                variant="ghost"
                                size="sm"
                                disabled={index() === styleRules().length - 1}
                                onClick={() => moveRule(index(), 1)}
                                aria-label="Move rule down"
                              >
                                <ChevronDownIcon size={14} /> Down
                              </Button>
                              <Button
                                variant="ghost"
                                size="sm"
                                onClick={() => setStyleRules((prev) => prev.filter((_, i) => i !== index()))}
                                aria-label="Delete rule"
                              >
                                <TrashIcon size={14} /> Delete
                              </Button>
                            </div>
                          </div>
                        )}
                      </For>
                    </div>

                    <div class="mt-4 rounded-(--radius-md) border border-dashed border-(--border-strong) px-4 py-3.5">
                      <h3 class="m-0 text-[13.5px] font-semibold text-(--fg)">Add rule</h3>
                      <div class="mt-2.5 flex flex-col gap-2.5">
                        <TextArea
                          rows={5}
                          placeholder="- Rule text…"
                          value={styleDraftText()}
                          aria-label="New style rule"
                          onInput={(e) => setStyleDraftText(e.currentTarget.value)}
                        />
                        <div class="flex flex-wrap items-center gap-2">
                          <SelectInput
                            class="w-[240px]"
                            aria-label="Style template"
                            value=""
                            onChange={(e) => {
                              const tpl = styleTemplatesFor(dto().target_language)[e.currentTarget.value];
                              if (tpl) setStyleDraftText(tpl);
                            }}
                          >
                            <option value="" disabled>
                              Insert template…
                            </option>
                            <For each={Object.keys(styleTemplatesFor(dto().target_language))}>
                              {(label) => <option value={label}>{label}</option>}
                            </For>
                          </SelectInput>
                          <Button
                            variant="secondary"
                            disabled={!styleDraftText().trim()}
                            onClick={() => {
                              setStyleRules((prev) => [...prev, styleDraftText().trim()]);
                              setStyleDraftText("");
                            }}
                          >
                            <PlusIcon size={14} /> Add rule
                          </Button>
                        </div>
                      </div>
                    </div>

                    <Show when={(dto().style?.fixed_lines ?? []).length > 0}>
                      <details class="mt-4">
                        <summary class="cursor-pointer text-[13px] font-medium text-(--fg-secondary) list-none">
                          Fixed header lines (preserved)
                        </summary>
                        <pre class="num m-0 mt-2 rounded-(--radius-sm) border border-(--border) bg-(--surface-subtle) px-3.5 py-3 text-[12px] leading-[1.6] whitespace-pre-wrap text-(--fg-secondary)">
                          {(dto().style?.fixed_lines ?? []).join("\n")}
                        </pre>
                      </details>
                    </Show>
                  </section>
                </Show>
              </Show>
            </>
          )}
        </Show>

        {/* Save bar: static under the tables (Scheibe 3) — a sticky
            bottom bar in document flow always covers the viewport
            strip behind it (it hid the first glossary row); static
            guarantees no row is ever covered at any scroll position. */}
        <Show when={lexicon()?.exists}>
          <div class="mt-5 flex flex-wrap items-center gap-3 rounded-(--radius-md) border border-(--border) bg-(--surface) px-4 py-3 shadow-(--shadow-sm)">
            <span class="text-[13px] text-(--muted)">
              {mode() === "raw"
                ? "Raw body edit — data block preserved."
                : dirty()
                  ? "Unsaved changes (blank rows are dropped on save)."
                  : "All changes saved."}
            </span>
            <Badge variant={dirty() ? "warn" : "ok"}>{dirty() ? "Unsaved" : "Metadata synced"}</Badge>
            <span class="ml-auto">
              <Button variant="primary" disabled={busy()} onClick={() => void save()}>
                {section() === "style" && mode() === "grid" ? "Save style" : "Save"}
              </Button>
            </span>
          </div>
        </Show>
      </Show>
    </div>
  );
}
