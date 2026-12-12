//! Refine tool schema (from refine.rs; unchanged).

use serde_json::json;

pub fn refine_tools_schema() -> serde_json::Value {
    json!([
        {"type":"function","function":{
            "name":"list_volumes",
            "description":"List every volume in the project with its label and chapter count. Call this first to learn the project's structure.",
            "parameters":{"type":"object","additionalProperties":false,"properties":{}}
        }},
        {"type":"function","function":{
            "name":"list_chapters",
            "description":"List a volume's chapters with number, title, kind, status, and chunk progress.",
            "parameters":{"type":"object","additionalProperties":false,"required":["vol"],
                "properties":{"vol":{"type":"integer"}}}
        }},
        {"type":"function","function":{
            "name":"read_chapter",
            "description":"Read a chapter's Japanese source and/or current target-language translation (prose only). The translation is returned with `N│ ` line-number prefixes and a total line count; long chapters are windowed (use offset/limit to page). NEVER copy the `N│ ` prefix into an edit.",
            "parameters":{"type":"object","additionalProperties":false,"required":["ch"],
                "properties":{
                    "vol":{"type":"integer","description":"Volume number; defaults to the active volume."},
                    "ch":{"type":"integer"},
                    "include_jp":{"type":"boolean","description":"Include the Japanese source (default true)."},
                    "include_translation":{"type":"boolean","description":"Include the target-language translation (default true)."},
                    "offset":{"type":"integer","description":"1-based first translated line to return (default 1)."},
                    "limit":{"type":"integer","description":"Max translated lines to return (default 400)."}
                }}
        }},
        {"type":"function","function":{
            "name":"grep_chapter",
            "description":"Find a substring inside one chapter and return matching lines with line numbers. Searches the target-language translation by default.",
            "parameters":{"type":"object","additionalProperties":false,"required":["ch","query"],
                "properties":{
                    "vol":{"type":"integer"},
                    "ch":{"type":"integer"},
                    "query":{"type":"string"},
                    "side":{"type":"string","enum":["translation","jp","both"],"description":"Which text to search (default translation)."},
                    "ignore_case":{"type":"boolean","description":"Case-insensitive match (default true)."}
                }}
        }},
        {"type":"function","function":{
            "name":"read_meta",
            "description":"Read the project/volume metadata you can edit: style notes, the running recap, the synopsis, chapter summaries, continuity notes, and the project title. Use before editing any of them.",
            "parameters":{"type":"object","additionalProperties":false,
                "properties":{
                    "vol":{"type":"integer"},
                    "kind":{"type":"string","enum":["all","style","recap","synopsis","summaries","notes","project"],"description":"What to read (default all)."}
                }}
        }},
        {"type":"function","function":{
            "name":"list_flagged_chunks",
            "description":"List chunks still flagged [REVIEW NEEDED] (auto-translation that did not pass QA) with the reviewer's reason, for a chapter, a volume, or the whole project. Use to find exactly what needs fixing, then edit_chapter or refine_chapter_with_feedback those spots.",
            "parameters":{"type":"object","additionalProperties":false,
                "properties":{
                    "vol":{"type":"integer","description":"Restrict to one volume; omit for the whole project."},
                    "ch":{"type":"integer","description":"Restrict to one chapter (uses vol, else the active volume)."}
                }}
        }},
        {"type":"function","function":{
            "name":"update_plan",
            "description":"Record your working plan as a short checklist the user sees live. Call it for any multi-step or multi-chapter task, then call it again to update status as you progress: keep exactly one step in_progress, flip finished steps to completed, and add steps you discover. Each call REPLACES the whole list; pass an empty steps array to clear it when done. Skip it for a single trivial edit.",
            "parameters":{"type":"object","additionalProperties":false,"required":["steps"],
                "properties":{
                    "steps":{"type":"array","items":{"type":"object","additionalProperties":false,
                        "required":["step"],
                        "properties":{
                            "step":{"type":"string"},
                            "status":{"type":"string","enum":["pending","in_progress","completed"]}
                        }}}
                }}
        }},
        {"type":"function","function":{
            "name":"read_lexicon",
            "description":"Read characters and/or glossary terms, optionally filtered by a query. Use to check existing names/terminology before editing.",
            "parameters":{"type":"object","additionalProperties":false,
                "properties":{
                    "vol":{"type":"integer"},
                    "query":{"type":"string"},
                    "kind":{"type":"string","enum":["characters","glossary","both"]}
                }}
        }},
        {"type":"function","function":{
            "name":"search_project",
            "description":"Search the target-language translation of every chapter (or one volume) for a substring; returns matching chapters with snippets.",
            "parameters":{"type":"object","additionalProperties":false,"required":["query"],
                "properties":{
                    "query":{"type":"string"},
                    "vol":{"type":"integer","description":"Restrict to one volume; omit to search the whole project."}
                }}
        }},
        {"type":"function","function":{
            "name":"upsert_character",
            "description":"Create or update a character in CHARACTERS.md (cross-volume; pass vol for the volume whose lexicon to edit).",
            "parameters":{"type":"object","additionalProperties":false,"required":["jp_name","translated_name"],
                "properties":{
                    "vol":{"type":"integer"},
                    "id":{"type":"string"},
                    "jp_name":{"type":"string"},
                    "translated_name":{"type":"string"},
                    "romaji":{"type":"string"},
                    "gender":{"type":"string","enum":["male","female","nonbinary","unknown"]},
                    "honorific":{"type":"string"},
                    "speech_style":{"type":"string"},
                    "relationships":{"type":"array","items":{"type":"object","additionalProperties":false,
                        "required":["target_id","relation"],
                        "properties":{"target_id":{"type":"string"},"relation":{"type":"string"}}}},
                    "aliases":{"type":"array","items":{"type":"string"},"description":"Variant JP spellings of the SAME name that share one target rendering."},
                    "also_called":{"type":"array","description":"Distinct names others use for this character, each with its own target rendering.","items":{"type":"object","additionalProperties":false,"required":["jp","translated_name"],"properties":{"jp":{"type":"string"},"translated_name":{"type":"string"},"by":{"type":"string"}}}},
                    "notes":{"type":"string"},
                    "first_seen_chapter":{"type":"integer"}
                }}
        }},
        {"type":"function","function":{
            "name":"merge_character",
            "description":"Merge two CHARACTERS.md entries that are the same person; keeps into_id, removes from_id.",
            "parameters":{"type":"object","additionalProperties":false,"required":["from_id","into_id"],
                "properties":{"vol":{"type":"integer"},"from_id":{"type":"string"},"into_id":{"type":"string"}}}
        }},
        {"type":"function","function":{
            "name":"remove_character",
            "description":"Remove a character from CHARACTERS.md by id.",
            "parameters":{"type":"object","additionalProperties":false,"required":["id"],
                "properties":{"vol":{"type":"integer"},"id":{"type":"string"}}}
        }},
        {"type":"function","function":{
            "name":"upsert_glossary_term",
            "description":"Create or update a glossary term in GLOSSARY.md. The refine agent is human-directed, so this overwrites existing terms (echo what changed).",
            "parameters":{"type":"object","additionalProperties":false,"required":["jp_term","translated_term"],
                "properties":{
                    "vol":{"type":"integer"},
                    "jp_term":{"type":"string"},
                    "translated_term":{"type":"string"},
                    "romaji":{"type":"string"},
                    "category":{"type":"string","enum":["skill","place","org","item","title","concept","sfx","other"]},
                    "gloss":{"type":"string"},
                    "policy":{"type":"string","enum":["hard_locked","preferred","forbidden","context_dependent"]},
                    "forbidden_translations":{"type":"array","items":{"type":"string"}},
                    "context_rule":{"type":"string"},
                    "do_not_translate":{"type":"boolean"},
                    "first_seen_chapter":{"type":"integer"}
                }}
        }},
        {"type":"function","function":{
            "name":"remove_glossary_term",
            "description":"Remove a glossary term from GLOSSARY.md by its Japanese form.",
            "parameters":{"type":"object","additionalProperties":false,"required":["jp_term"],
                "properties":{"vol":{"type":"integer"},"jp_term":{"type":"string"}}}
        }},
        {"type":"function","function":{
            "name":"set_recap",
            "description":"Set the volume's running cross-chapter recap in VOLUME.md.",
            "parameters":{"type":"object","additionalProperties":false,"required":["recap"],
                "properties":{"vol":{"type":"integer"},"recap":{"type":"string"}}}
        }},
        {"type":"function","function":{
            "name":"set_chapter_summary",
            "description":"Set a chapter's one-line summary in VOLUME.md.",
            "parameters":{"type":"object","additionalProperties":false,"required":["chapter","summary"],
                "properties":{"vol":{"type":"integer"},"chapter":{"type":"integer"},"summary":{"type":"string"}}}
        }},
        {"type":"function","function":{
            "name":"set_synopsis",
            "description":"Set the volume synopsis, optionally retaining the raw source.",
            "parameters":{"type":"object","additionalProperties":false,"required":["translated_synopsis"],
                "properties":{"vol":{"type":"integer"},"raw":{"type":"string"},"translated_synopsis":{"type":"string"}}}
        }},
        {"type":"function","function":{
            "name":"append_style_note",
            "description":"Append a translation-style note (tone, register, conventions) to STYLE.md.",
            "parameters":{"type":"object","additionalProperties":false,"required":["note"],
                "properties":{"vol":{"type":"integer"},"note":{"type":"string"}}}
        }},
        {"type":"function","function":{
            "name":"add_style_example",
            "description":"Add a Japanese→target-language exemplar pair.",
            "parameters":{"type":"object","additionalProperties":false,"required":["jp","translated_text"],
                "properties":{"vol":{"type":"integer"},"jp":{"type":"string"},"translated_text":{"type":"string"},"note":{"type":"string"}}}
        }},
        {"type":"function","function":{
            "name":"add_continuity_note",
            "description":"Record a continuity observation in VOLUME.md (name/gender drift, term inconsistency, plot or tone concern) for later reference — without changing chapter text.",
            "parameters":{"type":"object","additionalProperties":false,"required":["severity","note"],
                "properties":{
                    "vol":{"type":"integer"},
                    "severity":{"type":"string","enum":["info","warning","conflict"]},
                    "note":{"type":"string"},
                    "chapter":{"type":"integer"},
                    "kind":{"type":"string","enum":["name","gender","term","plot","tone","other"]}
                }}
        }},
        {"type":"function","function":{
            "name":"replace_chapter_text",
            "description":"Replace a chapter's ENTIRE target-language translation with new_text. The prior version is archived first. Use for a full rewrite; for a small edit prefer edit_chapter.",
            "parameters":{"type":"object","additionalProperties":false,"required":["ch","new_text"],
                "properties":{"vol":{"type":"integer"},"ch":{"type":"integer"},"new_text":{"type":"string"}}}
        }},
        {"type":"function","function":{
            "name":"edit_chapter",
            "description":"Surgically replace an exact snippet of a chapter's target-language translation. `old` must match exactly without the `N│ ` prefix and be unique unless replace_all=true. The prior version is archived first.",
            "parameters":{"type":"object","additionalProperties":false,"required":["ch","old","new"],
                "properties":{
                    "vol":{"type":"integer"},"ch":{"type":"integer"},
                    "old":{"type":"string","description":"Exact text to replace."},
                    "new":{"type":"string","description":"Replacement text."},
                    "replace_all":{"type":"boolean","description":"Replace every occurrence (default: require a unique match)."}
                }}
        }},
        {"type":"function","function":{
            "name":"multi_edit_chapter",
            "description":"Apply several exact edits to one chapter's target-language translation atomically. Each `old` must match; if any edit fails, nothing is written.",
            "parameters":{"type":"object","additionalProperties":false,"required":["ch","edits"],
                "properties":{
                    "vol":{"type":"integer"},"ch":{"type":"integer"},
                    "edits":{"type":"array","items":{"type":"object","additionalProperties":false,
                        "required":["old","new"],
                        "properties":{
                            "old":{"type":"string"},"new":{"type":"string"},
                            "replace_all":{"type":"boolean"}
                        }}}
                }}
        }},
        {"type":"function","function":{
            "name":"replace_across_project",
            "description":"Project-wide consistency fix: replace an exact target-language string in every chapter (or one volume). Preview with dry_run=true, then update matching glossary/character metadata after applying.",
            "parameters":{"type":"object","additionalProperties":false,"required":["find","replace"],
                "properties":{
                    "vol":{"type":"integer","description":"Restrict to one volume; omit for the whole project."},
                    "find":{"type":"string"},"replace":{"type":"string"},
                    "dry_run":{"type":"boolean","description":"Preview match counts only; write nothing (default false)."}
                }}
        }},
        {"type":"function","function":{
            "name":"retranslate_chapter",
            "description":"Re-run the full Translator→Reviewer pipeline on whole chapters (a fresh, high-quality regeneration). Use this for 'redo this chapter properly'; for a small targeted fix prefer edit_chapter. The current translation is archived first.",
            "parameters":{"type":"object","additionalProperties":false,"required":["chapters"],
                "properties":{
                    "vol":{"type":"integer"},
                    "chapters":{"type":"array","items":{"type":"integer"}}
                }}
        }},
        {"type":"function","function":{
            "name":"refine_chapter_with_feedback",
            "description":"Re-translate one chapter through the pipeline, first recording your feedback as a style note so the new translation follows it. Use when the user wants a chapter redone a specific way.",
            "parameters":{"type":"object","additionalProperties":false,"required":["ch","feedback"],
                "properties":{
                    "vol":{"type":"integer"},"ch":{"type":"integer"},"feedback":{"type":"string"}
                }}
        }},
        {"type":"function","function":{
            "name":"task",
            "description":"Spawn a focused sub-agent to carry out a self-contained chunk of work (e.g. \"normalize every honorific in volume 2\") using the same project tools, then report back. Use for large or parallelizable sub-tasks so the current thread stays focused. Multiple task calls in the same assistant turn run in parallel; use disjoint scopes. Pick the narrowest `role` that can finish the job: a role it was not given is a tool it cannot call, which is what stops a survey from turning into an edit. Sub-agents may delegate smaller self-contained work to their own sub-agents; nesting is bounded by the app.",
            "parameters":{"type":"object","additionalProperties":false,"required":["description"],
                "properties":{
                    "description":{"type":"string","description":"The complete, self-contained task for the sub-agent."},
                    "scope":{"type":"string","description":"Optional scope hint, e.g. a volume or chapter range."},
                    "role":{"type":"string","enum":["explore","editor","lexicon","general"],"description":"What the sub-agent is allowed to do. `explore` reads, searches and reports but cannot change anything; `editor` also rewrites chapter prose; `lexicon` also maintains characters, glossary, style notes and recaps; `general` (the default) has everything and may delegate further."},
                    "background":{"type":"boolean","description":"Return a sub-agent id immediately instead of its report, leaving it to run while you carry on. Collect it later with subagent_output — a background sub-agent you never collect is work the user never hears about. Use it when you have something useful to do meanwhile; leave it false when the next thing you do depends on the answer."}
                }}
        }},
        {"type":"function","function":{
            "name":"subagent_output",
            "description":"Collect the reports of sub-agents started with `background: true`. Pass timeout_ms 0 for an immediate snapshot of who has finished, or a positive value to wait for them (capped at one hour). Collect every background sub-agent before you finish your turn.",
            "parameters":{"type":"object","additionalProperties":false,"required":["ids"],
                "properties":{
                    "ids":{"type":"array","items":{"type":"string"},"description":"Sub-agent ids returned by background task calls; at most 20."},
                    "timeout_ms":{"type":"integer","description":"0 for a non-blocking snapshot, otherwise how long to wait in milliseconds."}
                }}
        }},
        {"type":"function","function":{
            "name":"cancel_subagent",
            "description":"Stop a running sub-agent. It stops at its next round boundary and keeps a resumable checkpoint, so anything it already wrote to disk stays written and the rest can be picked up later with resume_subagent. Use it when a delegated task turns out to be wrong, redundant, or no longer wanted.",
            "parameters":{"type":"object","additionalProperties":false,"required":["id"],
                "properties":{"id":{"type":"string","description":"The sub-agent id."}}}
        }},
        {"type":"function","function":{
            "name":"message_subagent",
            "description":"Send a message to a running sub-agent, or upward to your own parent with the id \"parent\". Use it to redirect a child heading the wrong way, to add a requirement it should also satisfy, or to report something the parent needs before you finish. `delivery` is `steer` (default: the child sees it at its next round), `queue` (held until the child would otherwise finish, turning \"done\" into \"now also do this\"), or `interject` (abandons the model call already in flight so the child sees it immediately).",
            "parameters":{"type":"object","additionalProperties":false,"required":["id","message"],
                "properties":{
                    "id":{"type":"string","description":"A sub-agent id, or \"parent\"."},
                    "message":{"type":"string","description":"What to tell it."},
                    "delivery":{"type":"string","enum":["steer","queue","interject"]}
                }}
        }},
        {"type":"function","function":{
            "name":"list_interrupted_subagents",
            "description":"List durable checkpoints for sub-agents interrupted by user cancellation, process exit, power loss, or provider failure. Use before resume_subagent when the user asks to continue previous delegated work.",
            "parameters":{"type":"object","additionalProperties":false,"properties":{}}
        }},
        {"type":"function","function":{
            "name":"resume_subagent",
            "description":"Resume an interrupted sub-agent checkpoint by id, preserving its accumulated messages and tool results. Use after list_interrupted_subagents or when the user asks to continue a specific saved sub-agent.",
            "parameters":{"type":"object","additionalProperties":false,"required":["id"],
                "properties":{"id":{"type":"string","description":"Checkpoint id returned by list_interrupted_subagents."}}}
        }},
        {"type":"function","function":{
            "name":"ask_user",
            "description":"Ask the user one or more questions and wait for their answers, when a decision is genuinely theirs to make and you cannot resolve it from the project or sensible defaults (e.g. choosing between two valid Thai renderings, or confirming a risky bulk change). Put EVERY related question in ONE call via `questions` — they are shown together as a single card the user moves through, so asking one at a time costs them a round trip each. `options` are offered as choices; the user can always type something else instead, so offering options never narrows the answer. Set `multiple` when several answers may apply. Use sparingly — prefer acting on a reasonable default and saying so.",
            "parameters":{"type":"object","additionalProperties":false,
                "properties":{
                    "questions":{"type":"array","description":"The questions to put to the user, asked together.","items":{
                        "type":"object","additionalProperties":false,"required":["question"],
                        "properties":{
                            "question":{"type":"string","description":"The question to put to the user."},
                            "options":{"type":"array","items":{"type":"string"},"description":"Offered choices; the user may still answer freely."},
                            "multiple":{"type":"boolean","description":"Several of the options may apply."}
                        }}},
                    "question":{"type":"string","description":"Shorthand for a single question; ignored when `questions` is given."},
                    "options":{"type":"array","items":{"type":"string"},"description":"Offered choices for the shorthand form."}
                }}
        }}
    ])
}
