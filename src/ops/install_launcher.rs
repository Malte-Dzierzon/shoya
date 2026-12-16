//! `shoya install-launcher` — link the repo `sha` launcher into PATH.
//!
//! `cargo install shoya` ships only the binary, so crates.io users run this
//! once to get the global `sha` link (repo users get it automatically: `./sha`
//! self-links into `~/.local/bin` on every real launch). Only writes
//! `<prefix>/sha`; the `shoya` binary and `~/.config/honya/` are untouched.

use std::ffi::OsStr;
use std::io::Write;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};

/// The repo-root `sha` launcher, baked in at compile time. The crate `exclude`
/// list in Cargo.toml leaves root `sha` shipped, so this path always exists.
const LAUNCHER: &str = include_str!("../../sha");

/// Default link directory: `~/.local/bin`.
fn default_prefix() -> Result<PathBuf> {
    std::env::var_os("HOME")
        .filter(|h| !h.is_empty())
        .map(|h| PathBuf::from(h).join(".local/bin"))
        .context("HOME is unset; re-run with --prefix DIR")
}

#[derive(Debug, PartialEq, Eq)]
struct Options {
    prefix: PathBuf,
    force: bool,
    dry_run: bool,
}

fn parse_args(args: &[String], default: &Path) -> Result<Options> {
    let mut prefix = default.to_path_buf();
    let mut force = false;
    let mut dry_run = false;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--prefix" => {
                i += 1;
                match args.get(i).filter(|v| !v.is_empty()) {
                    Some(v) => prefix = PathBuf::from(v),
                    None => bail!("install-launcher: --prefix needs DIR"),
                }
            }
            a if a.starts_with("--prefix=") => {
                let v = &a["--prefix=".len()..];
                if v.is_empty() {
                    bail!("install-launcher: --prefix needs DIR");
                }
                prefix = PathBuf::from(v);
            }
            "--force" | "--yes" => force = true,
            "--dry-run" => dry_run = true,
            other => bail!("install-launcher: unknown arg '{other}' (see --help)"),
        }
        i += 1;
    }
    Ok(Options {
        prefix,
        force,
        dry_run,
    })
}

fn print_usage() {
    println!("shoya install-launcher — link the sha launcher into PATH\n");
    println!("USAGE:");
    println!("    shoya install-launcher [--prefix DIR] [--force] [--dry-run]\n");
    println!("    Writes <prefix>/sha (default ~/.local/bin/sha) from the");
    println!("    embedded launcher. Exit 0 = done, 1 = fatal error.");
}

/// Whether `prefix` is on PATH (pure over an explicit PATH value for tests).
fn path_contains(path_var: Option<&OsStr>, prefix: &Path) -> bool {
    match path_var {
        Some(p) if !p.is_empty() => std::env::split_paths(p).any(|d| d == prefix),
        _ => false,
    }
}

fn prefix_on_path(prefix: &Path) -> bool {
    path_contains(std::env::var_os("PATH").as_deref(), prefix)
}

/// Write `content` to `<prefix>/sha` atomically (temp file, flush, rename).
fn install_to(prefix: &Path, content: &str, force: bool, dry_run: bool) -> Result<()> {
    let dest = prefix.join("sha");
    if dry_run {
        println!(
            "would install: {} (dry-run, no changes made)",
            dest.display()
        );
        return Ok(());
    }
    if !force && std::fs::symlink_metadata(&dest).is_ok() {
        bail!(
            "{} exists; re-run with --force to overwrite",
            dest.display()
        );
    }
    std::fs::create_dir_all(prefix)
        .with_context(|| format!("cannot create {}", prefix.display()))?;
    let tmp = prefix.join(format!(".sha.tmp.{}", std::process::id()));
    {
        let mut f = std::fs::File::create(&tmp)
            .with_context(|| format!("cannot write {}", tmp.display()))?;
        f.write_all(content.as_bytes())
            .with_context(|| format!("cannot write {}", tmp.display()))?;
        f.flush()
            .with_context(|| format!("cannot write {}", tmp.display()))?;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o755))
            .with_context(|| format!("cannot chmod {}", tmp.display()))?;
    }
    std::fs::rename(&tmp, &dest).with_context(|| {
        let _ = std::fs::remove_file(&tmp);
        format!("cannot install {}", dest.display())
    })?;
    println!("installed: {}", dest.display());
    if !prefix_on_path(prefix) {
        eprintln!(
            "hint: {} not in PATH; add: export PATH=\"{}:$PATH\" (then: hash -r)",
            prefix.display(),
            prefix.display()
        );
    }
    Ok(())
}

