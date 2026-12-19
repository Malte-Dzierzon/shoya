import { For, Show, createEffect, createMemo, createSignal } from "solid-js";
import type { JSX } from "@solidjs/web";
import { api } from "../api";
import type { DoctorView, KeyView, PipelineView, RoleView } from "../api";
import {
  Badge,
  Button,
  CheckLine,
  Field,
  GearIcon,
  MaterialIcon,
  Notice,
  PageHeader,
  RefreshIcon,
  SelectInput,
  Tabs,
  TextInput,
} from "../components";
import { createStaticQuery } from "../query";
import {
  CUSTOM_SENTINEL,
  EFFORTS,
  LANGUAGES,
  ORCH_MODES,
  PIPELINE_FIELDS,
  REVIEW_GATES,
  REVIEW_MODES,
  SERVICE_TIERS,
  buildModelOptions,
  formatModelOption,
  keyStatusLabel,
  normalizeProvider,
  providerOptions,
  resolveModelPick,
  storedLanguage,
  validatePipeline,
  withCurrent,
} from "../settingsModel";
import type { PipelineFieldSpec } from "../settingsModel";

function errorText(err: unknown): string {
  return err instanceof Error ? err.message : String(err);
}

interface AgentDraft {
  provider: string;
  modelPick: string;
  customId: string;
  effort: string;
}

const SETTINGS_TABS = [
  { value: "agents", label: "Agents & Models" },
  { value: "keys", label: "Providers & Keys" },
  { value: "pipeline", label: "Pipeline & Retries" },
  { value: "general", label: "Export & General" },
];

