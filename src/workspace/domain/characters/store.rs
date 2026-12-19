//! Character roster storage: load/save/upsert/replace/merge/remove/get over CHARACTERS.md.

use serde::{Deserialize, Serialize};

use crate::model::{CanonTier, Character, MemoryMeta, Provenance, Relationship};
use crate::workspace::Workspace;
use crate::workspace::domain::lexicon_lock;
use crate::workspace::io::data_block;
use crate::workspace::volume_bible;

use super::matching::{
    absorb, contains_either, curator_append_notes, dedup_relationships, derive_id, fill_from,
    find_exact, find_match, norm_name, norm_romaji, reading_candidates, record_alias,
    suffix_candidates, union_relationships,
};
use super::render::render_table_for_language;

/// On-disk JSON payload wrapper for CHARACTERS.md.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct CharactersBlock {
    #[serde(default)]
    characters: Vec<Character>,
    /// Ids deliberately removed or merged away, so an automatic upsert never
    /// resurrects them (see [`CharacterUpsertOutcome::SkippedRemoved`]). The
    /// Lexicon [`replace`] path clears an id's tombstone when a human restores it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    removed_ids: Vec<String>,
}
/// Load all characters from CHARACTERS.md (empty vec when absent/empty).
pub fn load(ws: &Workspace) -> Vec<Character> {
    load_block(ws).characters
}

fn load_block(ws: &Workspace) -> CharactersBlock {
    let mut block: CharactersBlock = data_block::read_data_block(&ws.characters_md());
    for character in &mut block.characters {
        ensure_id(character);
    }
    block
}

/// What `upsert` did, so callers (notably the Orchestrator tool) can react —
/// e.g. nudge the model to consolidate a likely duplicate via `merge`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CharacterUpsertOutcome {
    /// Folded into an existing entry (exact id, exact JP/alias, or an unambiguous
    /// surname+given-name pair). `into_id` is the surviving entry.
    Merged { into_id: String },
    /// Added as a new entry with no same-person signal.
    Inserted,
    /// Added as a new entry, but one or more existing entries look like they could
    /// be the same person (ambiguous name overlap or matching reading). The model
    /// should inspect and call `merge` if appropriate — we never auto-merge these.
    InsertedWithCandidates { id: String, candidates: Vec<String> },
    /// The incoming id was previously removed or merged away; not re-added.
    SkippedRemoved { id: String },
}

/// A same-person verdict supplied by the caller for the entries the name rules
/// cannot settle — see `agents::entity_align`. Default is empty, which is
/// exactly today's behaviour.
///
/// Name matching cannot connect 高橋陽菜, ハル and 先輩; a judgement can. It is
/// only ever consulted at the tiers that were already uncertain: an exact id or
/// an exact written name still merges on its own, because the same written name
/// can never be two different people.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Alignment {
    /// Roster id the incoming entry is the same person as.
    pub same_as: Option<String>,
    /// Roster ids that might be, for the model to inspect and `merge`.
    pub maybe: Vec<String>,
    /// Roster ids positively ruled out, so a weak name signal does not
    /// auto-merge them. Merging the wrong pair corrupts every linked fact;
    /// missing a merge only leaves a duplicate, so this direction is the safe
    /// one to act on.
    pub ruled_out: Vec<String>,
}

/// Fill in a derived id when the caller left it blank (human form / agent
/// writes may omit it); id match is what merge/replace key on.
fn ensure_id(c: &mut Character) {
    if c.id.trim().is_empty() {
        c.id = derive_id(c);
    }
}

/// Insert or merge a character. Matching, in order: exact `id`; exact JP surface
/// form against an existing `jp_name`/alias; an unambiguous JA surname+given pair
/// (one name is the other with a surname prepended, corroborated by a shared romaji
/// token). Weaker signals return merge candidates; see [`CharacterUpsertOutcome`].
pub fn upsert(ws: &Workspace, c: Character) -> std::io::Result<CharacterUpsertOutcome> {
    upsert_aligned(ws, c, &Alignment::default())
}

