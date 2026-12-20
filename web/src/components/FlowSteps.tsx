import type { JSX } from "@solidjs/web";
import { Stepper as BaseStepper } from "@subf/ui/stepper";
import { For, Show } from "solid-js";
import { CheckIcon } from "./Icons";

export type FlowStepState = "done" | "active" | "waiting" | "unknown";

export interface FlowStep {
  key: string;
  label: string;
  /** Evidence line under the label (model, counts, …) — never invented. */
  detail?: string;
  state: FlowStepState;
  /** Optional Material icon shown in the indicator. */
  icon?: JSX.Element;
}

const STATE_LABELS: Record<FlowStepState, string> = {
  done: "Done",
  active: "Active",
  waiting: "Waiting",
  unknown: "Unknown",
};

const INDICATOR_CLASSES: Record<FlowStepState, string> = {
  done: "border-(--accent-border) bg-(--accent-subtle) text-(--accent)",
  active: "border-(--accent) bg-(--accent) text-(--accent-fg) shadow-(--shadow-sm)",
  waiting: "border-(--border) bg-(--surface-subtle) text-(--muted)",
  unknown: "border-dashed border-(--border-strong) bg-(--surface) text-(--muted)",
};

/**
 * Read-only horizontal step chain on `@subf/ui/stepper`: the lib owns
 * the list/item semantics and completed/active derivation; we pin every
 * step's state explicitly (`completed` + Root value, root disabled,
 * navigation off) because the underlying run state is telemetry, not a
 * wizard the user drives. Steps whose state cannot be derived from the
 * snapshot stay `unknown` instead of being faked as waiting/done.
 */
export function FlowSteps(props: { steps: FlowStep[] }): JSX.Element {
  const activeKey = () => props.steps.find((s) => s.state === "active")?.key;
  return (
    <BaseStepper.Root
      value={activeKey() ?? -1}
      disabled
      navigationMode="none"
      orientation="horizontal"
      class="w-full"
    >
      <BaseStepper.List class="flex flex-nowrap items-start gap-y-4 list-none m-0 p-0 overflow-x-auto pb-1">
        <For each={props.steps}>
          {(step, index) => (
            <>
              <BaseStepper.Item
                value={step.key}
                completed={step.state === "done"}
                disabled
                class="flex min-w-[152px] flex-1 basis-0 items-start gap-2.5"
              >
                <BaseStepper.Indicator
                  class={[
                    "mt-0.5 grid size-8 shrink-0 place-items-center rounded-full border text-[12px] font-semibold",
                    INDICATOR_CLASSES[step.state] ?? "",
                  ].join(" ")}
                >
                  <Show
                    when={step.state === "done"}
                    fallback={
                      <Show when={step.icon} fallback={<span>{index() + 1}</span>}>
                        {step.icon}
                      </Show>
                    }
                  >
                    <CheckIcon size={15} />
                  </Show>
                </BaseStepper.Indicator>
                <span class="flex min-w-0 flex-col">
                  <BaseStepper.Title
                    class={[
                      "text-[13.5px] font-semibold leading-[1.35]",
                      step.state === "active" ? "text-(--fg)" : "text-(--fg-secondary)",
                    ].join(" ")}
                  >
                    {step.label}
                  </BaseStepper.Title>
                  <Show when={step.detail}>
                    <BaseStepper.Description class="mt-0.5 text-[12px] leading-[1.45] text-(--muted)">
                      {step.detail}
                    </BaseStepper.Description>
                  </Show>
                  <span
                    class={[
                      "mt-1 text-[10.5px] font-medium uppercase tracking-[0.08em]",
                      step.state === "done" && "text-(--accent)",
                      step.state === "active" && "text-(--accent)",
                      step.state === "waiting" && "text-(--muted)",
                      step.state === "unknown" && "text-(--muted)",
                    ]
                      .filter(Boolean)
                      .join(" ")}
                  >
                    {STATE_LABELS[step.state] ?? step.state}
                  </span>
                </span>
              </BaseStepper.Item>
              <Show when={index() < props.steps.length - 1}>
                <BaseStepper.Separator
                  completed={step.state === "done"}
                  class={[
                    "mx-2 mt-4 h-0.5 min-w-5 flex-1 rounded-full",
                    step.state === "done" ? "bg-(--accent-border)" : "bg-(--border-strong)",
                  ].join(" ")}
                />
              </Show>
            </>
          )}
        </For>
      </BaseStepper.List>
    </BaseStepper.Root>
  );
}
