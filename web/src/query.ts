// Solid 2 removed createResource/onMount: this tiny helper covers our needs —
// fetch keyed data, track the source, ignore stale responses, manual refetch.
import { createEffect, createSignal } from "solid-js";
import type { Accessor } from "solid-js";

export function createQuery<T, K>(source: () => K, fetcher: (key: K) => Promise<T>): readonly [Accessor<T | undefined>, { refetch: () => void }] {
  const [data, setData] = createSignal<T | undefined>(undefined);
  let run = 0;
  const load = (key: K): void => {
    const n = ++run;
    fetcher(key).then(
      (v) => { if (n === run) setData(() => v); },
      () => { if (n === run) setData(() => undefined); },
    );
  };
  createEffect(source, (key) => { load(key); });
  return [data, { refetch: () => load(source()) }] as const;
}

/** Keyless fetch (static URL / local file). */
export function createStaticQuery<T>(fetcher: () => Promise<T>): readonly [Accessor<T | undefined>, { refetch: () => void }] {
  return createQuery(() => 0, fetcher);
}