/// Replace the stored character outright, inserting when absent.
///
/// [`upsert`] merges, because an automatic metadata turn may only ever add — it
/// has no way to know that something it cannot see is gone. A human editing the
/// form is authoritative, including about what should no longer be there, and
/// merging their edit is what made clearing a field impossible.
pub fn replace(ws: &Workspace, mut c: Character) -> std::io::Result<()> {
    let lock = lexicon_lock::lock_for(&ws.characters_md());
    let _guard = lock.lock().unwrap_or_else(|e| e.into_inner());
    ensure_id(&mut c);
    c.memory.confirm();
    let restored_id = c.id.clone();
    let mut chars = load(ws);
    match chars.iter().position(|e| e.id == c.id) {
        Some(i) => chars[i] = c,
        None => chars.push(c),
    }
    save_inner(ws, chars, &[], &[restored_id.as_str()])
}

/// Replace the whole stored roster outright (human grid edit: the caller
/// already merged deletions/insertions against a fresh load). Ids in
/// `add_removed` are tombstoned so an automatic upsert never resurrects
/// them; ids present in the new roster have their tombstone cleared.
/// Same per-entry confirmation as [`replace`], one locked cycle.
pub fn replace_all(
    ws: &Workspace,
    mut chars: Vec<Character>,
    add_removed: &[String],
) -> std::io::Result<()> {
    let lock = lexicon_lock::lock_for(&ws.characters_md());
    let _guard = lock.lock().unwrap_or_else(|e| e.into_inner());
    for character in &mut chars {
        ensure_id(character);
        character.memory.confirm();
    }
    let present: Vec<String> = chars.iter().map(|c| c.id.clone()).collect();
    let present_refs: Vec<&str> = present.iter().map(String::as_str).collect();
    let removed_refs: Vec<&str> = add_removed.iter().map(String::as_str).collect();
    save_inner(ws, chars, &removed_refs, &present_refs)
}

/// [`upsert`], with a caller-supplied verdict folded into the uncertain tiers.
pub fn upsert_aligned(
    ws: &Workspace,
    c: Character,
    alignment: &Alignment,
) -> std::io::Result<CharacterUpsertOutcome> {
    // Serialize the whole load→modify→save cycle per CHARACTERS.md (B4);
    // see `lexicon_lock`. Sync IO only — never held across an `.await`.
    let lock = lexicon_lock::lock_for(&ws.characters_md());
    let _guard = lock.lock().unwrap_or_else(|e| e.into_inner());
    upsert_aligned_inner(ws, c, alignment)
}

fn stamp_guess(ws: &Workspace, memory: &mut MemoryMeta) {
    if memory.provenance == Provenance::Vermutung && memory.version.is_empty() {
        memory.canon_tier = CanonTier::Project;
        memory.volume = Some(ws.volume_number());
        memory.version = volume_bible::current_memory_version(ws);
    }
}

fn upsert_aligned_inner(
    ws: &Workspace,
    mut c: Character,
    alignment: &Alignment,
) -> std::io::Result<CharacterUpsertOutcome> {
    ensure_id(&mut c);
    stamp_guess(ws, &mut c.memory);

    let block = load_block(ws);
    if block.removed_ids.contains(&c.id) {
        return Ok(CharacterUpsertOutcome::SkippedRemoved { id: c.id.clone() });
    }
    let mut chars = block.characters;

    // 1a. Exact id match.
    if let Some(i) = chars.iter().position(|e| e.id == c.id) {
        let into_id = chars[i].id.clone();
        absorb(&mut chars[i], c);
        return finish(ws, chars, CharacterUpsertOutcome::Merged { into_id });
    }

    // 1b. Exact JP surface form (jp_name or a recorded alias) — same written name
    // can never be two different people, so this is always safe to auto-merge.
    if let Some(i) = find_exact(&chars, &c.jp_name) {
        let into_id = chars[i].id.clone();
        absorb(&mut chars[i], c);
        return finish(ws, chars, CharacterUpsertOutcome::Merged { into_id });
    }

    // 1c. Judged same person — the tier that reaches name forms sharing no
    //     surface at all (a nickname, a title, an address form).
    if let Some(i) = alignment
        .same_as
        .as_deref()
        .and_then(|id| chars.iter().position(|e| e.id == id))
    {
        let into_id = chars[i].id.clone();
        absorb(&mut chars[i], c);
        return finish(ws, chars, CharacterUpsertOutcome::Merged { into_id });
    }

    // 2. Conservative surname+given auto-merge: only when exactly one existing entry
    //    forms an unambiguous pair with the incoming name.
    let suffix: Vec<usize> = suffix_candidates(&chars, &c)
        .into_iter()
        .filter(|&i| !alignment.ruled_out.iter().any(|id| *id == chars[i].id))
        .collect();
    if suffix.len() == 1 {
        let i = suffix[0];
        let into_id = chars[i].id.clone();
        absorb(&mut chars[i], c);
        return finish(ws, chars, CharacterUpsertOutcome::Merged { into_id });
    }

    // 3. Weaker signals → suggest-only. Insert, but report candidates.
    let mut cand_idx = suffix; // ambiguous (>=2) surname+given matches
    for i in reading_candidates(&chars, &c) {
        if !cand_idx.contains(&i) {
            cand_idx.push(i);
        }
    }
    for id in &alignment.maybe {
        if let Some(i) = chars.iter().position(|e| e.id == *id)
            && !cand_idx.contains(&i)
        {
            cand_idx.push(i);
        }
    }
    let candidates: Vec<String> = cand_idx.iter().map(|&i| chars[i].id.clone()).collect();
    let id = c.id.clone();
    chars.push(c);
    let outcome = if candidates.is_empty() {
        CharacterUpsertOutcome::Inserted
    } else {
        CharacterUpsertOutcome::InsertedWithCandidates { id, candidates }
    };
    finish(ws, chars, outcome)
}

