//! Active-install layout reconciliation for self-update.
//!
//! A release archive ships only the `shoya` binary, so replacing the running
//! executable alone leaves the rest of the installation behind: a copied
//! `sha` launcher in the prefix still routes `sha web` the old way, a stale
//! checkout binary can shadow the updated prefix binary (the `sha` script
//! prefers `$ROOT/target/release/shoya`), and pre-Item-86 Streamlit
//! artifacts (`web_ui/` + venv, the `web-ui/` duplicate, the `.shoya-tag`
//! pin, the per-tag provisioned copy under the data dir) survive forever.
//! `reconcile` brings every location the user actually launches from up to
//! the same state: all discovered `shoya` binaries get the new build,
//! copied (non-symlink) `sha` launchers are refreshed from the embedded
//! current launcher, and program-owned legacy artifacts are removed.
//! User data (`~/.config/honya`, bookshelf projects) is never touched:
//! pruning is limited to exact legacy names in install dirs, behind
//! marker checks, and skipped for the config dir itself.
//!
//! Upgrades that bypass `shoya update` (an old updater pushing this binary,
//! a tarball, a cargo build) never run that code, so the first start of a
//! new binary runs `reconcile_startup`: a cheap stat-only scan that only
//! acts when it finds legacy artifacts, a stale copied launcher, or a
//! stale sibling binary. Manual `shoya update` remains unconditional.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};

use super::install_launcher;
use super::update;

/// What a reconcile changed, for reporting (manual `shoya update`).
#[derive(Debug, Default)]
pub struct LayoutReport {
    /// Install dirs considered (exe dir, checkout root, PATH/sha roots).
    pub install_dirs: Vec<PathBuf>,
    /// `shoya` binaries replaced with the new build (incl. the running exe
    /// when it was not already the source).
    pub updated_binaries: Vec<PathBuf>,
    /// Copied `sha` launchers rewritten with the current embedded launcher.
    pub refreshed_launchers: Vec<PathBuf>,
    /// Legacy artifacts removed (paths).
    pub removed_legacy: Vec<PathBuf>,
}

impl LayoutReport {
    /// Nothing was changed: every discovered install location already held
    /// the current binary/launcher and no legacy artifacts were present.
    pub fn is_clean(&self) -> bool {
        self.updated_binaries.is_empty()
            && self.refreshed_launchers.is_empty()
            && self.removed_legacy.is_empty()
    }
}

fn bin_name() -> String {
    format!("shoya{}", std::env::consts::EXE_SUFFIX)
}

fn is_same(a: &Path, b: &Path) -> bool {
    match (a.canonicalize(), b.canonicalize()) {
        (Ok(pa), Ok(pb)) => pa == pb,
        _ => a == b,
    }
}

fn push_unique(list: &mut Vec<PathBuf>, path: PathBuf) {
    if !list.iter().any(|p| is_same(p, &path)) {
        list.push(path);
    }
}

/// The provisioned-copy root of the pre-Item-86 `sha web`:
/// `${XDG_DATA_HOME:-~/.local/share}/shoya` holding one `<tag>/web_ui` per
/// release tag. `None` when no data/home dir is derivable.
fn provisioned_root() -> Option<PathBuf> {
    let data = std::env::var_os("XDG_DATA_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("HOME")
                .filter(|v| !v.is_empty())
                .map(|h| PathBuf::from(h).join(".local").join("share"))
        })?;
    Some(data.join("shoya"))
}

/// Resolve a `sha` path the way the launcher script does (follow symlinks)
/// and return its root dir.
fn sha_root(sha: &Path) -> Option<PathBuf> {
    let resolved = sha.canonicalize().ok()?;
    resolved.parent().map(Path::to_path_buf)
}

