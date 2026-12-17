//! Swappable language packs layered over one English core prompt per agent.
//!
//! Each agent owns a single English core prompt (`entity.rs` / `scope.rs`)
//! with `{LANG}` and `{RULES}` slots. A [`LanguagePack`] fills `{LANG}` with the
//! target language's display name and `{RULES}` with the language-specific
//! style rules, register guidance, and examples for that agent. The pack
//! data itself lives in the profile registry (`crate::model::profile_for`,
//! U3) — this module only adapts a profile to the composer. Adding a
//! target language means adding one registry profile, not a copy of every
//! prompt here.

use std::collections::HashSet;
use std::sync::{LazyLock, Mutex};

use crate::model::{LanguageCode, profile_for, profile_label_en};

/// The language-specific layer over an agent's English core prompt.
pub struct LanguagePack<'a> {
    /// Target-language display name substituted for `{LANG}`.
    pub name: &'a str,
    /// Orchestrator rules that differ from the English core.
    pub orchestrator: &'static str,
    /// Lore Curator rules that differ from the English core.
    pub curator: &'static str,
    /// Translator style, register, and examples.
    pub translator: &'static str,
    /// Reviewer checks that only apply to this language.
    pub reviewer: &'static str,
    /// Prepass seeding guidance for this language.
    pub prepass: &'static str,
    /// Coherence-sweep checks for this language.
    pub coherence: &'static str,
}

const LANG_SLOT: &str = "{LANG}";
const RULES_SLOT: &str = "{RULES}";
const SOURCE_SLOT: &str = "{SOURCE}";
const DOMAIN_SLOT: &str = "{DOMAIN}";

/// Literary domain framing for the `{DOMAIN}` slot (U4): the adjective
/// slot sits directly before its noun in the cores (`{DOMAIN}prose`), so
/// the value carries its trailing space and an empty domain (the generic
/// mode U13 will wire) composes cleanly. Until U13 builds the domain
/// profile, literary is the only wired domain — existing projects keep
/// their light-novel framing byte-identically (modulo the `{SOURCE}`
/// substitution), while the cores themselves no longer hardcode it.
pub const LITERARY_DOMAIN: &str = "light-novel ";

/// Fill the `{LANG}` and `{RULES}` slots of a core prompt in one pass.
pub fn compose(core: &str, pack: &LanguagePack<'_>, rules: &str) -> String {
    compose_with_source(core, pack, rules, "", "")
}

/// Fill `{LANG}`, `{RULES}`, `{SOURCE}`, and `{DOMAIN}` slots in one pass.
pub fn compose_with_source(
    core: &str,
    pack: &LanguagePack<'_>,
    rules: &str,
    source_label: &str,
    domain: &str,
) -> String {
    let mut out = String::with_capacity(core.len() + rules.len() + pack.name.len());
    let mut rest = core;
    while let Some(open) = rest.find('{') {
        out.push_str(&rest[..open]);
        let tail = &rest[open..];
        if let Some(after) = tail.strip_prefix(LANG_SLOT) {
            out.push_str(pack.name);
            rest = after;
        } else if let Some(after) = tail.strip_prefix(RULES_SLOT) {
            out.push_str(rules);
            rest = after;
        } else if let Some(after) = tail.strip_prefix(SOURCE_SLOT) {
            out.push_str(source_label);
            rest = after;
        } else if let Some(after) = tail.strip_prefix(DOMAIN_SLOT) {
            out.push_str(domain);
            rest = after;
        } else {
            out.push('{');
            rest = &tail[1..];
        }
    }
    out.push_str(rest);
    out
}

/// Codes already warned about for lacking a dedicated profile.
static GENERIC_WARNED: LazyLock<Mutex<HashSet<LanguageCode>>> =
    LazyLock::new(|| Mutex::new(HashSet::new()));

/// Adapt the registry profile for `code` to the prompt composer. Codes
/// without a dedicated profile fall back to the generic, language-neutral
/// profile and warn once per code (the codebase's debug-bus logger), so
/// the fallback is visible instead of a silent language assumption.
pub fn pack_for(code: &LanguageCode) -> LanguagePack<'_> {
    let profile = profile_for(code);
    if !profile.has_dedicated
        && let Ok(mut warned) = GENERIC_WARNED.lock()
        && warned.insert(*code)
    {
        crate::debug::bus::global().record_log(
            "warn",
            &format!(
                "no dedicated language profile for `{code}`; using the generic profile (language-neutral rules, code as label)"
            ),
        );
    }
    LanguagePack {
        name: profile_label_en(code),
        orchestrator: profile.orchestrator_rules,
        curator: profile.curator_rules,
        translator: profile.pack_rules,
        reviewer: profile.reviewer_rules,
        prepass: profile.prepass_rules,
        coherence: profile.coherence_rules,
    }
}