/// Like [`upsert`], but preserves established translated names on auto-merge.
/// Agent writes use this; human/coherence edits still use plain [`upsert`].
pub fn upsert_keep_translation(
    ws: &Workspace,
    mut c: Character,
    alignment: &Alignment,
) -> std::io::Result<CharacterUpsertOutcome> {
    let lock = lexicon_lock::lock_for(&ws.characters_md());
    let _guard = lock.lock().unwrap_or_else(|e| e.into_inner());
    if !c.translated_name.trim().is_empty() {
        ensure_id(&mut c);
        let chars = load(ws);
        if let Some(i) = find_match(&chars, &c, alignment)
            && !chars[i].translated_name.trim().is_empty()
        {
            c.translated_name = String::new();
        }
    }
    upsert_aligned_inner(ws, c, alignment)
}

/// Apply one curator character update additively: aliases are recorded,
/// lore lines are appended to notes (never clobbering, never flipping an
/// established register marker), relationships are unioned. The established
/// `translated_name` is never touched. Returns `Ok(false)` with no write
/// when the target id is absent.
pub fn curator_apply_update(
    ws: &Workspace,
    target_id: &str,
    add_aliases: &[String],
    notes_append: Option<&str>,
    add_relationships: &[Relationship],
) -> std::io::Result<bool> {
    curator_apply_update_with_memory(
        ws,
        target_id,
        add_aliases,
        notes_append,
        add_relationships,
        &MemoryMeta::default(),
    )
}

/// [`curator_apply_update`] with the curator's memory stamp folded into the
/// entry (a default stamp is a no-op, so callers that do not track memory keep
/// working unchanged).
pub fn curator_apply_update_with_memory(
    ws: &Workspace,
    target_id: &str,
    add_aliases: &[String],
    notes_append: Option<&str>,
    add_relationships: &[Relationship],
    memory: &MemoryMeta,
) -> std::io::Result<bool> {
    let lock = lexicon_lock::lock_for(&ws.characters_md());
    let _guard = lock.lock().unwrap_or_else(|e| e.into_inner());
    let mut chars = load(ws);
    let Some(idx) = chars.iter().position(|c| c.id == target_id) else {
        return Ok(false);
    };
    {
        let target = &mut chars[idx];
        for alias in add_aliases {
            record_alias(target, alias);
        }
        if let Some(extra) = notes_append {
            curator_append_notes(target, extra);
        }
        union_relationships(&mut target.relationships, add_relationships.to_vec());
        target.memory.merge_from(memory);
    }
    save(ws, chars)?;
    Ok(true)
}

/// Sort into the stored order, re-render the table and write it with the data
/// block. Shared so the order a reader depends on is decided in one place, and
/// so the visible table cannot be written without the JSON it derives from.
fn save(ws: &Workspace, chars: Vec<Character>) -> std::io::Result<()> {
    save_inner(ws, chars, &[], &[])
}