/// Install dirs the user plausibly launches from: the running exe's dir
/// (plus the checkout root for `target/release` layouts), every PATH dir
/// holding a `shoya` binary or a `sha` launcher, and each such `sha`'s
/// resolved root (plus its `target/release` dir when that binary exists —
/// the script prefers it over the sibling).
fn candidate_dirs(current_exe: &Path, path_var: Option<&OsStr>) -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = Vec::new();
    if let Some(exe_dir) = current_exe.parent() {
        push_unique(&mut dirs, exe_dir.to_path_buf());
        // `<root>/target/release/shoya` → the checkout root holds `web_ui/`
        // and the repo `sha`.
        if exe_dir.file_name().is_some_and(|n| n == "release")
            && exe_dir.parent().and_then(|p| p.file_name()) == Some(OsStr::new("target"))
            && let Some(root) = exe_dir.parent().and_then(|p| p.parent())
        {
            push_unique(&mut dirs, root.to_path_buf());
        }
    }
    if let Some(path_var) = path_var.filter(|p| !p.is_empty()) {
        for dir in std::env::split_paths(path_var) {
            let sha = dir.join("sha");
            if dir.join(bin_name()).is_file() || std::fs::symlink_metadata(&sha).is_ok() {
                push_unique(&mut dirs, dir.clone());
            }
            if std::fs::symlink_metadata(&sha).is_ok()
                && let Some(root) = sha_root(&sha)
            {
                push_unique(&mut dirs, root.clone());
                if root
                    .join("target")
                    .join("release")
                    .join(bin_name())
                    .is_file()
                {
                    push_unique(&mut dirs, root.join("target").join("release"));
                }
            }
        }
    }
    dirs
}

/// Every `shoya` binary in the candidate dirs, current exe first, plus the
/// `target/release` shadow binary the `sha` script prefers.
fn candidate_binaries(dirs: &[PathBuf], current_exe: &Path) -> Vec<PathBuf> {
    let mut bins = vec![current_exe.to_path_buf()];
    for dir in dirs {
        for cand in [
            dir.join(bin_name()),
            dir.join("target").join("release").join(bin_name()),
        ] {
            if cand.is_file() {
                push_unique(&mut bins, cand);
            }
        }
    }
    bins
}

/// A `web_ui` tree is the removed Streamlit dashboard when it carries any
/// of its program-owned artifacts. Remnants count: partial cleanups left
/// only `.venv/` + `__pycache__/` skeletons (no `app.py`) in real
/// checkouts, invisible to `git status` via the Python `.gitignore` rules.
fn web_ui_is_legacy(web_ui: &Path) -> bool {
    web_ui.join("app.py").is_file()
        || web_ui.join("requirements.txt").is_file()
        || web_ui.join(".venv").is_dir()
        || web_ui.join("components").is_dir()
        || web_ui.join("views").is_dir()
        || web_ui.join("__pycache__").is_dir()
}

/// Any prunable legacy artifact directly in `dir` (stat-only checks).
fn dir_has_legacy(dir: &Path) -> bool {
    web_ui_is_legacy(&dir.join("web_ui"))
        || (dir.join("web-ui").join(".venv").is_dir()
            || dir.join("web-ui").join("__pycache__").is_dir())
        || dir.join(".shoya-tag").is_file()
}

/// Remove program-owned pre-Item-86 artifacts from one install dir.
/// Marker-gated; never runs in the user config dir.
fn prune_dir(dir: &Path, removed: &mut Vec<PathBuf>) -> Result<()> {
    if is_same(dir, &crate::config::config_dir()) {
        return Ok(());
    }
    let web_ui = dir.join("web_ui");
    if web_ui_is_legacy(&web_ui) {
        std::fs::remove_dir_all(&web_ui)
            .with_context(|| format!("removing legacy {}", web_ui.display()))?;
        removed.push(web_ui);
    }
    // Hyphenated duplicate observed in checkouts (only .venv/__pycache__).
    let web_ui_dup = dir.join("web-ui");
    if web_ui_dup.join(".venv").is_dir() || web_ui_dup.join("__pycache__").is_dir() {
        std::fs::remove_dir_all(&web_ui_dup)
            .with_context(|| format!("removing legacy {}", web_ui_dup.display()))?;
        removed.push(web_ui_dup);
    }
    // Tag pin written by pre-Item-86 installers for `sha web` provisioning.
    let tag_pin = dir.join(".shoya-tag");
    if tag_pin.is_file() {
        std::fs::remove_file(&tag_pin)
            .with_context(|| format!("removing legacy {}", tag_pin.display()))?;
        removed.push(tag_pin);
    }
    Ok(())
}

