//! Orchestrator tool JSON Schema (`orchestrator_tools`).

use serde_json::json;

/// The OpenAI-style `tools` array advertised to the Orchestrator (strict JSON Schema).
pub fn orchestrator_tools() -> serde_json::Value {
    json!([
        {
            "type": "function",
            "function": {
                "name": "upsert_character",
                "description": "Create or update a character in CHARACTERS.md. Use whenever a new character appears or an existing character's name, gender, honorific, speech style, or relationships change. To avoid duplicates, prefer the FULL name (surname + given name) as jp_name and list shorter/variant surface forms in `aliases` — always including the bare given name for a first+surname person; call get_character first to check whether the character already exists.",
                "parameters": {
                    "type": "object",
                    "additionalProperties": false,
                    "required": ["jp_name", "translated_name"],
                    "properties": {
                        "id": {"type": "string", "description": "Stable slug; if omitted it is derived from jp_name."},
                        "jp_name": {"type": "string", "description": "Japanese name as written in the source."},
                        "translated_name": {"type": "string", "description": "Canonical target-language rendering."},
                        "romaji": {"type": "string"},
                        "gender": {"type": "string", "enum": ["male", "female", "nonbinary", "unknown"]},
                        "honorific": {"type": "string", "description": "Honorific or suffix convention, e.g. さん / -kun."},
                        "speech_style": {"type": "string", "description": "Register / pronoun usage notes for dialogue."},
                        "relationships": {
                            "type": "array",
                            "items": {
                                "type": "object",
                                "additionalProperties": false,
                                "required": ["target_id", "relation"],
                                "properties": {
                                    "target_id": {"type": "string"},
                                    "relation": {"type": "string"}
                                }
                            }
                        },
                        "aliases": {"type": "array", "items": {"type": "string"}, "description": "Alternate JP surface forms of this same character that share one target rendering; for a first+surname jp_name always include the bare given name."},
                        "also_called": {
                            "type": "array",
                            "description": "Distinct names used to address this person, each with its own target rendering; unlike aliases, these are different visible names/titles.",
                            "items": {
                                "type": "object",
                                "additionalProperties": false,
                                "required": ["jp", "translated_name"],
                                "properties": {
                                    "jp": {"type": "string", "description": "The JP name/form as spoken."},
                                    "translated_name": {"type": "string", "description": "Fixed target-language rendering for this form."},
                                    "by": {"type": "string", "description": "Who calls them this (character name or role), optional."}
                                }
                            }
                        },
                        "notes": {"type": "string"},
                        "first_seen_chapter": {"type": "integer"}
                    }
                }
            }
        },
        {
            "type": "function",
            "function": {
                "name": "merge_character",
                "description": "Consolidate two CHARACTERS.md entries that are the SAME person (e.g. a bare given name recorded separately from the full name, or the same character under different kanji). Keeps `into_id` as canonical, folds the other entry's fields/relationships in, records its name forms as aliases, repoints references, and removes `from_id`. Use this when get_character or an upsert result shows duplicate entries for one character.",
                "parameters": {
                    "type": "object",
                    "additionalProperties": false,
                    "required": ["from_id", "into_id"],
                    "properties": {
                        "from_id": {"type": "string", "description": "Id of the duplicate entry to remove."},
                        "into_id": {"type": "string", "description": "Id of the surviving canonical entry (prefer the one with the fuller name)."}
                    }
                }
            }
        },
        {
            "type": "function",
            "function": {
                "name": "upsert_glossary_term",
                "description": "Create or update a glossary term in GLOSSARY.md (skills, places, organizations, items, titles, concepts, sound effects). Existing controlled/protected terms (hard_locked, forbidden, context_dependent, or protected=true) will not be overwritten by automatic Orchestrator updates. Never use this for a bare word that only appears right after a title/address (e.g. the trailing word of a Title + Name form) — that is a person, file the full Title + Name via upsert_character.",
                "parameters": {
                    "type": "object",
                    "additionalProperties": false,
                    "required": ["jp_term", "translated_term"],
                    "properties": {
                        "jp_term": {"type": "string"},
                        "translated_term": {"type": "string"},
                        "romaji": {"type": "string"},
                        "category": {"type": "string", "enum": ["skill", "place", "org", "item", "title", "concept", "sfx", "other"]},
                        "gloss": {"type": "string", "description": "Short clarifying note about meaning or usage."},
                        "policy": {"type": "string", "enum": ["hard_locked", "preferred", "forbidden", "context_dependent"], "description": "Terminology policy. Use preferred for normal discoveries; hard_locked/forbidden/context_dependent are human controls and block automatic overwrites."},
                        "forbidden_translations": {"type": "array", "items": {"type": "string"}, "description": "Target-language renderings that must not be used."},
                        "context_rule": {"type": "string", "description": "Rule for context_dependent terms (when to use each rendering)."},
                        "protected": {"type": "boolean", "description": "Back-compat human protection flag; protected existing terms cannot be automatically overwritten."},
                        "do_not_translate": {"type": "boolean", "description": "True to keep the term verbatim / romanized."},
                        "first_seen_chapter": {"type": "integer"}
                    }
                }
            }
        },
        {
            "type": "function",
            "function": {
                "name": "update_volume_recap",
                "description": "Update VOLUME.md: set this chapter's one-line summary and/or the running cross-chapter recap.",
                "parameters": {
                    "type": "object",
                    "additionalProperties": false,
                    "required": ["chapter"],
                    "properties": {
                        "chapter": {"type": "integer"},
                        "chapter_summary": {"type": "string", "description": "One-line summary for this chapter."},
                        "running_recap": {"type": "string", "description": "Updated cross-chapter running recap."}
                    }
                }
            }
        },
        {
            "type": "function",
            "function": {
                "name": "append_translation",
                "description": "Append approved target-language text to translated/ch_NNN.md. The app normally appends deterministically; this is an idempotent secondary path.",
                "parameters": {
                    "type": "object",
                    "additionalProperties": false,
                    "required": ["chapter", "chunk_index", "translated_text"],
                    "properties": {
                        "chapter": {"type": "integer"},
                        "chunk_index": {"type": "integer"},
                        "translated_text": {"type": "string"}
                    }
                }
            }
        },
        {
            "type": "function",
            "function": {
                "name": "flag_continuity_note",
                "description": "Record a continuity observation in VOLUME.md (name/gender drift, term inconsistency, plot or tone concern).",
                "parameters": {
                    "type": "object",
                    "additionalProperties": false,
                    "required": ["severity", "note"],
                    "properties": {
                        "severity": {"type": "string", "enum": ["info", "warning", "conflict"]},
                        "note": {"type": "string"},
                        "chapter": {"type": "integer"},
                        "kind": {"type": "string", "enum": ["name", "gender", "term", "plot", "tone", "other"]}
                    }
                }
            }
        },
        {
            "type": "function",
            "function": {
                "name": "get_glossary",
                "description": "Read glossary terms, optionally filtered by query/category/policy/protected_only, before inventing terms. Query matches Japanese, target, romaji, and kana forms.",
                "parameters": {
                    "type": "object",
                    "additionalProperties": false,
                    "required": [],
                    "properties": {
                        "query": {"type": "string"},
                        "category": {"type": "string", "enum": ["skill", "place", "org", "item", "title", "concept", "sfx", "other"]},
                        "policy": {"type": "string", "enum": ["hard_locked", "preferred", "forbidden", "context_dependent"]},
                        "protected_only": {"type": "boolean", "description": "True to return only terms that block automatic overwrite (hard locked, forbidden, context dependent, or protected)."},
                        "limit": {"type": "integer"}
                    }
                }
            }
        },
        {
            "type": "function",
            "function": {
                "name": "get_character",
                "description": "Read characters from CHARACTERS.md, optionally filtered by query or id, to confirm an existing character before adding a duplicate. The query matches names, aliases, romaji, and kana readings (e.g. ノノカ finds 乃々香/Nonoka), in either direction (朱夏ちゃん finds 朱夏); omit both parameters to list the whole roster.",
                "parameters": {
                    "type": "object",
                    "additionalProperties": false,
                    "required": [],
                    "properties": {
                        "query": {"type": "string"},
                        "id": {"type": "string"}
                    }
                }
            }
        }
    ])
}