fn save_inner(
    ws: &Workspace,
    mut chars: Vec<Character>,
    add_removed: &[&str],
    clear_removed: &[&str],
) -> std::io::Result<()> {
    let mut removed_ids = load_block(ws).removed_ids;
    for id in add_removed {
        if !removed_ids.iter().any(|r| r == id) {
            removed_ids.push((*id).to_string());
        }
    }
    removed_ids.retain(|r| !clear_removed.contains(&r.as_str()));
    for character in &mut chars {
        ensure_id(character);
    }
    chars.sort_by(|a, b| a.id.cmp(&b.id));
    let body = render_table_for_language(&chars, ws.target_language());
    let block = CharactersBlock {
        characters: chars,
        removed_ids,
    };
    data_block::write_with_data(&ws.characters_md(), &body, &block)
}

/// Apply `f` to the stored entry with `id` in place (load → mutate → save, so
/// a compaction pass never clobbers entries edited since its scan). Returns
/// `false` — no write — when the id is absent.
/// The closure runs under the file lock: it must only mutate `entry`, never
/// call back into a lexicon write (the lock is not reentrant).
pub fn update_entry_fields(
    ws: &Workspace,
    id: &str,
    f: impl FnOnce(&mut Character),
) -> std::io::Result<bool> {
    let lock = lexicon_lock::lock_for(&ws.characters_md());
    let _guard = lock.lock().unwrap_or_else(|e| e.into_inner());
    let mut chars = load(ws);
    let Some(entry) = chars.iter_mut().find(|c| c.id == id) else {
        return Ok(false);
    };
    f(entry);
    save(ws, chars)?;
    Ok(true)
}

fn finish(
    ws: &Workspace,
    chars: Vec<Character>,
    outcome: CharacterUpsertOutcome,
) -> std::io::Result<CharacterUpsertOutcome> {
    save(ws, chars)?;
    Ok(outcome)
}

/// Consolidate two existing entries that are the same person: fold `from` into
/// `into`, keeping `into` as canonical. `into`'s populated fields win; gaps are
/// filled from `from`; the earliest `first_seen_chapter` is kept; relationships are
/// unioned; `from`'s name forms become aliases of `into`. Every relationship across
/// the roster that pointed at `from_id` is repointed to `into_id` so no reference
/// dangles, then `from` is removed. Returns `Ok(false)` (no write) when the ids are
/// equal or either is absent.
pub fn merge(ws: &Workspace, from_id: &str, into_id: &str) -> std::io::Result<bool> {
    if from_id == into_id {
        return Ok(false);
    }
    let lock = lexicon_lock::lock_for(&ws.characters_md());
    let _guard = lock.lock().unwrap_or_else(|e| e.into_inner());
    let mut chars = load(ws);
    let Some(from_pos) = chars.iter().position(|c| c.id == from_id) else {
        return Ok(false);
    };
    let Some(into_pos) = chars.iter().position(|c| c.id == into_id) else {
        return Ok(false);
    };
    let from = chars.remove(from_pos);
    // `remove` shifts later indices left; adjusting the pre-removal lookup
    // keeps this total without a second search that could fail.
    let into_idx = if from_pos < into_pos {
        into_pos - 1
    } else {
        into_pos
    };
    {
        let into = &mut chars[into_idx];
        fill_from(into, &from);
        record_alias(into, &from.jp_name);
        for a in &from.aliases {
            record_alias(into, a);
        }
        union_relationships(&mut into.relationships, from.relationships.clone());
    }

    // Repoint inbound references, then drop self-loops and duplicates everywhere.
    for c in chars.iter_mut() {
        for r in c.relationships.iter_mut() {
            if r.target_id == from_id {
                r.target_id = into_id.to_string();
            }
        }
        dedup_relationships(c);
    }

    save_inner(ws, chars, &[from_id], &[])?;
    Ok(true)
}

