//! Workspace path resolver: binds a project root to one active volume (`Vol_NN`).
//! Root holds shared metadata (CHARACTERS/GLOSSARY/STYLE/PROJECT.md); the volume
//! dir holds VOLUME.md, raw/, translated/.

use std::path::PathBuf;

pub mod domain;
pub mod io;

pub(crate) use domain::kana;
pub use domain::{characters, consistency, glossary, style, volume, volume_bible};
pub use io::{
    backlog, consistency_scan, refine_session, sample, scaffold, scan, session, translation,
};

/// Resolves every path shoya touches for a single project + active volume.
#[derive(Debug, Clone)]
pub struct Workspace {
    /// Absolute (or CWD-relative) path to the project directory.
    pub root: PathBuf,
    /// Absolute path to the active volume directory (`<root>/Vol_NN`).
    pub vol_dir: PathBuf,
}

impl Workspace {
    /// Build a workspace for `root` with `vol_number` as the active volume.
    /// `vol_dir = root / "Vol_{vol_number:02}"`.
    pub fn new(root: PathBuf, vol_number: u32) -> Self {
        let vol_dir = root.join(format!("Vol_{:02}", vol_number));
        Self { root, vol_dir }
    }

    /// 1-based volume number parsed from the active `Vol_NN` directory name
    /// (defaults to 1 for non-standard paths). Single home for the parsing
    /// `PipelineCtx::vol_number` and `volume_bible::current_memory_version` use.
    pub fn volume_number(&self) -> u32 {
        self.vol_dir
            .file_name()
            .and_then(|s| s.to_str())
            .and_then(|name| name.strip_prefix("Vol_"))
            .and_then(|digits| digits.trim_start_matches('0').parse::<u32>().ok())
            .unwrap_or(1)
    }

    /// The project's target language from PROJECT.md (W3): domain writers
    /// that re-render artifact bodies (CHARACTERS/GLOSSARY/VOLUME) resolve
    /// their labels from it. A missing PROJECT.md (bare/legacy test
    /// workspaces) reads as Thai, matching the pre-W3 hardcoded bodies;
    /// an existing file's stored language always wins.
    pub fn target_language(&self) -> crate::model::TargetLanguage {
        io::scaffold::read_target_language_or_thai(&self.root)
    }

    /// `<root>/CHARACTERS.md`
    pub fn characters_md(&self) -> PathBuf {
        self.root.join("CHARACTERS.md")
    }

    /// `<root>/GLOSSARY.md`
    pub fn glossary_md(&self) -> PathBuf {
        self.root.join("GLOSSARY.md")
    }

    /// `<root>/STYLE.md`
    pub fn style_md(&self) -> PathBuf {
        self.root.join("STYLE.md")
    }

    /// `<root>/PROJECT.md`
    pub fn project_md(&self) -> PathBuf {
        self.root.join("PROJECT.md")
    }

    /// `<vol_dir>/VOLUME.md`
    pub fn volume_md(&self) -> PathBuf {
        self.vol_dir.join("VOLUME.md")
    }

    /// `<vol_dir>/class-cache.json` — persisted union classification
    /// verdicts (W4 restart cache; corrupt/foreign files read as misses).
    pub fn class_cache(&self) -> PathBuf {
        self.vol_dir.join("class-cache.json")
    }

    /// `<root>/images`
    pub fn images_dir(&self) -> PathBuf {
        self.root.join("images")
    }

    /// `<vol_dir>/raw/ch_{ch:03}.md`
    pub fn raw(&self, ch: u32) -> PathBuf {
        self.vol_dir.join("raw").join(format!("ch_{:03}.md", ch))
    }

    /// `<vol_dir>/translated/ch_{ch:03}.md`
    pub fn translated(&self, ch: u32) -> PathBuf {
        self.vol_dir
            .join("translated")
            .join(format!("ch_{:03}.md", ch))
    }

    /// `<vol_dir>/reruns/ch_{ch:03}` — archived prior translations of a chapter,
    /// kept for rerun comparison. A sibling of `raw/`/`translated/`, so it is never
    /// mistaken for a chapter source by `scan` (which globs only `raw/`).
    pub fn reruns_dir(&self, ch: u32) -> PathBuf {
        self.vol_dir.join("reruns").join(format!("ch_{:03}", ch))
    }

    /// Resolve a volume-relative path (e.g. a `ChapterRun.archived` value) to an
    /// absolute path under this volume.
    pub fn vol_rel(&self, rel: &str) -> PathBuf {
        self.vol_dir.join(rel)
    }
}

/// Slugify into a filesystem-safe ascii slug (lowercased, non-`[a-z0-9]` → `-`,
/// collapsed/trimmed). Non-ascii becomes separators, so a pure-Japanese title
/// yields `""`; callers must fall back to another id source then.
pub fn slugify(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut prev_dash = false;
    for ch in s.chars() {
        let mapped: Option<char> = if ch.is_ascii_alphanumeric() {
            Some(ch.to_ascii_lowercase())
        } else {
            None
        };
        match mapped {
            Some(c) => {
                out.push(c);
                prev_dash = false;
            }
            None => {
                if !prev_dash && !out.is_empty() {
                    out.push('-');
                    prev_dash = true;
                }
            }
        }
    }
    while out.ends_with('-') {
        out.pop();
    }
    out
}
