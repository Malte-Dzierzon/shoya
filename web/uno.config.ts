import { defineConfig, presetWind4, transformerVariantGroup } from "@subf/unocss";

// Theme basis adopted from the reference app (benchmarks/apps/web): only
// presetWind4 + variant-group transformer + font overrides live here; the
// color/radius/elevation tokens are CSS variables in src/styles.css,
// consumed via arbitrary-value utilities like `bg-(--accent)`.
export default defineConfig({
  presets: [presetWind4()],
  transformers: [transformerVariantGroup({ separators: [":"] })],
  theme: {
    font: {
      sans: "'Inter', -apple-system, BlinkMacSystemFont, 'Segoe UI', Roboto, sans-serif",
      mono: "'JetBrains Mono', ui-monospace, SFMono-Regular, Menlo, Monaco, Consolas, monospace",
    },
  },
});