/// Mark speculative characters derived from an older digest/bible version as
/// [`Provenance::Veraltet`]. Returns the number of entries changed; writes
/// atomically through the existing character save path only when needed.
pub fn invalidate_stale(ws: &Workspace, current_version: &str) -> std::io::Result<usize> {
    let volume = ws.volume_number();
    let lock = lexicon_lock::lock_for(&ws.characters_md());
    let _guard = lock.lock().unwrap_or_else(|e| e.into_inner());
    let mut chars = load(ws);
    let mut invalidated = 0usize;
    for character in &mut chars {
        if character
            .memory
            .invalidate_if_stale(current_version, volume)
        {
            invalidated += 1;
        }
    }
    if invalidated > 0 {
        save(ws, chars)?;
    }
    Ok(invalidated)
}

/// Remove the character with the given `id`. No-op if absent.
pub fn remove(ws: &Workspace, id: &str) -> std::io::Result<()> {
    let lock = lexicon_lock::lock_for(&ws.characters_md());
    let _guard = lock.lock().unwrap_or_else(|e| e.into_inner());
    let mut chars = load(ws);
    let before = chars.len();
    chars.retain(|c| c.id != id);
    if chars.len() == before {
        return Ok(());
    }
    save_inner(ws, chars, &[id], &[])
}

/// Query by case/whitespace-insensitive substring `query` (id/jp_name/translated_name/
/// romaji/aliases) and/or `id`; both absent (or blank — LLM callers routinely send
/// `""` for params they don't use) returns all. An `id` with no exact hit degrades
/// to a name needle, since models often put the surface name in `id`.
pub fn get(ws: &Workspace, query: Option<&str>, id: Option<&str>) -> Vec<Character> {
    get_in(&load(ws), query, id)
}

/// Slice variant of [`get`] for callers that already hold the roster (e.g. the
/// per-chapter context snapshot): identical matching, no file read.
pub fn get_in(chars: &[Character], query: Option<&str>, id: Option<&str>) -> Vec<Character> {
    let id = id.map(str::trim).filter(|s| !s.is_empty());
    let q = query.map(str::trim).filter(|s| !s.is_empty());

    if let Some(want) = id {
        let exact: Vec<Character> = chars.iter().filter(|c| c.id == want).cloned().collect();
        if !exact.is_empty() {
            return exact;
        }
    }

    let needles: Vec<&str> = id.into_iter().chain(q).collect();
    if needles.is_empty() {
        return chars.to_vec();
    }
    chars
        .iter()
        .filter(|c| needles.iter().any(|n| character_matches(c, n)))
        .cloned()
        .collect()
}

fn character_matches(c: &Character, needle: &str) -> bool {
    // Strip spaces/separators on both sides so "桐島 朱夏" finds "桐島朱夏".
    let norm_needle = norm_name(needle).to_lowercase();
    if norm_needle.is_empty() {
        return false;
    }
    let mut hay = vec![
        norm_name(&c.id).to_lowercase(),
        norm_name(&c.jp_name).to_lowercase(),
        norm_name(&c.translated_name).to_lowercase(),
        norm_name(c.romaji.as_deref().unwrap_or("")).to_lowercase(),
    ];
    hay.extend(c.aliases.iter().map(|a| norm_name(a).to_lowercase()));
    hay.extend(c.also_called.iter().flat_map(|a| {
        [
            norm_name(&a.jp).to_lowercase(),
            norm_name(&a.translated_name).to_lowercase(),
        ]
    }));
    if hay.iter().any(|h| contains_either(h, &norm_needle)) {
        return true;
    }

    // Reading channel: the Orchestrator searches "by reading", which arrives as
    // kana (ノノカ) and can never substring-match kanji — bridge it through the
    // romaji field (and kana names/aliases) instead.
    let needle_reading = crate::workspace::kana::kana_to_romaji(needle)
        .map(|r| norm_romaji(&r))
        .unwrap_or_else(|| norm_romaji(needle));
    if needle_reading.is_empty() {
        return false;
    }
    let mut readings: Vec<String> = vec![norm_romaji(c.romaji.as_deref().unwrap_or(""))];
    readings.extend(
        std::iter::once(c.jp_name.as_str())
            .chain(c.aliases.iter().map(String::as_str))
            .filter_map(crate::workspace::kana::kana_to_romaji)
            .map(|r| norm_romaji(&r)),
    );
    readings.iter().any(|h| contains_either(h, &needle_reading))
}

#[cfg(test)]
mod tests;