/// Compose `core` for target `code` with the legacy Japanese source
/// default, selecting one rules slot. Shared by the per-agent
/// system-prompt statics in `entity.rs`/`scope.rs` so dedicated
/// languages stay on cached statics and generic codes compose (and
/// warn) through the same path. Source-aware callers should use
/// [`prompt_for_source`] instead.
pub fn prompt_for<F>(core: &str, code: &LanguageCode, rules: F) -> String
where
    F: FnOnce(&LanguagePack<'_>) -> &'static str,
{
    prompt_for_source(core, code, &LanguageCode::JA, rules)
}

/// Compose `core` for a source→target pair (U4): `{SOURCE}` is the
/// source profile's label, `{DOMAIN}` the literary framing, and the
/// source profile's `source_rules` (if any) are appended at the end —
/// the single place source-specific conventions (Japanese honorifics,
/// ruby, giongo, kana residue) live, instead of a cancel-note patching
/// a Japanese-hardcoded core. A `{SOURCE}` placeholder inside the
/// target rules text is filled in a post-pass (the EN reviewer pack
/// uses it; JP sources render byte-identically to the old wording).
/// Both labels are per-project constants, so the composed prompt stays
/// static within a project (KV-cache order unchanged: the variable
/// per-chunk data still travels in the user message only).
pub fn prompt_for_source<F>(
    core: &str,
    target_code: &LanguageCode,
    source_code: &LanguageCode,
    rules: F,
) -> String
where
    F: FnOnce(&LanguagePack<'_>) -> &'static str,
{
    let pack = pack_for(target_code);
    let source_profile = profile_for(source_code);
    let source_label = profile_label_en(source_code);
    let mut out = compose_with_source(core, &pack, rules(&pack), source_label, LITERARY_DOMAIN);
    if out.contains(SOURCE_SLOT) {
        out = out.replace(SOURCE_SLOT, source_label);
    }
    if !source_profile.source_rules.is_empty() {
        out.push_str("\n\n");
        out.push_str(source_profile.source_rules);
    }
    out
}

/// Fill `{KEY}` placeholders in a profile template (U2 renderer helper).
pub(crate) fn fill(template: &str, args: &[(&str, &str)]) -> String {
    let mut out = template.to_string();
    for (key, value) in args {
        out = out.replace(key, value);
    }
    out
}

/// Registry profile for `code`, warning once per generic code (via
/// [`pack_for`]) so renderers built on the registry surface the generic
/// fallback instead of silently assuming language-specific behaviour.
pub(crate) fn noted_profile_for(
    code: &LanguageCode,
) -> std::borrow::Cow<'static, crate::model::LanguageProfile> {
    let _ = pack_for(code);
    profile_for(code)
}

/// The `explicit` section tag, or `prefix` + uppercased primary subtag
/// when the profile leaves the tag empty (generic profiles, U2).
pub(crate) fn derived_tag(explicit: &str, code: &LanguageCode, prefix: &str) -> String {
    if explicit.is_empty() {
        format!("{prefix}{}", code.primary_subtag().to_ascii_uppercase())
    } else {
        explicit.to_string()
    }
}

/// The [`UserMessageTexts`] for `code` (generic fallback warned via
/// [`noted_profile_for`]).
pub(crate) fn user_texts_for(code: &LanguageCode) -> &'static crate::model::UserMessageTexts {
    noted_profile_for(code).user_texts
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::profile_for;

    #[test]
    fn pack_for_reads_registry_profiles() {
        let de = pack_for(&LanguageCode::DE);
        let profile = profile_for(&LanguageCode::DE);
        assert_eq!(de.name, "German");
        assert_eq!(de.translator, profile.pack_rules);
        assert_eq!(de.reviewer, profile.reviewer_rules);
        assert_eq!(de.orchestrator, profile.orchestrator_rules);

        let fr = pack_for(&LanguageCode::FR);
        assert_eq!(fr.name, "French");
        assert!(fr.translator.starts_with("French target:"));

        let xx = LanguageCode::new("xx").unwrap();
        let generic = pack_for(&xx);
        assert_eq!(generic.name, "xx");
        assert!(!generic.translator.contains("English"));
    }
}
