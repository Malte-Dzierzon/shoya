// Solid 2 removed createResource/onMount: this tiny helper covers our needs —
// fetch keyed data, track the source, ignore stale responses, manual refetch.
// It also exposes loading/error accessors so views can render the
// empty / loading / error states uniformly.
import { createEffect, createSignal } from "solid-js";
import type { Accessor } from "solid-js";
import { ApiError } from "./api.ts";

export interface QueryControls {
  refetch: () => void;
  loading: Accessor<boolean>;
  error: Accessor<string | undefined>;
}

export function createQuery<T, K>(source: () => K, fetcher: (key: K) => Promise<T>): readonly [Accessor<T | undefined>, QueryControls] {
  const [data, setData] = createSignal<T | undefined>(undefined);
  const [loading, setLoading] = createSignal(false);
  const [error, setError] = createSignal<string | undefined>(undefined);
  let run = 0;
  const load = (key: K): void => {
    const n = ++run;
    setLoading(true);
    setError(undefined);
    fetcher(key).then(
      (v) => {
        if (n === run) {
          setData(() => v);
          setLoading(false);
        }
      },
      (err: unknown) => {
        if (n === run) {
          setData(() => undefined);
          setLoading(false);
          setError(err instanceof ApiError || err instanceof Error ? err.message : String(err));
        }
      },
    );
  };
  createEffect(source, (key) => { load(key); });
  return [data, { refetch: () => load(source()), loading, error }] as const;
}

/** Keyless fetch (static URL / local file). */
export function createStaticQuery<T>(fetcher: () => Promise<T>): readonly [Accessor<T | undefined>, QueryControls] {
  return createQuery(() => 0, fetcher);
}