export function Settings(): JSX.Element {
  const [settings, settingsState] = createStaticQuery(() => api.settings());
  const [catalog, catalogState] = createStaticQuery(() => api.catalog());
  const [tab, setTab] = createSignal("agents");
  const [notice, setNotice] = createSignal<{ message: string; ok: boolean } | undefined>(undefined);
  const [busy, setBusy] = createSignal(false);

  // ------------------------------------------------------------- drafts ---
  const [agentDrafts, setAgentDrafts] = createSignal<Record<string, AgentDraft>>({});
  const [pipelineDraft, setPipelineDraft] = createSignal<PipelineView | undefined>(undefined);
  const [bilingual, setBilingual] = createSignal(false);
  const [language, setLanguage] = createSignal("german");
  const [tier, setTier] = createSignal("off");

  createEffect(
    () => settings(),
    (dto) => {
      if (!dto) return;
      const drafts: Record<string, AgentDraft> = {};
      for (const role of dto.agents) {
        const provider = normalizeProvider(role.provider || "opencode-go");
        const catalogIds = (catalog()?.find((c) => c.slug === provider)?.models ?? []).map((m) => m.id);
        const options = buildModelOptions({ role: role.role, provider, roles: dto.agents, catalogIds });
        const known = options.filter((o) => o !== CUSTOM_SENTINEL);
        const pick = known.includes(role.model) ? role.model : (options[0] ?? CUSTOM_SENTINEL);
        drafts[role.role] = {
          provider,
          modelPick: pick,
          customId: known.includes(role.model) ? "" : role.model,
          effort: EFFORTS.includes(role.effort) ? role.effort : "off",
        };
      }
      setAgentDrafts(drafts);
      setPipelineDraft({ ...dto.pipeline });
      setBilingual(dto.bilingual_epub);
      setLanguage(storedLanguage(dto.preferred_language));
      setTier(SERVICE_TIERS.includes(dto.service_tier) ? dto.service_tier : "off");
    },
  );

  const roles = createMemo(() => settings()?.agents ?? []);
  const catalogBySlug = createMemo(() => {
    const map = new Map<string, { models: { id: string; context?: number }[] }>();
    for (const entry of catalog() ?? []) map.set(entry.slug, entry);
    return map;
  });

  const modelOptionsFor = (role: RoleView, provider: string) =>
    buildModelOptions({
      role: role.role,
      provider,
      roles: roles(),
      catalogIds: (catalogBySlug().get(provider)?.models ?? []).map((m) => m.id),
    });
  const contextsFor = (provider: string): Record<string, number> => {
    const out: Record<string, number> = {};
    for (const m of catalogBySlug().get(provider)?.models ?? []) {
      if (m.context !== undefined) out[m.id] = m.context;
    }
    return out;
  };

  const setDraft = (role: string, patch: Partial<AgentDraft>) =>
    setAgentDrafts((prev) => ({ ...prev, [role]: { ...prev[role], ...patch } }));

  const saveAgents = async () => {
    const payload = roles().map((role) => {
      const draft = agentDrafts()[role.role];
      return {
        role: role.role,
        provider: draft?.provider ?? normalizeProvider(role.provider),
        model: resolveModelPick(draft?.modelPick ?? role.model, draft?.customId ?? ""),
        effort: draft?.effort ?? role.effort,
      };
    });
    setBusy(true);
    setNotice(undefined);
    try {
      const res = await api.putAgents(payload);
      setNotice({ message: res.message, ok: true });
      settingsState.refetch();
    } catch (err) {
      setNotice({ message: errorText(err), ok: false });
    } finally {
      setBusy(false);
    }
  };

  const saveKey = async (field: string, value: string) => {
    setBusy(true);
    setNotice(undefined);
    try {
      const res = await api.putKey(field, value);
      setNotice({ message: res.message, ok: true });
      settingsState.refetch();
    } catch (err) {
      setNotice({ message: errorText(err), ok: false });
    } finally {
      setBusy(false);
    }
  };

  const clearKey = async (field: string) => {
    setBusy(true);
    setNotice(undefined);
    try {
      const res = await api.clearKey(field);
      setNotice({ message: res.message, ok: true });
      settingsState.refetch();
    } catch (err) {
      setNotice({ message: errorText(err), ok: false });
    } finally {
      setBusy(false);
    }
  };

  const saveTier = async () => {
    setBusy(true);
    setNotice(undefined);
    try {
      const res = await api.putServiceTier(tier());
      setNotice({ message: res.message, ok: true });
      settingsState.refetch();
    } catch (err) {
      setNotice({ message: errorText(err), ok: false });
    } finally {
      setBusy(false);
    }
  };

  const savePipeline = async () => {
    const draft = pipelineDraft();
    if (!draft) return;
    const errors = validatePipeline(draft);
    if (errors.length > 0) {
      setNotice({ message: `Pipeline not saved: ${errors.join("; ")}`, ok: false });
      return;
    }
    setBusy(true);
    setNotice(undefined);
    try {
      const res = await api.putPipeline(draft);
      setNotice({ message: res.message, ok: true });
      settingsState.refetch();
    } catch (err) {
      setNotice({ message: errorText(err), ok: false });
    } finally {
      setBusy(false);
    }
  };

  const saveGeneral = async () => {
    setBusy(true);
    setNotice(undefined);
    try {
      const res = await api.putGeneral({ bilingual_epub: bilingual(), preferred_language: language() });
      setNotice({ message: res.message, ok: true });
      settingsState.refetch();
    } catch (err) {
      setNotice({ message: errorText(err), ok: false });
    } finally {
      setBusy(false);
    }
  };

  // ---------------------------------------------------------- doctor -------
  const [doctor, setDoctor] = createSignal<DoctorView | undefined>(undefined);
  const [doctorBusy, setDoctorBusy] = createSignal(false);
  const runDoctor = () => {
    setDoctorBusy(true);
    setDoctor(undefined);
    api
      .doctor()
      .then((res) => setDoctor(res))
      .catch((err: unknown) => setNotice({ message: `Doctor failed: ${errorText(err)}`, ok: false }))
      .finally(() => setDoctorBusy(false));
  };

  // -------------------------------------------------------- redacted -------
  const [redacted, setRedacted] = createSignal<string | undefined>(undefined);
  const loadRedacted = () => {
    if (redacted() !== undefined) return;
    api
      .redacted()
      .then((res) => setRedacted(JSON.stringify(res, null, 2)))
      .catch((err: unknown) => setRedacted(`(could not load: ${errorText(err)})`));
  };

  // ------------------------------------------------------------ parts ------
  const numberField = (spec: PipelineFieldSpec): JSX.Element => {
    const draft = pipelineDraft();
    if (!draft) return <span />;
    const [text, setText] = createSignal(String(draft[spec.key]));
    return (
      <Field label={spec.label} hint={`\`${spec.key}\` · ${spec.min}–${spec.max}`}>
        <TextInput
          type="number"
          inputmode="numeric"
          min={spec.min}
          max={spec.max}
          step={spec.step}
          value={text()}
          aria-label={spec.label}
          onInput={(e) => {
            setText(e.currentTarget.value);
            const parsed = Number.parseInt(e.currentTarget.value, 10);
            setPipelineDraft((prev) => (prev ? { ...prev, [spec.key]: parsed } : prev));
          }}
        />
      </Field>
    );
  };

  const keyRow = (key: KeyView): JSX.Element => {
    const [value, setValue] = createSignal("");
    const [confirmClear, setConfirmClear] = createSignal(false);
    const status = keyStatusLabel(key);
    return (
      <div class="flex flex-col gap-2.5 rounded-(--radius-md) border border-(--border) bg-(--surface) px-4 py-3.5">
        <div class="flex flex-wrap items-center gap-2.5">
          <span class="text-[14.5px] font-medium text-(--fg)">{key.label}</span>
          <span class="num text-[12px] text-(--muted)">{key.field}</span>
          <Badge variant={status === "stored" ? "ok" : status === "env override" ? "warn" : "neutral"} class="ml-auto">
            {status}
          </Badge>
        </div>
        <div class="flex flex-wrap items-center gap-2">
          <TextInput
            type="password"
            class="flex-1 min-w-[220px]"
            placeholder="Leave empty to keep the stored key"
            value={value()}
            aria-label={`New value for ${key.label}`}
            autocomplete="off"
            onInput={(e) => setValue(e.currentTarget.value)}
          />
          <Button variant="secondary" disabled={busy()} onClick={() => void saveKey(key.field, value())}>
            Save key
          </Button>
        </div>
        <div class="flex flex-wrap items-center gap-3">
          <CheckLine
            label="Confirm clear"
            checked={confirmClear()}
            onChange={(e) => setConfirmClear(e.currentTarget.checked)}
          />
          <Button
            variant="danger"
            size="sm"
            disabled={!confirmClear() || busy() || status === "not configured"}
            onClick={() => void clearKey(key.field)}
          >
            Clear key
          </Button>
        </div>
      </div>
    );
  };

  return (
    <div>
      <PageHeader
        title="Settings"
        subtitle="Agents, providers, pipeline and general defaults — saved to the shoya config (0600, atomic)."
        actions={
          <Button
            variant="secondary"
            size="sm"
            onClick={() => {
              settingsState.refetch();
              catalogState.refetch();
            }}
          >
            <RefreshIcon size={14} /> Refresh
          </Button>
        }
      />

      <Show when={notice()}>
        {(n) => (
          <div class="mt-5">
            <Notice message={n().message} tone={n().ok ? "ok" : "bad"} />
          </div>
        )}
      </Show>
      <Show when={settingsState.error()}>
        {(msg) => (
          <div class="mt-5">
            <Notice
              message={`Could not load settings: ${msg()}`}
              tone="bad"
              action={
                <Button variant="secondary" size="sm" onClick={() => settingsState.refetch()}>
                  Retry
                </Button>
              }
            />
          </div>
        )}
      </Show>

      <Show
        when={settings()}
        fallback={<p class="mt-6 text-[14px] text-(--muted)">{settingsState.loading() ? "Loading settings…" : ""}</p>}
      >
        {(dto) => (
          <>
            <div class="mt-5">
              <Tabs items={SETTINGS_TABS} value={tab()} onChange={setTab} ariaLabel="Settings sections" />
            </div>

            <Show when={tab() === "agents"}>
              <div class="mt-5 flex flex-col gap-4">
                <section class="rounded-(--radius-md) border border-(--border) bg-(--surface) px-5 py-4 shadow-(--shadow-sm)">
                  <div class="flex flex-wrap items-center justify-between gap-2">
                    <h2 class="m-0 text-[15px] font-semibold text-(--fg)">Model catalog (backend cache)</h2>
                    <Button variant="ghost" size="sm" onClick={() => catalogState.refetch()}>
                      <RefreshIcon size={13} /> Refresh catalog
                    </Button>
                  </div>
                  <Show
                    when={(settings()?.catalog ?? []).length > 0}
                    fallback={<p class="m-0 mt-2 text-[13.5px] text-(--muted)">No catalog cache read yet.</p>}
                  >
                    <div class="mt-2.5 flex flex-col gap-1.5">
                      <For each={settings()?.catalog ?? []}>
                        {(entry) => (
                          <div class="flex flex-wrap items-center gap-2 text-[13px]">
                            <span class="num font-medium text-(--fg-secondary)">{entry.slug}</span>
                            <span class="num text-(--muted)">
                              {entry.count !== null ? `${entry.count} models` : "no cache"}
                            </span>
                            <Badge variant={entry.fresh ? "ok" : "neutral"}>{entry.fresh ? "fresh" : "stale / none"}</Badge>
                            <span class="num text-(--muted)">{entry.age_secs}s old</span>
                          </div>
                        )}
                      </For>
                    </div>
                  </Show>
                </section>

                <p class="m-0 text-[13.5px] text-(--muted)">
                  Provider, model id and reasoning effort per agent role. <span class="num">repair</span> falls
                  back to <span class="num">reviewer</span> when its model id is empty.
                </p>

                <section class="rounded-(--radius-md) border border-(--border) bg-(--surface) px-5 py-4 shadow-(--shadow-sm)">
                  <h2 class="m-0 text-[15px] font-semibold text-(--fg)">Agent roles</h2>
                  <div class="mt-2 flex flex-col">
                    <For each={roles()}>
                      {(role) => {
                        const draft = () => agentDrafts()[role.role];
                        return (
                          <div class="border-b border-(--border) py-4 last:border-b-0">
                            <div class="flex items-center gap-2.5">
                              <h3 class="m-0 text-[14.5px] font-semibold text-(--fg)">{role.role}</h3>
                              <Show when={role.role === "repair"}>
                                <Badge variant="neutral">auto = reviewer</Badge>
                              </Show>
                            </div>
                            <div class="mt-3 grid gap-3 md:grid-cols-[1fr_1.4fr_140px]">
                              <Field label="Provider">
                                <SelectInput
                                  value={draft()?.provider ?? "opencode-go"}
                                  aria-label={`Provider for ${role.role}`}
                                  onChange={(e) => {
                                    const provider = e.currentTarget.value;
                                    const options = modelOptionsFor(role, provider);
                                    const known = options.filter((o) => o !== CUSTOM_SENTINEL);
                                    setDraft(role.role, {
                                      provider,
                                      modelPick: known.includes(role.model) ? role.model : (options[0] ?? CUSTOM_SENTINEL),
                                      customId: known.includes(role.model) ? "" : role.model,
                                    });
                                  }}
                                >
                                  <For each={providerOptions(draft()?.provider ?? role.provider)}>
                                    {(slug) => <option value={slug}>{slug}</option>}
                                  </For>
                                </SelectInput>
                              </Field>
                              <div class="flex flex-col gap-2.5">
                                <Field label="Model" hint="Fallback chain first, then backend catalog.">
                                  <SelectInput
                                    value={draft()?.modelPick ?? CUSTOM_SENTINEL}
                                    aria-label={`Model for ${role.role}`}
                                    onChange={(e) => setDraft(role.role, { modelPick: e.currentTarget.value })}
                                  >
                                    <For each={modelOptionsFor(role, draft()?.provider ?? normalizeProvider(role.provider))}>
                                      {(option) => (
                                        <option value={option}>
                                          {formatModelOption(option, contextsFor(draft()?.provider ?? normalizeProvider(role.provider)), role.role)}
                                        </option>
                                      )}
                                    </For>
                                  </SelectInput>
                                </Field>
                                <Show when={draft()?.modelPick === CUSTOM_SENTINEL}>
                                  <Field label="Custom model id">
                                    <TextInput
                                      class="num"
                                      placeholder="model/id"
                                      value={draft()?.customId ?? ""}
                                      aria-label={`Custom model id for ${role.role}`}
                                      onInput={(e) => setDraft(role.role, { customId: e.currentTarget.value })}
                                    />
                                  </Field>
                                </Show>
                              </div>
                              <Field label="Effort">
                                <SelectInput
                                  value={draft()?.effort ?? "off"}
                                  aria-label={`Effort for ${role.role}`}
                                  onChange={(e) => setDraft(role.role, { effort: e.currentTarget.value })}
                                >
                                  <For each={EFFORTS}>{(effort) => <option value={effort}>{effort}</option>}</For>
                                </SelectInput>
                              </Field>
                            </div>
                          </div>
                        );
                      }}
                    </For>
                  </div>
                  <div class="mt-4 flex justify-end">
                    <Button variant="primary" disabled={busy()} onClick={() => void saveAgents()}>
                      Save agents
                    </Button>
                  </div>
                </section>
              </div>
            </Show>

            <Show when={tab() === "keys"}>
              <div class="mt-5 flex flex-col gap-4">
                <p class="m-0 max-w-[720px] text-[13.5px] leading-[1.55] text-(--muted)">
                  Only status is shown — secret values never appear on screen. An empty password field keeps the
                  stored key untouched; tick the clear checkbox to delete one.
                </p>
                <div class="flex flex-col gap-2.5">
                  <For each={settings()?.keys ?? []}>{(key) => keyRow(key)}</For>
                </div>
                <section class="rounded-(--radius-md) border border-(--border) bg-(--surface) px-5 py-4 shadow-(--shadow-sm)">
                  <h2 class="m-0 text-[15px] font-semibold text-(--fg)">OpenRouter service tier</h2>
                  <div class="mt-3 flex flex-wrap items-end gap-3">
                    <Field label="Service tier">
                      <SelectInput
                        class="w-[200px]"
                        value={tier()}
                        aria-label="OpenRouter service tier"
                        onChange={(e) => setTier(e.currentTarget.value)}
                      >
                        <For each={SERVICE_TIERS}>{(t) => <option value={t}>{t}</option>}</For>
                      </SelectInput>
                    </Field>
                    <Button variant="primary" disabled={busy()} onClick={() => void saveTier()}>
                      Save tier
                    </Button>
                  </div>
                </section>
              </div>
            </Show>

            <Show when={tab() === "pipeline"}>
              <Show when={pipelineDraft()}>
                {(_draft) => (
                  <div class="mt-5 flex flex-col gap-4">
                    <section class="rounded-(--radius-md) border border-(--border) bg-(--surface) px-5 py-4 shadow-(--shadow-sm)">
                      <div class="flex items-center gap-3">
                        <span class="grid size-9 shrink-0 place-items-center rounded-(--radius-md) border border-(--border) bg-(--surface-subtle) text-(--accent)"><MaterialIcon name="layers" size={18} /></span>
                        <div>
                          <h2 class="m-0 text-[15px] font-semibold text-(--fg)">Concurrency &amp; chunking</h2>
                          <p class="m-0 mt-0.5 text-[12.5px] text-(--muted)">Workers and chunk sizing for parallel translation.</p>
                        </div>
                      </div>
                      <div class="mt-3 grid gap-3 sm:grid-cols-2">
                        {PIPELINE_FIELDS.slice(0, 4).map((spec) => numberField(spec))}
                      </div>
                    </section>

                    <section class="rounded-(--radius-md) border border-(--border) bg-(--surface) px-5 py-4 shadow-(--shadow-sm)">
                      <div class="flex items-center gap-3">
                        <span class="grid size-9 shrink-0 place-items-center rounded-(--radius-md) border border-(--border) bg-(--surface-subtle) text-(--accent)"><MaterialIcon name="fact-check" size={18} /></span>
                        <div>
                          <h2 class="m-0 text-[15px] font-semibold text-(--fg)">Quality &amp; orchestration</h2>
                          <p class="m-0 mt-0.5 text-[12.5px] text-(--muted)">Review, orchestration and coherence gates.</p>
                        </div>
                      </div>
                      <div class="mt-3 grid gap-3 sm:grid-cols-2">
                        <Field label="Review mode" hint="`review_mode`">
                          <SelectInput
                            value={pipelineDraft()?.review_mode ?? "guard-fallback"}
                            aria-label="Review mode"
                            onChange={(e) =>
                              setPipelineDraft((prev) => (prev ? { ...prev, review_mode: e.currentTarget.value } : prev))
                            }
                          >
                            <For each={withCurrent(REVIEW_MODES, pipelineDraft()?.review_mode ?? "guard-fallback")}>
                              {(mode) => <option value={mode}>{mode}</option>}
                            </For>
                          </SelectInput>
                        </Field>
                        <Field label="Orchestrator mode" hint="`orchestrator_mode`">
                          <SelectInput
                            value={pipelineDraft()?.orchestrator_mode ?? "chapter-pre-sync"}
                            aria-label="Orchestrator mode"
                            onChange={(e) =>
                              setPipelineDraft((prev) => (prev ? { ...prev, orchestrator_mode: e.currentTarget.value } : prev))
                            }
                          >
                            <For each={withCurrent(ORCH_MODES, pipelineDraft()?.orchestrator_mode ?? "chapter-pre-sync")}>
                              {(mode) => <option value={mode}>{mode}</option>}
                            </For>
                          </SelectInput>
                        </Field>
                        <div class="flex flex-col gap-2.5 justify-center">
                          <CheckLine
                            label="Prepass extract"
                            checked={pipelineDraft()?.prepass_extract ?? false}
                            onChange={(e) =>
                              setPipelineDraft((prev) => (prev ? { ...prev, prepass_extract: e.currentTarget.checked } : prev))
                            }
                          />
                          <CheckLine
                            label="Coherence check"
                            checked={pipelineDraft()?.coherence_check ?? false}
                            onChange={(e) =>
                              setPipelineDraft((prev) => (prev ? { ...prev, coherence_check: e.currentTarget.checked } : prev))
                            }
                          />
                        </div>
                        <div class="flex flex-col gap-2.5">
                          <CheckLine
                            label="System One enabled"
                            checked={pipelineDraft()?.system_one_enabled ?? false}
                            onChange={(e) =>
                              setPipelineDraft((prev) => (prev ? { ...prev, system_one_enabled: e.currentTarget.checked } : prev))
                            }
                          />
                          <Field label="System One review gate" hint="off = no gate calls, gate = block on fail, standalone = report only">
                            <SelectInput
                              value={pipelineDraft()?.system_one_review_gate ?? "off"}
                              aria-label="System One review gate"
                              onChange={(e) =>
                                setPipelineDraft((prev) =>
                                  prev ? { ...prev, system_one_review_gate: e.currentTarget.value } : prev,
                                )
                              }
                            >
                              <For each={withCurrent(REVIEW_GATES, pipelineDraft()?.system_one_review_gate ?? "off")}>
                                {(gate) => <option value={gate}>{gate}</option>}
                              </For>
                            </SelectInput>
                          </Field>
                        </div>
                      </div>
                    </section>

                    <section class="rounded-(--radius-md) border border-(--border) bg-(--surface) px-5 py-4 shadow-(--shadow-sm)">
                      <div class="flex items-center gap-3">
                        <span class="grid size-9 shrink-0 place-items-center rounded-(--radius-md) border border-(--border) bg-(--surface-subtle) text-(--accent)"><MaterialIcon name="timer" size={18} /></span>
                        <div>
                          <h2 class="m-0 text-[15px] font-semibold text-(--fg)">Timeouts &amp; resilience</h2>
                          <p class="m-0 mt-0.5 text-[12.5px] text-(--muted)">Request deadlines and retry resilience.</p>
                        </div>
                      </div>
                      <div class="mt-3 grid gap-3 sm:grid-cols-2">
                        {PIPELINE_FIELDS.slice(4).map((spec) => numberField(spec))}
                      </div>
                    </section>

                    <div class="flex justify-end">
                      <Button variant="primary" disabled={busy()} onClick={() => void savePipeline()}>
                        Save pipeline
                      </Button>
                    </div>
                  </div>
                )}
              </Show>
            </Show>

            <Show when={tab() === "general"}>
              <div class="mt-5 flex flex-col gap-4">
                <section class="rounded-(--radius-md) border border-(--border) bg-(--surface) px-5 py-4 shadow-(--shadow-sm)">
                  <h2 class="m-0 text-[15px] font-semibold text-(--fg)">Export &amp; language defaults</h2>
                  <div class="mt-3 grid gap-3 sm:grid-cols-2 max-w-[640px]">
                    <div class="flex items-center">
                      <CheckLine
                        label="Bilingual EPUB"
                        checked={bilingual()}
                        onChange={(e) => setBilingual(e.currentTarget.checked)}
                      />
                    </div>
                    <Field
                      label="Preferred language"
                      hint="`preferred_language` — default target language for new projects"
                    >
                      <SelectInput
                        value={language()}
                        aria-label="Preferred language"
                        onChange={(e) => setLanguage(e.currentTarget.value)}
                      >
                        <For each={withCurrent(LANGUAGES, language())}>
                          {(lang) => <option value={lang}>{lang}</option>}
                        </For>
                      </SelectInput>
                    </Field>
                  </div>
                  <div class="mt-4 flex justify-end">
                    <Button variant="primary" disabled={busy()} onClick={() => void saveGeneral()}>
                      Save general
                    </Button>
                  </div>
                </section>

                <section class="rounded-(--radius-md) border border-(--border) bg-(--surface) px-5 py-4 shadow-(--shadow-sm)">
                  <div class="flex flex-wrap items-center gap-3">
                    <h2 class="m-0 text-[15px] font-semibold text-(--fg)">Doctor</h2>
                    <Show when={doctor()}>
                      {(res) => (
                        <Badge variant={res().ok ? "ok" : "warn"}>
                          {res().keys_configured}/{res().keys_total} keys configured
                        </Badge>
                      )}
                    </Show>
                    <Button variant="secondary" size="sm" class="ml-auto" disabled={doctorBusy()} onClick={runDoctor}>
                      <GearIcon size={14} /> {doctorBusy() ? "Running…" : "Run doctor"}
                    </Button>
                  </div>
                  <Show when={doctor()}>
                    {(res) => (
                      <pre class="num m-0 mt-3 max-h-[320px] overflow-auto rounded-(--radius-sm) border border-(--border) bg-(--surface-subtle) px-3.5 py-3 text-[12px] leading-[1.6] whitespace-pre-wrap break-words text-(--fg-secondary)">
                        {res().output}
                      </pre>
                    )}
                  </Show>
                </section>

                <details
                  class="rounded-(--radius-md) border border-(--border) bg-(--surface) px-5 py-3.5 shadow-(--shadow-sm)"
                  onToggle={(e) => {
                    if (e.currentTarget.open) loadRedacted();
                  }}
                >
                  <summary class="cursor-pointer text-[14px] font-medium text-(--fg-secondary) list-none">
                    Config inspector (redacted)
                  </summary>
                  <Show
                    when={redacted() !== undefined}
                    fallback={<p class="m-0 mt-2 text-[13px] text-(--muted)">Loading…</p>}
                  >
                    <pre class="num m-0 mt-3 max-h-[360px] overflow-auto rounded-(--radius-sm) border border-(--border) bg-(--surface-subtle) px-3.5 py-3 text-[11.5px] leading-[1.55] whitespace-pre text-(--fg-secondary)">
                      {redacted()}
                    </pre>
                  </Show>
                </details>
              </div>
            </Show>
          </>
        )}
      </Show>
    </div>
  );
}