/// Remove per-tag provisioned Streamlit copies (`<root>/<tag>/web_ui`).
fn prune_provisioned(root: &Path, removed: &mut Vec<PathBuf>) -> Result<()> {
    if !root.is_dir() {
        return Ok(());
    }
    for entry in std::fs::read_dir(root)
        .with_context(|| format!("reading {}", root.display()))?
        .flatten()
    {
        let tag_dir = entry.path();
        if tag_dir.is_dir() && web_ui_is_legacy(&tag_dir.join("web_ui")) {
            std::fs::remove_dir_all(&tag_dir)
                .with_context(|| format!("removing legacy {}", tag_dir.display()))?;
            removed.push(tag_dir);
        }
    }
    Ok(())
}

/// Bring every discovered install location to `new_bin`'s state: replace
/// all candidate binaries, refresh copied `sha` launchers, prune legacy
/// artifacts. When `new_bin` is `current_exe` itself (already-up-to-date
/// repair), the running exe is the source and only the *other* locations
/// are brought in line. Any failure aborts loudly with the path at fault.
pub fn reconcile(
    new_bin: &Path,
    current_exe: &Path,
    path_var: Option<&OsStr>,
) -> Result<LayoutReport> {
    reconcile_with_data(
        new_bin,
        current_exe,
        path_var,
        provisioned_root().as_deref(),
        false,
    )
}

/// True for `target/debug` builds (cargo test / dev runs): startup
/// reconcile must never let a test binary overwrite a real PATH install.
fn in_debug_target(exe: &Path) -> bool {
    exe.parent().and_then(|p| p.file_name()) == Some(OsStr::new("debug"))
        && exe
            .parent()
            .and_then(|p| p.parent())
            .and_then(|p| p.file_name())
            == Some(OsStr::new("target"))
}

/// Stat-only scan: would a startup reconcile change anything — legacy
/// artifacts anywhere, a stale copied `sha`, or a sibling binary that is
/// older (or differently sized) than the running one?
fn startup_needed(current_exe: &Path, dirs: &[PathBuf], provisioned: Option<&Path>) -> bool {
    let config_dir = crate::config::config_dir();
    if dirs
        .iter()
        .any(|d| !is_same(d, &config_dir) && dir_has_legacy(d))
    {
        return true;
    }
    if let Some(root) = provisioned
        && root.is_dir()
        && let Ok(entries) = std::fs::read_dir(root)
        && entries
            .flatten()
            .any(|e| web_ui_is_legacy(&e.path().join("web_ui")))
    {
        return true;
    }
    let launcher = install_launcher::launcher_content();
    let sha_stale = dirs.iter().any(|d| {
        let sha = d.join("sha");
        std::fs::symlink_metadata(&sha).is_ok_and(|m| !m.file_type().is_symlink() && m.is_file())
            && std::fs::read_to_string(&sha).is_ok_and(|c| c != launcher)
    });
    if sha_stale {
        return true;
    }
    let Ok(cur) = std::fs::metadata(current_exe) else {
        return false;
    };
    candidate_binaries(dirs, current_exe)
        .iter()
        .filter(|c| !is_same(c, current_exe))
        .any(|c| {
            std::fs::metadata(c).is_ok_and(|m| {
                m.len() != cur.len()
                    || match (m.modified(), cur.modified()) {
                        (Ok(a), Ok(b)) => a < b,
                        _ => false,
                    }
            })
        })
}