/// Entry point for `shoya install-launcher <args>`.
pub fn run(args: &[String]) -> Result<()> {
    if args.iter().any(|a| a == "--help" || a == "-h") {
        print_usage();
        return Ok(());
    }
    let default = default_prefix()?;
    let opts = parse_args(args, &default)?;
    install_to(&opts.prefix, LAUNCHER, opts.force, opts.dry_run)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp_dir(name: &str) -> PathBuf {
        let p = std::env::temp_dir().join(format!(
            "shoya-install-launcher-{}-{name}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&p);
        std::fs::create_dir_all(&p).expect("test temp dir");
        p
    }

    #[test]
    fn launcher_embeds_current_script() {
        assert!(LAUNCHER.contains("maybe_auto_install"));
        assert!(LAUNCHER.starts_with("#!/bin/sh"));
    }

    #[test]
    fn parse_defaults_and_flags() {
        let d = Path::new("/home/u/.local/bin");
        let o = parse_args(&[], d).expect("defaults");
        assert_eq!(
            o,
            Options {
                prefix: d.to_path_buf(),
                force: false,
                dry_run: false,
            }
        );
        let argv = ["--prefix", "/tmp/x", "--force", "--dry-run"]
            .iter()
            .map(|s| s.to_string())
            .collect::<Vec<_>>();
        let o = parse_args(&argv, d).expect("flags");
        assert_eq!(o.prefix, PathBuf::from("/tmp/x"));
        assert!(o.force && o.dry_run);
        let argv = ["--prefix=/tmp/y", "--yes"]
            .iter()
            .map(|s| s.to_string())
            .collect::<Vec<_>>();
        let o = parse_args(&argv, d).expect("eq form");
        assert_eq!(o.prefix, PathBuf::from("/tmp/y"));
        assert!(o.force);
    }

    #[test]
    fn parse_rejects_bad_args() {
        let d = Path::new("/tmp");
        for argv in [
            vec!["--bogus".to_string()],
            vec!["--prefix".to_string()],
            vec!["--prefix=".to_string()],
        ] {
            assert!(parse_args(&argv, d).is_err(), "{argv:?} must fail");
        }
    }

    #[test]
    fn path_contains_matches_exact_dir() {
        let p = Path::new("/home/u/.local/bin");
        let hit = std::env::join_paths(["/usr/bin", "/home/u/.local/bin"]).unwrap();
        let miss = std::env::join_paths(["/usr/bin", "/home/u/bin"]).unwrap();
        assert!(path_contains(Some(hit.as_os_str()), p));
        assert!(!path_contains(Some(miss.as_os_str()), p));
        assert!(!path_contains(None, p));
    }

    #[test]
    fn dry_run_writes_nothing() {
        let root = tmp_dir("dry");
        let prefix = root.join("bin");
        install_to(&prefix, "x", false, true).expect("dry-run");
        assert!(!prefix.exists(), "dry-run must not touch disk");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn write_is_atomic_and_guarded() {
        let root = tmp_dir("real");
        let prefix = root.join("bin");
        install_to(&prefix, "hello", false, false).expect("install");
        assert_eq!(
            std::fs::read_to_string(prefix.join("sha")).expect("read"),
            "hello"
        );
        assert!(
            std::fs::read_dir(&prefix).expect("scan").all(|e| !e
                .expect("entry")
                .file_name()
                .to_string_lossy()
                .starts_with(".sha.tmp.")),
            "no temp file may remain"
        );
        // Second install without --force refuses; with force it overwrites.
        assert!(install_to(&prefix, "again", false, false).is_err());
        install_to(&prefix, "again", true, false).expect("force");
        assert_eq!(
            std::fs::read_to_string(prefix.join("sha")).expect("read"),
            "again"
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(prefix.join("sha"))
                .expect("meta")
                .permissions()
                .mode();
            assert!(mode & 0o111 != 0, "launcher must be executable");
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    /// M0 TDD anchor (PLAN_SHA_WEB.md): installed layout + stubbed provision
    /// source must launch the dashboard (exit 0 + stub output). On guard
    /// code (`sha:199-203` fail-close) this FAILS with `needs a checkout`.
    #[cfg(unix)]
    #[test]
    fn installed_layout_web_provisions_from_stub_source() {
        let _env = crate::tests_e2e::ENV_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        use std::os::unix::fs::PermissionsExt;
        use std::process::Command;

        // Mirrors the hardcoded `WEB_FILES` list in `sha` (M4 covers drift).
        const STUB_FILES: &[&str] = &[
            "app.py",
            "requirements.txt",
            ".streamlit/config.toml",
            "views/lexicon.py",
            "views/monitor.py",
            "views/overview.py",
            "views/project.py",
            "views/qa.py",
            "views/settings.py",
            "components/actions.py",
            "components/config_store.py",
            "components/fs.py",
            "components/model_catalog.py",
            "components/runner.py",
            "components/ui.py",
            "components/theme.py",
            "components/widgets.py",
        ];

        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        let root = std::env::temp_dir().join(format!("shoya-sha-web-prov-{stamp}", stamp = stamp));
        let _ = std::fs::remove_dir_all(&root);
        let layout = root.join("prefix");
        let fixture = root.join("fixture");
        let home = root.join("home");
        let fakebin = root.join("fakebin");
        for d in [&layout, &home, &fakebin] {
            std::fs::create_dir_all(d).expect("test dir");
        }
        // Installed layout: `sha` + sibling `shoya`, no checkout.
        std::fs::copy(
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("sha"),
            layout.join("sha"),
        )
        .expect("copy sha");
        std::fs::set_permissions(layout.join("sha"), std::fs::Permissions::from_mode(0o755))
            .expect("chmod sha");
        std::fs::write(
            layout.join("shoya"),
            "#!/bin/sh\nif [ \"$1\" = \"--version\" ]; then echo shoya 0.10.0; else echo stub-shoya; fi\n",
        )
        .expect("write stub shoya");
        std::fs::set_permissions(layout.join("shoya"), std::fs::Permissions::from_mode(0o755))
            .expect("chmod stub shoya");
        // Stub provision source: every file `sha` is expected to fetch.
        for rel in STUB_FILES {
            let p = fixture.join(rel);
            std::fs::create_dir_all(p.parent().expect("parent")).expect("fixture dir");
            std::fs::write(&p, "# stub\n").expect("fixture file");
        }
        // Fake `python3`: `python3 -m venv DIR` builds a venv with stub
        // `python`/`pip`/`streamlit` (exit 0, no network, no real pip).
        std::fs::write(
            fakebin.join("python3"),
            "#!/bin/sh\nif [ \"$1\" = \"-m\" ] && [ \"$2\" = \"venv\" ]; then d=\"$3\"; mkdir -p \"$d/bin\"; printf '#!/bin/sh\\nexit 0\\n' > \"$d/bin/python\"; printf '#!/bin/sh\\nexit 0\\n' > \"$d/bin/pip\"; printf '#!/bin/sh\\necho stub-streamlit-ok\\n' > \"$d/bin/streamlit\"; chmod +x \"$d/bin/python\" \"$d/bin/pip\" \"$d/bin/streamlit\"; exit 0; fi\necho \"fake-python3: unexpected args $*\" >&2\nexit 1\n",
        )
        .expect("write fake python3");
        std::fs::set_permissions(
            fakebin.join("python3"),
            std::fs::Permissions::from_mode(0o755),
        )
        .expect("chmod fake python3");

        let old_home = std::env::var_os("HOME");
        let old_xdg = std::env::var_os("XDG_DATA_HOME");
        let old_path = std::env::var_os("PATH");
        let old_src = std::env::var_os("SHOYA_WEB_UI_SOURCE");
        unsafe {
            std::env::set_var("HOME", &home);
            std::env::set_var("XDG_DATA_HOME", home.join(".local/share"));
            let mut path = std::ffi::OsString::from(&fakebin);
            if let Some(p) = &old_path {
                path.push(":");
                path.push(p);
            }
            std::env::set_var("PATH", path);
            std::env::set_var(
                "SHOYA_WEB_UI_SOURCE",
                format!("file://{}", fixture.display()),
            );
        }

        let out = Command::new("sh")
            .arg(layout.join("sha"))
            .arg("web")
            .current_dir(&layout)
            .output()
            .expect("run sha web");

        unsafe {
            match old_home {
                Some(h) => std::env::set_var("HOME", h),
                None => std::env::remove_var("HOME"),
            }
            match old_xdg {
                Some(h) => std::env::set_var("XDG_DATA_HOME", h),
                None => std::env::remove_var("XDG_DATA_HOME"),
            }
            match old_path {
                Some(h) => std::env::set_var("PATH", h),
                None => std::env::remove_var("PATH"),
            }
            match old_src {
                Some(h) => std::env::set_var("SHOYA_WEB_UI_SOURCE", h),
                None => std::env::remove_var("SHOYA_WEB_UI_SOURCE"),
            }
        }

        let stdout = String::from_utf8_lossy(&out.stdout);
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(
            out.status.success(),
            "installed sha web with stub source must exit 0 (stdout: {stdout:?} stderr: {stderr:?})"
        );
        assert!(
            stdout.contains("stub-streamlit-ok"),
            "must exec provisioned stub streamlit, got stdout: {stdout:?} stderr: {stderr:?}"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    /// M4 (PLAN_SHA_WEB.md): downloader failure in installed layout must fail
    /// closed with a `sha:`-prefixed message (network-free: missing file://).
    #[cfg(unix)]
    #[test]
    fn installed_layout_web_download_failure_fails_closed() {
        let _env = crate::tests_e2e::ENV_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        use std::os::unix::fs::PermissionsExt;
        use std::process::Command;

        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        let root = std::env::temp_dir().join(format!("shoya-sha-web-fail-{stamp}", stamp = stamp));
        let _ = std::fs::remove_dir_all(&root);
        let layout = root.join("prefix");
        let home = root.join("home");
        let fakebin = root.join("fakebin");
        for d in [&layout, &home, &fakebin] {
            std::fs::create_dir_all(d).expect("test dir");
        }
        std::fs::copy(
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("sha"),
            layout.join("sha"),
        )
        .expect("copy sha");
        std::fs::set_permissions(layout.join("sha"), std::fs::Permissions::from_mode(0o755))
            .expect("chmod sha");
        std::fs::write(layout.join("shoya"), "#!/bin/sh\necho shoya 0.10.0\n")
            .expect("write stub shoya");
        std::fs::set_permissions(layout.join("shoya"), std::fs::Permissions::from_mode(0o755))
            .expect("chmod stub shoya");
        std::fs::write(fakebin.join("python3"), "#!/bin/sh\nexit 0\n").expect("write fake python3");
        std::fs::set_permissions(
            fakebin.join("python3"),
            std::fs::Permissions::from_mode(0o755),
        )
        .expect("chmod fake python3");

        let old_home = std::env::var_os("HOME");
        let old_xdg = std::env::var_os("XDG_DATA_HOME");
        let old_path = std::env::var_os("PATH");
        let old_src = std::env::var_os("SHOYA_WEB_UI_SOURCE");
        unsafe {
            std::env::set_var("HOME", &home);
            std::env::set_var("XDG_DATA_HOME", home.join(".local/share"));
            let mut path = std::ffi::OsString::from(&fakebin);
            if let Some(p) = &old_path {
                path.push(":");
                path.push(p);
            }
            std::env::set_var("PATH", path);
            std::env::set_var(
                "SHOYA_WEB_UI_SOURCE",
                format!("file://{}/missing-fixture", root.display()),
            );
        }

        let out = Command::new("sh")
            .arg(layout.join("sha"))
            .arg("web")
            .current_dir(&layout)
            .output()
            .expect("run sha web");

        unsafe {
            match old_home {
                Some(h) => std::env::set_var("HOME", h),
                None => std::env::remove_var("HOME"),
            }
            match old_xdg {
                Some(h) => std::env::set_var("XDG_DATA_HOME", h),
                None => std::env::remove_var("XDG_DATA_HOME"),
            }
            match old_path {
                Some(h) => std::env::set_var("PATH", h),
                None => std::env::remove_var("PATH"),
            }
            match old_src {
                Some(h) => std::env::set_var("SHOYA_WEB_UI_SOURCE", h),
                None => std::env::remove_var("SHOYA_WEB_UI_SOURCE"),
            }
        }

        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(
            !out.status.success(),
            "broken provision source must exit non-zero (stderr: {stderr:?})"
        );
        assert!(
            stderr.contains("sha:"),
            "failure must be sha:-prefixed, got stderr: {stderr:?}"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    /// M4 (PLAN_SHA_WEB.md): the hardcoded `WEB_FILES` list in `sha` must
    /// match the `web_ui/` tree exactly, so new dashboard files cannot rot.
    #[test]
    fn sha_web_file_list_matches_tree() {
        let manifest = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        let sha_src = std::fs::read_to_string(manifest.join("sha")).expect("read sha");
        let begin = sha_src.find("# WEB_FILES-BEGIN").expect("begin marker");
        let end = sha_src.find("# WEB_FILES-END").expect("end marker");
        assert!(begin < end, "markers out of order");
        let mut listed: Vec<String> = sha_src[begin..end]
            .lines()
            .skip(1)
            .map(|l| {
                l.trim()
                    .trim_start_matches("WEB_FILES=\"")
                    .trim_matches('"')
                    .to_string()
            })
            .filter(|l| !l.is_empty())
            .collect();
        listed.sort();

        fn walk(dir: &Path, base: &Path, out: &mut Vec<String>) {
            for e in std::fs::read_dir(dir).expect("read web_ui") {
                let e = e.expect("entry");
                let p = e.path();
                let name = e.file_name().to_string_lossy().into_owned();
                if name == "__pycache__" || name == ".venv" {
                    continue;
                }
                if p.is_dir() {
                    walk(&p, base, out);
                } else if !name.ends_with(".pyc") {
                    out.push(
                        p.strip_prefix(base)
                            .expect("prefix")
                            .to_string_lossy()
                            .replace('\\', "/"),
                    );
                }
            }
        }
        let base = manifest.join("web_ui");
        let mut actual = Vec::new();
        walk(&base, &base, &mut actual);
        actual.sort();

        assert_eq!(
            listed, actual,
            "WEB_FILES in sha must match the web_ui/ tree exactly"
        );
    }

    /// Installed layout (`install.sh` ships `sha` + `shoya` side by side, no
    /// checkout): bare `sha` must exec the sibling binary, never cargo.
    /// No `sh` on Windows CI — hence the gate.
    #[cfg(unix)]
    #[test]
    fn installed_layout_execs_sibling_without_cargo() {
        let _env = crate::tests_e2e::ENV_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        use std::os::unix::fs::PermissionsExt;
        use std::process::Command;

        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        let layout = std::env::temp_dir().join(format!(
            "shoya-sha-installed-{}-{stamp}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&layout);
        std::fs::create_dir_all(&layout).expect("layout dir");
        // `sha` is a byte copy of the repo launcher under test.
        std::fs::copy(
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("sha"),
            layout.join("sha"),
        )
        .expect("copy sha");
        std::fs::set_permissions(layout.join("sha"), std::fs::Permissions::from_mode(0o755))
            .expect("chmod sha");
        // Sibling stub stands in for the downloaded `shoya` binary.
        std::fs::write(
            layout.join("shoya"),
            "#!/bin/sh\necho installed-sibling-ok\n",
        )
        .expect("write stub");
        std::fs::set_permissions(layout.join("shoya"), std::fs::Permissions::from_mode(0o755))
            .expect("chmod stub");
        // Contain the launcher's auto-install inside the tempdir.
        let home = layout.join("home");
        std::fs::create_dir_all(&home).expect("fake home");
        let old_home = std::env::var_os("HOME");
        unsafe { std::env::set_var("HOME", &home) };

        let out = Command::new("sh")
            .arg(layout.join("sha"))
            .current_dir(&layout)
            .output()
            .expect("run sha");

        match old_home {
            Some(h) => unsafe { std::env::set_var("HOME", h) },
            None => unsafe { std::env::remove_var("HOME") },
        }

        assert!(
            out.status.success(),
            "bare sha in installed layout must exit 0 (stderr: {})",
            String::from_utf8_lossy(&out.stderr)
        );
        let stdout = String::from_utf8_lossy(&out.stdout);
        assert!(
            stdout.contains("installed-sibling-ok"),
            "must exec sibling shoya, got stdout: {stdout:?} stderr: {:?}",
            String::from_utf8_lossy(&out.stderr)
        );
        std::fs::remove_dir_all(&layout).expect("clean up tempdir");
    }

    /// Quiet-pip (sha web staged output): the stub `pip` records its argv and
    /// prints downloader-style noise; `sha` must pass `-q` +
    /// `--disable-pip-version-check` and keep the noise out of its own
    /// output (redirected to `$VENV/pip-install.log`).
    #[cfg(unix)]
    #[test]
    fn installed_layout_web_quiet_pip_hides_noise() {
        let _env = crate::tests_e2e::ENV_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        use std::os::unix::fs::PermissionsExt;
        use std::process::Command;

        const STUB_FILES: &[&str] = &[
            "app.py",
            "requirements.txt",
            ".streamlit/config.toml",
            "views/lexicon.py",
            "views/monitor.py",
            "views/overview.py",
            "views/project.py",
            "views/qa.py",
            "views/settings.py",
            "components/actions.py",
            "components/config_store.py",
            "components/fs.py",
            "components/model_catalog.py",
            "components/runner.py",
            "components/ui.py",
            "components/theme.py",
            "components/widgets.py",
        ];

        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        let root = std::env::temp_dir().join(format!("shoya-sha-web-quiet-{stamp}", stamp = stamp));
        let _ = std::fs::remove_dir_all(&root);
        let layout = root.join("prefix");
        let fixture = root.join("fixture");
        let home = root.join("home");
        let fakebin = root.join("fakebin");
        for d in [&layout, &home, &fakebin] {
            std::fs::create_dir_all(d).expect("test dir");
        }
        std::fs::copy(
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("sha"),
            layout.join("sha"),
        )
        .expect("copy sha");
        std::fs::set_permissions(layout.join("sha"), std::fs::Permissions::from_mode(0o755))
            .expect("chmod sha");
        std::fs::write(
            layout.join("shoya"),
            "#!/bin/sh\nif [ \"$1\" = \"--version\" ]; then echo shoya 0.10.0; else echo stub-shoya; fi\n",
        )
        .expect("write stub shoya");
        std::fs::set_permissions(layout.join("shoya"), std::fs::Permissions::from_mode(0o755))
            .expect("chmod stub shoya");
        for rel in STUB_FILES {
            let p = fixture.join(rel);
            std::fs::create_dir_all(p.parent().expect("parent")).expect("fixture dir");
            std::fs::write(&p, "# stub\n").expect("fixture file");
        }
        // Fake `python3` builds a venv whose stub `pip` records argv into
        // `$HOME/pip-argv.log` and prints pip-style noise (must be hidden).
        std::fs::write(
            fakebin.join("python3"),
            "#!/bin/sh\nif [ \"$1\" = \"-m\" ] && [ \"$2\" = \"venv\" ]; then d=\"$3\"; mkdir -p \"$d/bin\"; printf '#!/bin/sh\\nexit 0\\n' > \"$d/bin/python\"; printf '#!/bin/sh\\nprintf \"%%s\\\\n\" \"$*\" >>\"$HOME/pip-argv.log\"\\necho \"Collecting stub-pkg\"\\necho \"Downloading stub-pkg\"\\nexit 0\\n' > \"$d/bin/pip\"; printf '#!/bin/sh\\necho stub-streamlit-ok\\n' > \"$d/bin/streamlit\"; chmod +x \"$d/bin/python\" \"$d/bin/pip\" \"$d/bin/streamlit\"; exit 0; fi\necho \"fake-python3: unexpected args $*\" >&2\nexit 1\n",
        )
        .expect("write fake python3");
        std::fs::set_permissions(
            fakebin.join("python3"),
            std::fs::Permissions::from_mode(0o755),
        )
        .expect("chmod fake python3");

        let old_home = std::env::var_os("HOME");
        let old_xdg = std::env::var_os("XDG_DATA_HOME");
        let old_path = std::env::var_os("PATH");
        let old_src = std::env::var_os("SHOYA_WEB_UI_SOURCE");
        unsafe {
            std::env::set_var("HOME", &home);
            std::env::set_var("XDG_DATA_HOME", home.join(".local/share"));
            let mut path = std::ffi::OsString::from(&fakebin);
            if let Some(p) = &old_path {
                path.push(":");
                path.push(p);
            }
            std::env::set_var("PATH", path);
            std::env::set_var(
                "SHOYA_WEB_UI_SOURCE",
                format!("file://{}", fixture.display()),
            );
        }

        let out = Command::new("sh")
            .arg(layout.join("sha"))
            .arg("web")
            .current_dir(&layout)
            .output()
            .expect("run sha web");

        unsafe {
            match old_home {
                Some(h) => std::env::set_var("HOME", h),
                None => std::env::remove_var("HOME"),
            }
            match old_xdg {
                Some(h) => std::env::set_var("XDG_DATA_HOME", h),
                None => std::env::remove_var("XDG_DATA_HOME"),
            }
            match old_path {
                Some(h) => std::env::set_var("PATH", h),
                None => std::env::remove_var("PATH"),
            }
            match old_src {
                Some(h) => std::env::set_var("SHOYA_WEB_UI_SOURCE", h),
                None => std::env::remove_var("SHOYA_WEB_UI_SOURCE"),
            }
        }

        let stdout = String::from_utf8_lossy(&out.stdout);
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(
            out.status.success(),
            "quiet pip run must exit 0 (stdout: {stdout:?} stderr: {stderr:?})"
        );
        let argv = std::fs::read_to_string(home.join("pip-argv.log")).expect("pip argv record");
        assert!(argv.contains("-q"), "pip must get -q, got argv: {argv:?}");
        assert!(
            argv.contains("--disable-pip-version-check"),
            "pip must get --disable-pip-version-check, got argv: {argv:?}"
        );
        assert!(
            !format!("{stdout}{stderr}").contains("Collecting"),
            "pip noise must not reach provision output (stdout: {stdout:?} stderr: {stderr:?})"
        );
        assert!(
            stdout.contains("installing dashboard packages (first run, one-time)"),
            "must print the staged install line, got stdout: {stdout:?}"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    /// Streamlit config seeding: a missing `$HOME/.streamlit/config.toml` is
    /// created with telemetry off and no `[server]` keys; a pre-existing
    /// file stays byte-identical.
    #[cfg(unix)]
    #[test]
    fn installed_layout_web_seeds_streamlit_config() {
        let _env = crate::tests_e2e::ENV_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        use std::os::unix::fs::PermissionsExt;
        use std::process::Command;

        const STUB_FILES: &[&str] = &[
            "app.py",
            "requirements.txt",
            ".streamlit/config.toml",
            "views/lexicon.py",
            "views/monitor.py",
            "views/overview.py",
            "views/project.py",
            "views/qa.py",
            "views/settings.py",
            "components/actions.py",
            "components/config_store.py",
            "components/fs.py",
            "components/model_catalog.py",
            "components/runner.py",
            "components/ui.py",
            "components/theme.py",
            "components/widgets.py",
        ];

        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        let root = std::env::temp_dir().join(format!("shoya-sha-web-seed-{stamp}", stamp = stamp));
        let _ = std::fs::remove_dir_all(&root);
        let layout = root.join("prefix");
        let fixture = root.join("fixture");
        let home_a = root.join("home-a");
        let home_b = root.join("home-b");
        let fakebin = root.join("fakebin");
        for d in [&layout, &home_a, &home_b, &fakebin] {
            std::fs::create_dir_all(d).expect("test dir");
        }
        std::fs::copy(
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("sha"),
            layout.join("sha"),
        )
        .expect("copy sha");
        std::fs::set_permissions(layout.join("sha"), std::fs::Permissions::from_mode(0o755))
            .expect("chmod sha");
        std::fs::write(layout.join("shoya"), "#!/bin/sh\necho shoya 0.10.0\n")
            .expect("write stub shoya");
        std::fs::set_permissions(layout.join("shoya"), std::fs::Permissions::from_mode(0o755))
            .expect("chmod stub shoya");
        for rel in STUB_FILES {
            let p = fixture.join(rel);
            std::fs::create_dir_all(p.parent().expect("parent")).expect("fixture dir");
            std::fs::write(&p, "# stub\n").expect("fixture file");
        }
        std::fs::write(
            fakebin.join("python3"),
            "#!/bin/sh\nif [ \"$1\" = \"-m\" ] && [ \"$2\" = \"venv\" ]; then d=\"$3\"; mkdir -p \"$d/bin\"; printf '#!/bin/sh\\nexit 0\\n' > \"$d/bin/python\"; printf '#!/bin/sh\\nexit 0\\n' > \"$d/bin/pip\"; printf '#!/bin/sh\\necho stub-streamlit-ok\\n' > \"$d/bin/streamlit\"; chmod +x \"$d/bin/python\" \"$d/bin/pip\" \"$d/bin/streamlit\"; exit 0; fi\necho \"fake-python3: unexpected args $*\" >&2\nexit 1\n",
        )
        .expect("write fake python3");
        std::fs::set_permissions(
            fakebin.join("python3"),
            std::fs::Permissions::from_mode(0o755),
        )
        .expect("chmod fake python3");
        // Pre-existing config must survive byte-identical.
        let custom = "[browser]\ngatherUsageStats = true\n\n[server]\nport = 8501\n";
        std::fs::create_dir_all(home_b.join(".streamlit")).expect("seed dir");
        std::fs::write(home_b.join(".streamlit/config.toml"), custom).expect("seed custom");

        let old_home = std::env::var_os("HOME");
        let old_xdg = std::env::var_os("XDG_DATA_HOME");
        let old_path = std::env::var_os("PATH");
        let old_src = std::env::var_os("SHOYA_WEB_UI_SOURCE");
        let run_web = |home: &std::path::Path, xdg: &std::path::Path| {
            unsafe {
                std::env::set_var("HOME", home);
                std::env::set_var("XDG_DATA_HOME", xdg);
                let mut path = std::ffi::OsString::from(&fakebin);
                if let Some(p) = &old_path {
                    path.push(":");
                    path.push(p);
                }
                std::env::set_var("PATH", path);
                std::env::set_var(
                    "SHOYA_WEB_UI_SOURCE",
                    format!("file://{}", fixture.display()),
                );
            }
            Command::new("sh")
                .arg(layout.join("sha"))
                .arg("web")
                .current_dir(&layout)
                .output()
                .expect("run sha web")
        };

        // Phase A: missing config gets created (cold provision under home_a).
        let out_a = run_web(&home_a, &home_a.join(".local/share"));
        // Phase B: pre-existing config stays untouched (reuse home_a's data).
        let out_b = run_web(&home_b, &home_a.join(".local/share"));
        unsafe {
            match old_home {
                Some(h) => std::env::set_var("HOME", h),
                None => std::env::remove_var("HOME"),
            }
            match old_xdg {
                Some(h) => std::env::set_var("XDG_DATA_HOME", h),
                None => std::env::remove_var("XDG_DATA_HOME"),
            }
            match old_path {
                Some(h) => std::env::set_var("PATH", h),
                None => std::env::remove_var("PATH"),
            }
            match old_src {
                Some(h) => std::env::set_var("SHOYA_WEB_UI_SOURCE", h),
                None => std::env::remove_var("SHOYA_WEB_UI_SOURCE"),
            }
        }

        let stdout_a = String::from_utf8_lossy(&out_a.stdout);
        assert!(
            out_a.status.success(),
            "seed run must exit 0 (stdout: {stdout_a:?} stderr: {:?})",
            String::from_utf8_lossy(&out_a.stderr)
        );
        let seeded =
            std::fs::read_to_string(home_a.join(".streamlit/config.toml")).expect("seeded config");
        assert_eq!(
            seeded, "[browser]\ngatherUsageStats = false\n",
            "missing config must be seeded with telemetry off"
        );
        assert!(
            !seeded.contains("[server]"),
            "seeded config must not set [server] keys, got: {seeded:?}"
        );
        let stdout_b = String::from_utf8_lossy(&out_b.stdout);
        assert!(
            out_b.status.success(),
            "reuse run must exit 0 (stdout: {stdout_b:?} stderr: {:?})",
            String::from_utf8_lossy(&out_b.stderr)
        );
        let kept =
            std::fs::read_to_string(home_b.join(".streamlit/config.toml")).expect("kept config");
        assert_eq!(kept, custom, "pre-existing config must stay byte-identical");
        let _ = std::fs::remove_dir_all(&root);
    }
}
