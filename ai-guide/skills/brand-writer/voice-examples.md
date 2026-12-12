# Voice Transformation Examples

> Adapted from Zed's `.factory/skills/brand-writer/voice-examples.md`
> (https://github.com/zed-industries/zed).
> Transformation mechanics and fact-preservation rules unchanged; all
> ten scenarios re-staged with shoya content. Examples use generic
> placeholders only — no lore names, no real book titles.

Ten before/after transformations demonstrating shoya's brand voice. Use these as calibration for diagnosis and reconstruction.

---

## 1. Hype to Specifics

**Before (Score: 2/5 Technical Grounding)**

> shoya delivers blazingly fast translation that will revolutionize your reading. Our cutting-edge AI ensures you never wait again.

**After (Score: 5/5)**

> shoya translates in ~2500-token chunks over one shared chapter snapshot. A deterministic guard screens every chunk in-process in under 1 ms. Finished chunks commit in order as they complete.

**Transformation notes:**

- "blazingly fast" → chunk size, guard latency, commit order
- "revolutionize" → removed entirely
- "cutting-edge AI" → actual pipeline shape
- "never wait again" → measurable behavior

---

## 2. Marketing to Technical

**Before (Score: 2/5 Developer Respect)**

> Don't worry about the complicated stuff — shoya handles it all for you! Just focus on what you do best: enjoying amazing German prose.

**After (Score: 5/5)**

> ChapterPreSync syncs new names and terms into `CHARACTERS.md` and `GLOSSARY.md` before translation. A stopword and frequency prefilter skips the sync turn when nothing new was reported.

**Transformation notes:**

- Removed patronizing tone ("don't worry")
- Removed enthusiasm ("amazing")
- Added technical mechanism
- Treats reader as capable of understanding

---

## 3. Abstract to Concrete

**Before (Score: 2/5 Specificity)**

> shoya provides a seamless translation experience that brings your library together in powerful new ways.

**After (Score: 5/5)**

> Drop an `.epub` into the shelf and press `r` to rescan. shoya parses it spine-ordered, relocates illustrations, and scaffolds `raw/` chapter files. Translate from screen 3; export a lossless EPUB when the volume is done.

**Transformation notes:**

- "seamless" → actual import flow
- "powerful new ways" → specific steps
- Added keypress and screen numbers (concrete entry points)
- Described what the workflow actually looks like

---

## 4. Em Dash Chains to Natural Flow

**Before (Score: 2/5 Natural Syntax)**

> shoya is faithful — really faithful — and built for the way translators actually work — not how tools think they should work.

**After (Score: 5/5)**

> shoya is built for consistency. One chapter snapshot is shared with every chunk worker, so terminology and register stay stable across parallel translation.

**Transformation notes:**

- Removed all em dashes
- Split into two clear sentences
- Abstract claim → specific mechanism
- "really faithful" → removed (show, don't tell)

---

## 5. Enthusiasm to Confidence

**Before (Score: 1/5 Quiet Confidence)**

> We're thrilled to announce our new release! After months of hard work, we can't wait for you to experience what we've built. You're going to love it!

**After (Score: 5/5)**

> This release adds an opt-in selective review gate: clean drafts with score 0 skip the reviewer call. Anything uncertain still gets a full review. Details in `docs/architecture.md`.

**Transformation notes:**

- Removed all emotional language
- "thrilled" → deleted
- "can't wait" → deleted
- "You're going to love it" → deleted
- Added substance instead of feelings

---

## 6. "It's Not X, It's Y" Fix

**Before (Score: 2/5 Natural Syntax)**

> shoya isn't just a translator — it's a complete reading experience. It's not about speed — it's about fidelity. And it's not lossy — it's exact.

**After (Score: 5/5)**

> shoya combines EPUB import, chunked translation, deterministic guards, and lossless EPUB export in one TUI. Committed chunks carry source-hash markers, so reruns retranslate only what changed.

**Transformation notes:**

- Eliminated all "it's not X, it's Y" patterns
- Replaced negation with positive statements
- Added technical reasoning
- One clear picture instead of three choppy negations

---

## 7. Vague Benefits to Specific Outcomes

**Before (Score: 2/5 Specificity)**

> shoya's parallel pipeline enhances your productivity and streamlines your translation workflow, helping you read more and wait less.

**After (Score: 5/5)**

> A bounded dispatcher feeds the parallel worker pool and ordered commit writes contiguous finished chunks to `translated/` in chunk order. A chapter that exhausts `max_attempts` is committed with a review marker instead of blocking the run.

**Transformation notes:**

- "enhances productivity" → specific pipeline behavior
- "streamlines workflow" → actual commit and failure semantics
- "read more, wait less" → deleted (meaningless)
- Named the setting and the sidecar contract

---

## 8. Social Media Cleanup

**Before (Score: 1/5 across multiple criteria)**

> 🚀 Big news! shoya just dropped MASSIVE updates! Parallel translation, insane guard checks, and SO much more. This is a game-changer, folks! Try it now! 🔥

**After (Score: 4/5)**

> shoya: the selective review gate is now opt-in. Clean drafts skip the reviewer call; uncertain ones still get a full review. Full notes in `CHANGELOG.md`.

**Transformation notes:**

- Removed all emoji
- Removed exclamation points
- "MASSIVE" → the one specific change
- "game-changer" → deleted
- "SO much more" → pointer to the changelog

---

## 9. Feature Announcement

**Before (Score: 2/5 Information Priority)**

> We've been listening to your feedback, and after months of development, our incredible team has built something truly special. Today, we're excited to finally share our new EPUB export!

**After (Score: 5/5)**

> EPUB export clones `Vol_NN/original.epub` (Path A): title and TOC sync, legacy relink, bilingual toggle in Settings.

**Transformation notes:**

- Lead with the feature, not the backstory
- Removed emotional buildup
- Named the mechanism and where to find the toggle

---

## 10. Philosophy Statement

**Before (Score: 3/5 Quiet Confidence)**

> At shoya, we believe that translators deserve better tools. We're passionate about creating the best possible reading experience because we know how frustrating flat, inconsistent machine translation can be.

**After (Score: 5/5)**

> Translated fiction should read like it was written in German: consistent names, stable register, no drift across chapters. shoya pins terminology and style per project so parallel translation cannot diverge.

**Transformation notes:**

- "We believe" → direct statement
- "passionate about" → deleted
- "best possible" → specific standard
- "frustrating, flat" → removed comparison
- Added concrete proof point (pinned terminology and style)

---

## Fact Preservation Rules

When transforming copy, certain elements must survive unchanged:

### Mark During Diagnosis

Tag factual claims with `[FACT]` during diagnosis phase:

```
shoya is a [FACT: Rust TUI] translating in [FACT: ~2500-token chunks].
It is a [FACT: fork of altqx/honya].
```

### Never Change

| Category        | Examples                                              |
| --------------- | ----------------------------------------------------- |
| Technical specs | "~2500-token chunks", "3400 hard cap", "< 1 ms guard" |
| Proper nouns    | "shoya", "altqx/honya", "EPUB"                        |
| Settings        | "`max_attempts`", "`review_mode`", "`Effort::Off`"    |
| Paths           | "`Vol_NN/translated/`", "`CHARACTERS.md`"            |
| TUI keys        | "`r` rescans the shelf"                              |
| URLs            | "github.com/Malte-Dzierzon/shoya", "`docs/` pages"   |
| Attribution     | "fork of altqx/honya"                                 |
| Dates           | "available today", named release dates                |
| Quotes          | Any attributed quotation                              |

### Verification Step

After reconstruction, diff against original `[FACT]` markers:

1. List all facts from original
2. Confirm each appears in final copy
3. If a fact was removed, justify why (e.g., not relevant to new scope)
4. If a fact was changed, flag as error

### Example Verification

**Original with markers:**

> shoya is a [FACT: Rust TUI] translating in [FACT: ~2500-token chunks]. It is a [FACT: fork of altqx/honya].

**Reconstruction:**

> shoya is a Rust TUI that translates English fiction into literary German in ~2500-token chunks over a shared chapter snapshot. EPUB pipeline and agent architecture originate upstream at altqx/honya.

**Verification:**

- ✅ "Rust TUI" preserved
- ✅ "~2500-token chunks" preserved
- ✅ "fork of altqx/honya" preserved
- **Pass**

---

## Transformation Patterns Summary

| Problem              | Solution                     |
| -------------------- | ---------------------------- |
| Hype words           | Replace with measurements    |
| Em dash chains       | Split into sentences         |
| "It's not X, it's Y" | State positively what it is  |
| Enthusiasm           | Delete; add substance        |
| Vague benefits       | Name specific behavior       |
| Buried lede          | Lead with the news           |
| Rhetorical questions | Make declarative statements  |
| Abstract claims      | Add mechanism or measurement |