/// First-start cleanup for upgrades that bypassed `shoya update` (the
/// binary performing such an upgrade predates reconcile). Acts only on a
/// `startup_needed` finding, never copies over a newer binary elsewhere,
/// and never runs for `target/debug` builds. Idempotent.
pub fn reconcile_startup(current_exe: &Path, path_var: Option<&OsStr>) -> Result<LayoutReport> {
    reconcile_startup_with(current_exe, path_var, provisioned_root().as_deref())
}

fn reconcile_startup_with(
    current_exe: &Path,
    path_var: Option<&OsStr>,
    provisioned: Option<&Path>,
) -> Result<LayoutReport> {
    if in_debug_target(current_exe) {
        return Ok(LayoutReport::default());
    }
    let dirs = candidate_dirs(current_exe, path_var);
    if !startup_needed(current_exe, &dirs, provisioned) {
        return Ok(LayoutReport {
            install_dirs: dirs,
            ..Default::default()
        });
    }
    reconcile_with_data(current_exe, current_exe, path_var, provisioned, true)
}

fn reconcile_with_data(
    new_bin: &Path,
    current_exe: &Path,
    path_var: Option<&OsStr>,
    provisioned: Option<&Path>,
    only_older: bool,
) -> Result<LayoutReport> {
    let dirs = candidate_dirs(current_exe, path_var);
    let mut report = LayoutReport {
        install_dirs: dirs.clone(),
        ..Default::default()
    };

    // 1. Binaries: running exe first (source may be a staged download or,
    //    for the up-to-date repair, the exe itself), then every other
    //    discovered copy — including the checkout shadow binary `sha`
    //    would actually exec.
    let source_is_current = is_same(new_bin, current_exe);
    if !source_is_current {
        update::replace_executable(new_bin, current_exe)
            .with_context(|| format!("updating active binary {}", current_exe.display()))?;
        report.updated_binaries.push(current_exe.to_path_buf());
    }
    let source = if source_is_current {
        current_exe
    } else {
        new_bin
    };
    let source_mtime = std::fs::metadata(source).and_then(|m| m.modified()).ok();
    for cand in candidate_binaries(&dirs, current_exe) {
        if is_same(&cand, source) || is_same(&cand, current_exe) || is_same(&cand, new_bin) {
            continue;
        }
        // Startup reconcile never downgrades a newer build elsewhere.
        if only_older
            && let (Some(src_t), Ok(cand_t)) = (
                source_mtime,
                std::fs::metadata(&cand).and_then(|m| m.modified()),
            )
            && cand_t > src_t
        {
            continue;
        }
        update::replace_executable(source, &cand)
            .with_context(|| format!("updating active binary {}", cand.display()))?;
        report.updated_binaries.push(cand);
    }

    // 2. Launchers: refresh copied `sha` files (install.sh copies, not
    //    symlinks). Symlinked launchers point at a checkout `sha` that is
    //    already the current file in that tree — leave them, and their
    //    target, alone.
    let launcher = install_launcher::launcher_content();
    for dir in &dirs {
        let sha = dir.join("sha");
        let Ok(meta) = std::fs::symlink_metadata(&sha) else {
            continue;
        };
        if meta.file_type().is_symlink() || !meta.is_file() {
            continue;
        }
        let current =
            std::fs::read_to_string(&sha).with_context(|| format!("reading {}", sha.display()))?;
        if current != launcher {
            install_launcher::write_launcher(dir, launcher)?;
            report.refreshed_launchers.push(sha);
        }
    }

    // 3. Legacy Streamlit artifacts in install dirs + provisioned copies.
    for dir in &dirs {
        prune_dir(dir, &mut report.removed_legacy)?;
    }
    if let Some(root) = provisioned {
        prune_provisioned(root, &mut report.removed_legacy)?;
    }
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_root(name: &str) -> PathBuf {
        let root = std::env::temp_dir().join(format!("shoya-layout-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        root
    }
    fn write(path: &Path, content: &str) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, content).unwrap();
    }

    fn set_mtime(path: &Path, t: std::time::SystemTime) {
        std::fs::File::options()
            .write(true)
            .open(path)
            .unwrap()
            .set_modified(t)
            .unwrap();
    }

    /// Simulated pre-Item-86 install: prefix with old binary + copied old
    /// `sha` (Streamlit provisioning) + `web_ui/` with venv, a checkout
    /// whose `target/release/shoya` the `sha` script prefers, a symlinked
    /// `sha` into that checkout, a provisioned per-tag copy under the data
    /// dir, and user-data sentinels that must survive untouched.
    #[cfg(unix)]
    #[test]
    fn reconcile_updates_active_install_and_removes_streamlit_legacy() {
        let root = temp_root("full");
        let prefix = root.join("prefix");
        let checkout = root.join("checkout");
        let bin_link = root.join("bin-link");
        let data = root.join("share").join("shoya");

        // Active prefix install (copied launcher, like install.sh).
        write(&prefix.join("shoya"), "old-prefix-binary");
        write(&prefix.join("sha"), "#!/bin/sh\n# old: streamlit web_ui\n");
        write(&prefix.join("web_ui/app.py"), "import streamlit");
        write(&prefix.join("web_ui/.venv/bin/python"), "py");
        write(&prefix.join(".shoya-tag"), "v0.9.0\n");
        write(&prefix.join("notes.txt"), "keep me");
        // Checkout: `sha` prefers target/release/shoya over the sibling.
        write(
            &checkout.join("target/release/shoya"),
            "old-checkout-binary",
        );
        write(&checkout.join("sha"), install_launcher::launcher_content());
        write(&checkout.join("web_ui/app.py"), "import streamlit");
        // Symlinked sha (repo-style global link) → checkout sha.
        std::fs::create_dir_all(&bin_link).unwrap();
        std::os::unix::fs::symlink(checkout.join("sha"), bin_link.join("sha")).unwrap();
        // Provisioned per-tag Streamlit copy under the data dir.
        write(&data.join("v0.9.0/web_ui/app.py"), "import streamlit");
        write(&data.join("v0.9.0/web_ui/.venv/bin/streamlit"), "st");
        // User data sentinels: never candidates, must survive.
        write(&root.join("user/PROJECT.md"), "# my book");
        write(&root.join("cfg/settings.json"), "{}");

        let new_bin = root.join("download/shoya");
        write(&new_bin, "new-binary");
        let current_exe = prefix.join("shoya");
        let path_var = std::env::join_paths([&prefix, &bin_link]).unwrap();

        let report = reconcile_with_data(
            &new_bin,
            &current_exe,
            Some(path_var.as_os_str()),
            Some(&data),
            false,
        )
        .unwrap();

        // Both binaries the user can launch now hold the new build.
        assert_eq!(
            std::fs::read_to_string(prefix.join("shoya")).unwrap(),
            "new-binary"
        );
        assert_eq!(
            std::fs::read_to_string(checkout.join("target/release/shoya")).unwrap(),
            "new-binary"
        );
        // Copied launcher refreshed to the current one (`sha web` → shoya web);
        // the symlinked launcher and its target are untouched.
        let sha_text = std::fs::read_to_string(prefix.join("sha")).unwrap();
        assert_eq!(sha_text, install_launcher::launcher_content());
        assert!(sha_text.contains("`shoya web`") || sha_text.contains("shoya web"));
        assert!(
            bin_link
                .join("sha")
                .symlink_metadata()
                .unwrap()
                .file_type()
                .is_symlink()
        );
        assert_eq!(
            std::fs::read_to_string(checkout.join("sha")).unwrap(),
            install_launcher::launcher_content()
        );
        // Legacy gone everywhere; user files intact.
        assert!(!prefix.join("web_ui").exists());
        assert!(!checkout.join("web_ui").exists());
        assert!(!prefix.join(".shoya-tag").exists());
        assert!(!data.join("v0.9.0").exists());
        assert_eq!(
            std::fs::read_to_string(prefix.join("notes.txt")).unwrap(),
            "keep me"
        );
        assert_eq!(
            std::fs::read_to_string(root.join("user/PROJECT.md")).unwrap(),
            "# my book"
        );
        assert!(report.removed_legacy.len() >= 4, "{report:?}");
        assert_eq!(report.refreshed_launchers, vec![prefix.join("sha")]);
        assert!(report.updated_binaries.len() >= 2, "{report:?}");

        // Idempotent: a second run changes nothing.
        let again = reconcile_with_data(
            &new_bin,
            &current_exe,
            Some(path_var.as_os_str()),
            Some(&data),
            false,
        )
        .unwrap();
        assert!(again.removed_legacy.is_empty(), "{again:?}");
        assert!(again.refreshed_launchers.is_empty(), "{again:?}");

        let _ = std::fs::remove_dir_all(&root);
    }

    /// Already-up-to-date repair: the running binary is current, but a
    /// shadow binary the launcher prefers, a copied old `sha`, and a
    /// leftover `web_ui/` are not — reconcile with the exe as its own
    /// source must fix the layout instead of no-op'ing.
    #[cfg(unix)]
    #[test]
    fn reconcile_repairs_layout_when_version_already_current() {
        let root = temp_root("uptodate");
        let prefix = root.join("prefix");
        write(&prefix.join("shoya"), "current-binary");
        write(&prefix.join("sha"), "#!/bin/sh\n# old: streamlit web_ui\n");
        write(&prefix.join("web_ui/app.py"), "import streamlit");
        let checkout = root.join("checkout");
        write(
            &checkout.join("target/release/shoya"),
            "stale-checkout-binary",
        );
        write(&checkout.join("sha"), install_launcher::launcher_content());
        // Point a PATH `sha` symlink at the checkout so the shadow binary
        // is discovered through the launcher root.
        let linkdir = root.join("linkdir");
        std::fs::create_dir_all(&linkdir).unwrap();
        std::os::unix::fs::symlink(checkout.join("sha"), linkdir.join("sha")).unwrap();

        let current_exe = prefix.join("shoya");
        let path_var = std::env::join_paths([&prefix, &linkdir]).unwrap();
        let report = reconcile_with_data(
            &current_exe,
            &current_exe,
            Some(path_var.as_os_str()),
            None,
            false,
        )
        .unwrap();

        assert_eq!(
            std::fs::read_to_string(checkout.join("target/release/shoya")).unwrap(),
            "current-binary"
        );
        assert_eq!(
            std::fs::read_to_string(prefix.join("sha")).unwrap(),
            install_launcher::launcher_content()
        );
        assert!(!prefix.join("web_ui").exists());
        assert!(!report.is_clean(), "{report:?}");

        let _ = std::fs::remove_dir_all(&root);
    }

    /// Live layout (Item 111): the running binary is the checkout's fresh
    /// build, but the PATH binary is an old copy, the copied `sha` is
    /// stale, `.shoya-tag` lingers, and the checkout `web_ui/` has no
    /// `app.py` — only the `.venv`/`__pycache__` skeleton a partial
    /// cleanup left, invisible to `git status`. Data dir exists but is
    /// empty. First start of the new binary must clean all of it.
    #[test]
    fn startup_reconcile_cleans_live_layout_without_app_py() {
        let root = temp_root("startup-live");
        let prefix = root.join("prefix");
        let checkout = root.join("checkout");
        let data = root.join("share").join("shoya");
        std::fs::create_dir_all(&data).unwrap();

        write(&prefix.join("shoya"), "old");
        set_mtime(
            &prefix.join("shoya"),
            std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(60),
        );
        write(&prefix.join("sha"), "#!/bin/sh\n# old: streamlit web_ui\n");
        write(&prefix.join(".shoya-tag"), "v0.16.0\n");
        let running = checkout.join("target").join("release").join("shoya");
        write(&running, "new-binary-content-longer");
        write(&checkout.join("sha"), install_launcher::launcher_content());
        // Skeleton only: no app.py / requirements.txt (partial cleanup).
        write(&checkout.join("web_ui/.venv/bin/python"), "py");
        write(&checkout.join("web_ui/__pycache__/app.pyc"), "pyc");

        let path_var = std::env::join_paths([&prefix]).unwrap();
        let report =
            reconcile_startup_with(&running, Some(path_var.as_os_str()), Some(&data)).unwrap();

        assert_eq!(
            std::fs::read_to_string(prefix.join("shoya")).unwrap(),
            "new-binary-content-longer"
        );
        assert!(!checkout.join("web_ui").exists(), "skeleton must be pruned");
        assert!(!prefix.join(".shoya-tag").exists());
        assert_eq!(
            std::fs::read_to_string(prefix.join("sha")).unwrap(),
            install_launcher::launcher_content()
        );
        assert!(!report.is_clean(), "{report:?}");

        // Idempotent: once clean, startup reconcile is a no-op scan.
        let again =
            reconcile_startup_with(&running, Some(path_var.as_os_str()), Some(&data)).unwrap();
        assert!(again.is_clean(), "{again:?}");

        let _ = std::fs::remove_dir_all(&root);
    }

    /// Startup reconcile must never downgrade a newer build elsewhere:
    /// a differently-sized but strictly newer sibling survives untouched
    /// even though the size mismatch triggers the scan.
    #[test]
    fn startup_reconcile_never_downgrades_newer_binary() {
        let root = temp_root("startup-newer");
        let prefix = root.join("prefix");
        let checkout = root.join("checkout");
        let running = prefix.join("shoya");
        write(&running, "running");
        set_mtime(
            &running,
            std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(60),
        );
        let newer = checkout.join("target").join("release").join("shoya");
        write(&newer, "newer-different-size-binary");
        set_mtime(
            &newer,
            std::time::SystemTime::now() + std::time::Duration::from_secs(3600),
        );
        write(&checkout.join("sha"), install_launcher::launcher_content());

        let path_var = std::env::join_paths([&prefix]).unwrap();
        let report = reconcile_startup_with(&running, Some(path_var.as_os_str()), None).unwrap();

        assert_eq!(
            std::fs::read_to_string(&newer).unwrap(),
            "newer-different-size-binary"
        );
        assert!(report.updated_binaries.is_empty(), "{report:?}");

        let _ = std::fs::remove_dir_all(&root);
    }

    /// `target/debug` builds (cargo test / dev runs) never startup-
    /// reconcile: a spawned test binary must not touch a real install.
    #[test]
    fn startup_reconcile_skips_debug_target_builds() {
        let root = temp_root("startup-debug");
        let prefix = root.join("prefix");
        write(&prefix.join("shoya"), "real-old-binary");
        write(&prefix.join("web_ui/app.py"), "import streamlit");
        let debug_exe = root.join("proj").join("target").join("debug").join("shoya");
        write(&debug_exe, "debug-build");

        let path_var = std::env::join_paths([&prefix]).unwrap();
        let report = reconcile_startup_with(&debug_exe, Some(path_var.as_os_str()), None).unwrap();

        assert!(report.is_clean(), "{report:?}");
        assert_eq!(
            std::fs::read_to_string(prefix.join("shoya")).unwrap(),
            "real-old-binary"
        );
        assert!(prefix.join("web_ui/app.py").exists());

        let _ = std::fs::remove_dir_all(&root);
    }
}
