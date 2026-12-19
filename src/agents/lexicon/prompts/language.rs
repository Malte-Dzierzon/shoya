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

use crate::model::{DomainProfile, LanguageCode, profile_for, profile_label_en};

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
const LIT_OPEN: &str = "{LIT}";
const LIT_CLOSE: &str = "{/LIT}";
const GEN_OPEN: &str = "{GEN}";
const GEN_CLOSE: &str = "{/GEN}";

/// Literary domain framing for the `{DOMAIN}` slot (U4/U13): the adjective
/// slot sits directly before its noun in the cores (`{DOMAIN}prose`), so
/// the value carries its trailing space and an empty domain (generic
/// mode) composes cleanly. Literary projects keep their light-novel
/// framing byte-identically; generic projects get the empty domain and
/// the `{LIT}`/`{GEN}` clause gating in [`compose_with_source_domain`].
pub const LITERARY_DOMAIN: &str = "light-novel ";

/// The `{DOMAIN}` slot value for a project profile (U13): literary
/// framing only in literary mode, empty in generic mode.
pub fn domain_for(domain_profile: DomainProfile) -> &'static str {
    if domain_profile.is_literary() {
        LITERARY_DOMAIN
    } else {
        ""
    }
}

/// Fill the `{LANG}` and `{RULES}` slots of a core prompt in one pass.
pub fn compose(core: &str, pack: &LanguagePack<'_>, rules: &str) -> String {
    compose_with_source(core, pack, rules, "", "")
}

/// Fill `{LANG}`, `{RULES}`, `{SOURCE}`, and `{DOMAIN}` slots in one pass
/// (literary profile: `{LIT}` segments kept, `{GEN}` segments dropped).
pub fn compose_with_source(
    core: &str,
    pack: &LanguagePack<'_>,
    rules: &str,
    source_label: &str,
    domain: &str,
) -> String {
    compose_with_source_domain(
        core,
        pack,
        rules,
        source_label,
        domain,
        DomainProfile::Literary,
    )
}

/// Domain-aware variant (U13): `{LIT}…{/LIT}` segments (character
/// voices, roster/POV clauses, `jp_*` wording) compose only in literary
/// mode, `{GEN}…{/GEN}` alternatives only in generic mode; the markers
/// themselves never reach the output, so literary composition stays
/// byte-identical to the unmarked core.
pub fn compose_with_source_domain(
    core: &str,
    pack: &LanguagePack<'_>,
    rules: &str,
    source_label: &str,
    domain: &str,
    domain_profile: DomainProfile,
) -> String {
    let mut out = String::with_capacity(core.len() + rules.len() + pack.name.len());
    let mut rest = core;
    while let Some(open) = rest.find('{') {
        out.push_str(&rest[..open]);
        let tail = &rest[open..];
        if let Some(after) = tail.strip_prefix(LIT_OPEN) {
            if domain_profile.is_literary() {
                rest = after;
            } else {
                match after.find(LIT_CLOSE) {
                    Some(end) => rest = &after[end + LIT_CLOSE.len()..],
                    None => rest = "",
                }
            }
        } else if let Some(after) = tail.strip_prefix(LIT_CLOSE) {
            rest = after;
        } else if let Some(after) = tail.strip_prefix(GEN_OPEN) {
            if domain_profile.is_literary() {
                match after.find(GEN_CLOSE) {
                    Some(end) => rest = &after[end + GEN_CLOSE.len()..],
                    None => rest = "",
                }
            } else {
                rest = after;
            }
        } else if let Some(after) = tail.strip_prefix(GEN_CLOSE) {
            rest = after;
        } else if let Some(after) = tail.strip_prefix(LANG_SLOT) {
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
    prompt_for_source_domain(
        core,
        target_code,
        source_code,
        DomainProfile::Literary,
        rules,
    )
}

/// Compose `core` for a source→target pair under a domain profile (U13):
/// `{DOMAIN}` is the literary framing in literary mode and empty in
/// generic mode; `{LIT}`/`{GEN}` clause segments gate on the mode.
/// Literary composition is byte-identical to [`prompt_for_source`].
pub fn prompt_for_source_domain<F>(
    core: &str,
    target_code: &LanguageCode,
    source_code: &LanguageCode,
    domain_profile: DomainProfile,
    rules: F,
) -> String
where
    F: FnOnce(&LanguagePack<'_>) -> &'static str,
{
    let pack = pack_for(target_code);
    let source_profile = profile_for(source_code);
    let source_label = profile_label_en(source_code);
    let mut out = compose_with_source_domain(
        core,
        &pack,
        rules(&pack),
        source_label,
        domain_for(domain_profile),
        domain_profile,
    );
    if out.contains(SOURCE_SLOT) {
        out = out.replace(SOURCE_SLOT, source_label);
    }
    if !domain_profile.is_literary() {
        // The dedicated language packs carry the domain adjective in their
        // rules text (`German light-novel prose`, …), outside the cores'
        // `{DOMAIN}` slot. Generic composition strips it everywhere the
        // same way the slot composes empty, so no literary framing leaks
        // through pack/source rules; literary output is untouched.
        out = strip_literary_domain(&out);
    }
    if !source_profile.source_rules.is_empty() {
        out.push_str("\n\n");
        if domain_profile.is_literary() {
            out.push_str(source_profile.source_rules);
        } else {
            out.push_str(&strip_literary_domain(source_profile.source_rules));
        }
    }
    out
}

/// Remove the literary domain adjective for generic composition
/// (`light-novel prose` → `prose`); the trailing-space form first so
/// no doubled whitespace remains.
fn strip_literary_domain(text: &str) -> String {
    text.replace("light-novel ", "").replace("light-novel", "")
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

    /// P2: switching the domain profile must not change literary
    /// composition — `{LIT}`/`{GEN}` gating and the `{DOMAIN}` slot
    /// produce byte-identical output to the pre-enum bool path
    /// (`prompt_for_source` ≡ `prompt_for_source_domain(Literary)`),
    /// and generic composition drops exactly the literary segments.
    /// A DE source keeps the fixture free of the appended JP
    /// source-rules block (identical in both paths; JP→DE literary
    /// byte-identity is covered by the entity/scope prompt tests).
    #[test]
    fn literary_prompt_composition_byte_identical_after_profile_switch() {
        let core = "A{LIT} lit{/LIT}B{GEN} gen{/GEN}C {DOMAIN}prose {LANG} {SOURCE} {RULES}";
        let de = LanguageCode::DE;
        let literary =
            prompt_for_source_domain(core, &de, &de, DomainProfile::Literary, |_| "RULES");
        assert_eq!(
            literary,
            prompt_for_source(core, &de, &de, |_| "RULES"),
            "literary domain composition stays byte-identical to the legacy path"
        );
        assert_eq!(literary, "A litBC light-novel prose German German RULES");
        let generic = prompt_for_source_domain(core, &de, &de, DomainProfile::Generic, |_| "RULES");
        assert_eq!(generic, "AB genC prose German German RULES");
        // Switching back reproduces the literary string exactly (stateless).
        assert_eq!(
            prompt_for_source_domain(core, &de, &de, DomainProfile::Literary, |_| "RULES"),
            literary
        );
    }
}
