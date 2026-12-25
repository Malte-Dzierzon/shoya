//! shoya — a Ratatui TUI for AI-assisted Japanese→Thai/English/German light-novel translation.
//! Owns config load, terminal lifecycle, and async event fan-in.

// Needed for the refine agent's large `json!` tool schema.
#![recursion_limit = "256"]

// Module tree lives in the library root (`lib.rs`) so M9 benches and
// integration tests link the same code the binary runs. The `use` bindings
// below keep every existing `crate::<module>` path resolving.
use shoya::{app, config, doctor, headless, install_launcher, model, ui, update};

use std::time::Duration;

use futures::StreamExt;
use ratatui::DefaultTerminal;
use ratatui::crossterm::event::{
    DisableMouseCapture, EnableMouseCapture, Event, EventStream, KeyEventKind,
    KeyboardEnhancementFlags, PopKeyboardEnhancementFlags, PushKeyboardEnhancementFlags,
};
use ratatui::crossterm::execute;
use ratatui::crossterm::terminal::supports_keyboard_enhancement;

use crate::app::App;
use crate::model::{AppEvent, EventTx};

#[tokio::main(flavor = "multi_thread")]
async fn main() -> anyhow::Result<()> {
    // Reap a stale Windows self-update sidecar; no-op elsewhere.
    update::cleanup_stale_old_exe();

    // First-start layout reconcile: upgrades that bypassed `shoya update`
    // (an old updater pushing this binary, a tarball, a cargo build) leave
    // stale sibling binaries, copied launchers and Streamlit legacy
    // behind. Cheap stat-only scan; only acts on a legacy/stale finding.
    // Best-effort — manual `shoya update` stays the loud, unconditional
    // path (and subsumes this, so skip it there). Never runs for
    // target/debug test/dev builds (guard inside reconcile_startup).
    if !matches!(
        std::env::args().nth(1).as_deref(),
        Some("update" | "self-update" | "upgrade")
    ) && let Ok(exe) = std::env::current_exe()
    {
        let _ = shoya::ops::install_layout::reconcile_startup(
            &exe,
            std::env::var_os("PATH").as_deref(),
        );
    }

    // Subcommands run before the TUI: update/version/help must not require an API key.
    match std::env::args().nth(1).as_deref() {
        Some("update" | "self-update" | "upgrade") => {
            return update::run_self_update(config::load().release_channel).await;
        }
        Some("--version" | "-V" | "version") => {
            println!("shoya {}", update::version_string());
            return Ok(());
        }
        Some("--help" | "-h" | "help") => {
            print_help();
            return Ok(());
        }
        Some("doctor") => {
            return doctor::run();
        }
        Some("debug-monitor") => {
            return shoya::debug::monitor::run_debug_monitor().await;
        }
        Some("install-launcher") => {
            let rest: Vec<String> = std::env::args().skip(2).collect();
            return install_launcher::run(&rest);
        }
        Some("web") => {
            let rest: Vec<String> = std::env::args().skip(2).collect();
            return run_web(&rest).await;
        }
        Some("consistency-scan") => {
            let rest: Vec<String> = std::env::args().skip(2).collect();
            std::process::exit(shoya::workspace::consistency_scan::run_cli(&rest));
        }
        _ => {}
    }

    // Long-lived server mode: no TTY init, translate the shelf queue, then exit.
    // `--project <name>` selects one shelf entry; without it the most recently
    // modified project runs. Checked before TUI setup so a daemon never
    // touches the terminal.
    let args: Vec<String> = std::env::args().collect();
    let headless = args.iter().any(|a| a == "--headless");
    let project = args
        .iter()
        .position(|a| a == "--project")
        .and_then(|i| args.get(i + 1).cloned())
        .or_else(|| {
            args.iter().find_map(|a| {
                a.strip_prefix("--project=")
                    .filter(|v| !v.is_empty())
                    .map(str::to_string)
            })
        });
    if headless {
        let sel = headless::HeadlessSelection::from_args(&args);
        std::process::exit(headless::run_headless(project, sel).await);
    }
    if let Some(source) = import_source(&args) {
        let path = std::path::PathBuf::from(source);
        std::process::exit(headless::run_import_headless(path, project).await);
    }
    if args
        .iter()
        .any(|a| a == "--import" || a.starts_with("--import="))
    {
        eprintln!("shoya: import failed: --import needs a file path");
        std::process::exit(1);
    }
    if args.get(1).is_some_and(|first| first == "export") {
        if args.iter().any(|a| a == "--help" || a == "-h") {
            print_export_help();
            return Ok(());
        }
        let volume = args
            .iter()
            .position(|a| a == "--volume")
            .and_then(|i| args.get(i + 1))
            .and_then(|v| v.parse::<u32>().ok());
        let bilingual = args.iter().any(|a| a == "--bilingual");
        std::process::exit(headless::run_export_headless(project, volume, bilingual).await);
    }

    // An unambiguously single-column glyph set, for a locale that widens the
    // geometric shapes. `shoya doctor` recommends this when it detects one.
    // A Nerd Font-patched terminal can opt into icons instead; the saved
    // Appearance choice applies when neither override is set.
    let glyphs_var = config::env_var("HONYA_GLYPHS").unwrap_or_default();
    let glyphs_env: Option<ui::glyphs::GlyphSet> = if glyphs_var.eq_ignore_ascii_case("nerd")
        || config::env_truthy("HONYA_GLYPHS_NERD")
    {
        Some(ui::glyphs::GlyphSet::Nerd)
    } else if config::env_truthy("HONYA_GLYPHS_ASCII") || glyphs_var.eq_ignore_ascii_case("ascii") {
        Some(ui::glyphs::GlyphSet::Ascii)
    } else {
        None
    };
    if let Some(set) = glyphs_env {
        ui::glyphs::set_glyph_set(set);
    }

    let cfg = config::load();
    if glyphs_env.is_none() {
        ui::glyphs::set_glyph_set(ui::glyphs::GlyphSet::from_choice(cfg.glyph_set));
    }
    let (tx, rx) = tokio::sync::mpsc::unbounded_channel::<AppEvent>();
    let etx = EventTx(tx);
    let mut app = App::new(etx, cfg);
    app.bindings = app::keys::Bindings::load();

    app.init_recovery_prompt();

    app.init_onboarding();

    update::spawn_background_update(app.tx.clone(), app.cfg.update_mode, app.cfg.release_channel);

    // Restore the terminal before panic output; normal teardown does not run on panic.
    let prev_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let _ = execute!(
            std::io::stdout(),
            PopKeyboardEnhancementFlags,
            DisableMouseCapture
        );
        ratatui::restore();
        prev_hook(info);
    }));

    let mut terminal = ratatui::init();
    let _ = execute!(std::io::stdout(), EnableMouseCapture);
    // Enables distinct Ctrl+Tab codes where supported; release events are filtered out.
    let kbd_enhanced = supports_keyboard_enhancement().unwrap_or(false);
    if kbd_enhanced {
        let _ = execute!(
            std::io::stdout(),
            PushKeyboardEnhancementFlags(KeyboardEnhancementFlags::DISAMBIGUATE_ESCAPE_CODES)
        );
    }
    let result = run(&mut terminal, &mut app, rx).await;
    if kbd_enhanced {
        let _ = execute!(std::io::stdout(), PopKeyboardEnhancementFlags);
    }
    let _ = execute!(std::io::stdout(), DisableMouseCapture);
    ratatui::restore();

    if let Err(err) = &result {
        eprintln!("shoya: fatal error: {err:?}");
    }
    result
}

async fn run(
    terminal: &mut DefaultTerminal,
    app: &mut App,
    mut rx: tokio::sync::mpsc::UnboundedReceiver<AppEvent>,
) -> anyhow::Result<()> {
    use ratatui::buffer::Buffer;

    let mut events = EventStream::new();
    let mut ticker = tokio::time::interval(Duration::from_millis(100));
    ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

    let mut full = true;
    // Whether anything changed since the last frame. Mouse motion arrives far
    // faster than the frame budget and usually changes nothing, so a frame that
    // would be identical is skipped outright rather than re-diffed.
    let mut dirty = true;
    let mut sentinel = Buffer::empty(ratatui::layout::Rect::default());
    while app.running {
        // Drained before the paint so the warning toast, if any, shows on it.
        app.drain_clipboard(ui::clipboard::copy_to_clipboard);

        if dirty {
            present(terminal, app, full, &mut sentinel)?;
        }

        tokio::select! {
            _ = ticker.tick() => {
                app.on_tick();
                dirty = true;
                full = false;
            }
            maybe_event = events.next() => {
                match maybe_event {
                    Some(Ok(Event::Key(key))) if key.kind == KeyEventKind::Press => {
                        app.on_key(key);
                        dirty = true;
                    }
                    Some(Ok(Event::Mouse(me))) => dirty = app.on_mouse(me),
                    Some(Ok(Event::Resize(_, _))) => dirty = true,
                    Some(Ok(_)) => {}
                    // Stream ended or errored: `next()` would stay ready and
                    // spin the loop at 100% CPU. Exit the loop instead.
                    Some(Err(_)) | None => break,
                }
                if dirty {
                    full = true;
                }
            }
            maybe_app = rx.recv() => {
                match maybe_app {
                    Some(ev) => {
                        app.on_app_event(ev);
                        dirty = true;
                        full = true;
                    }
                    // All senders gone (the `App` itself holds one while
                    // running): waiting again would busy-spin.
                    None => break,
                }
            }
        }
    }
    Ok(())
}

/// Full-repaint diff "previous" cell (`\0` panics in ratatui 0.30.2+ debug builds).
const FULL_REPAINT_DIFF_SENTINEL: &str = "\u{FFFD}";

fn present(
    terminal: &mut DefaultTerminal,
    app: &mut App,
    full: bool,
    sentinel: &mut ratatui::buffer::Buffer,
) -> anyhow::Result<()> {
    use ratatui::backend::Backend;
    use ratatui::buffer::{Buffer, Cell};

    terminal.autoresize()?;
    {
        let mut frame = terminal.get_frame();
        app.render(&mut frame);
    }
    if full {
        let buf = terminal.current_buffer_mut().clone();
        if sentinel.area != buf.area {
            *sentinel = Buffer::filled(buf.area, Cell::new(FULL_REPAINT_DIFF_SENTINEL));
        }
        terminal
            .backend_mut()
            .draw(sentinel.diff(&buf).into_iter())?;
    } else {
        terminal.flush()?;
    }
    terminal.hide_cursor()?;
    terminal.swap_buffers();
    terminal.backend_mut().flush()?;
    Ok(())
}

fn import_source(args: &[String]) -> Option<String> {
    args.iter()
        .position(|a| a == "--import")
        .and_then(|i| args.get(i + 1).cloned())
        .filter(|v| !v.is_empty() && !v.starts_with('-'))
        .or_else(|| {
            args.iter().find_map(|a| {
                a.strip_prefix("--import=")
                    .filter(|v| !v.is_empty())
                    .map(str::to_string)
            })
        })
}

fn print_export_help() {
    println!("shoya export — render a project without a terminal\n");
    println!("USAGE:");
    println!("    shoya export --project <dir|name> [--volume <n>] [--bilingual]\n");
    println!("    Renders Markdown + EPUB + DOCX into <project>/exports/.");
    println!("    --project takes a project directory or a shelf filter;");
    println!("    without --volume every volume with chapters is exported.");
    println!("    Exit 0 = done, 1 = fatal error.");
}
fn print_web_help() {
    println!(
        "shoya web — Solid web UI (Overview, Project, Monitor, Lexicon, QA & Reader, Settings)\n"
    );
    println!("USAGE:");
    println!("    shoya web [--port <n>] [--shelf <dir>] [--dist <dir>]");
    println!("    Binds 127.0.0.1 (default port 4317; 0 picks a free port).");
    println!("    --shelf  Shelf root to scan (default: $SHOYA_SHELF or cwd).");
    println!("    --dist   Frontend build dir (default: $SHOYA_WEB_DIST or ./web/dist).");
    println!("    Exit 0 = stopped cleanly (Ctrl-C), 1 = fatal error.");
}

/// `shoya web` entry: parse flags, resolve shelf/config/dist, serve.
/// Full-parity UI (Scheibe 1): reads plus guarded writes, runs via
/// detached headless spawns; dist embedded at build time when absent.
async fn run_web(rest: &[String]) -> anyhow::Result<()> {
    if rest.iter().any(|a| a == "--help" || a == "-h") {
        print_web_help();
        return Ok(());
    }
    let mut port: u16 = 4317;
    let mut shelf: Option<String> = None;
    let mut dist: Option<String> = None;
    let mut i = 0;
    while i < rest.len() {
        let arg = rest[i].as_str();
        let (flag, inline) = match arg.split_once('=') {
            Some((flag, value)) => (flag, Some(value.to_string())),
            None => (arg, None),
        };
        let value = |i: &mut usize| -> anyhow::Result<String> {
            if let Some(value) = &inline {
                return Ok(value.clone());
            }
            *i += 1;
            rest.get(*i)
                .cloned()
                .ok_or_else(|| anyhow::anyhow!("shoya web: {flag} needs a value (try --help)"))
        };
        match flag {
            "--port" => {
                let raw = value(&mut i)?;
                port = raw
                    .parse()
                    .map_err(|_| anyhow::anyhow!("shoya web: invalid --port {raw:?}"))?;
            }
            "--shelf" => shelf = Some(value(&mut i)?),
            "--dist" => dist = Some(value(&mut i)?),
            other => anyhow::bail!("shoya web: unknown argument {other:?} (try --help)"),
        }
        i += 1;
    }
    let static_dir = shoya::web::resolve_static_dir(dist.as_deref());
    if static_dir.is_none() && shoya::web::static_files::EMBEDDED_DIST.is_empty() {
        eprintln!(
            "shoya web: no frontend build found — APIs still serve, pages need `npm run build` in web/ (or --dist)"
        );
    }
    let state = shoya::web::WebState::new(
        shoya::web::resolve_shelf(shelf.as_deref()),
        config::config_dir(),
        static_dir,
    );
    let addr = std::net::SocketAddr::from(([127, 0, 0, 1], port));
    shoya::web::serve(state, addr).await
}

fn print_help() {
    println!("shoya — AI-assisted Japanese → Thai / English / German light-novel translation\n");
    println!("USAGE:");
    println!("    shoya             Launch the TUI in the current directory");
    println!("    shoya --headless [--project <name>] [--volume <n>] [--chapter <n>]");
    println!(
        "                      Run the shelf queue without a terminal, then exit (0 = done, 1 = fatal)."
    );
    println!(
        "                      --volume / --chapter / --chapters <csv> restrict the run to those"
    );
    println!("                      chapters (explicit chapters run whatever their status).");
    println!("    shoya --no-translation-memory");
    println!("                      Disable the exact-match translation memory (default: on).");
    println!("    shoya --import <file> [--project <name>]");
    println!("                      Import <file> as a new project without a terminal, then exit");
    println!("    shoya export --project <dir|name> [--volume <n>] [--bilingual]");
    println!(
        "                      Render Markdown + EPUB + DOCX into <project>/exports/ without a terminal"
    );
    println!(
        "    shoya consistency-scan <project> [--apply] [--strict] [--volume <n>] [--json <path>] [--md <path>]"
    );
    println!(
        "                      Post-hoc drift scan of translated chapters vs CHARACTERS/GLOSSARY renderings (dry-run default; --apply retro-fixes)"
    );
    println!(
        "                      Writes consistency-report.md/.json into the project; --strict exits 1 when drift is found"
    );
    println!(
        "    shoya update      Update shoya to the latest release (aliases: self-update, upgrade)"
    );
    println!(
        "                      On the dev channel (Settings), builds the latest git commit from source"
    );
    println!("    shoya --version   Print the version");
    println!("    shoya install-launcher [--prefix DIR] [--force] [--dry-run]");
    println!(
        "                      Link the sha launcher into ~/.local/bin (once for cargo-install users)"
    );
    println!("    shoya debug-monitor");
    println!(
        "                      Second-terminal live monitor (events, API calls, tool calls); started via `sha debug`"
    );
    println!("    shoya web [--port <n>] [--shelf <dir>] [--dist <dir>]");
    println!(
        "                      Solid web UI (Overview/Project/Monitor/Lexicon/QA/Settings) on 127.0.0.1:4317"
    );
    println!("    shoya --help      Show this help\n");
    println!("FIRST RUN:");
    println!("    No API key? Just launch — the in-app Welcome guides you through setup,");
    println!("    or try the bundled sample project to explore offline.\n");
    println!("ENVIRONMENT (SHOYA_* is current; HONYA_* still works as a deprecated fallback):");
    println!("    SHOYA_API_KEY / OPENROUTER_API_KEY   OpenRouter key (overrides saved config)");
    println!(
        "    SHOYA_TOKENROUTER_API_KEY / TOKENROUTER_API_KEY   Tokenrouter key (overrides saved config)"
    );
    println!(
        "    SHOYA_OPENCODE_API_KEY / OPENCODE_API_KEY         OpenCodeGo key (overrides saved config)"
    );
    println!("    SHOYA_GOOGLE_API_KEY / GEMINI_API_KEY / GOOGLE_API_KEY   Google Gemini key");
    println!("    SHOYA_CLOUDFLARE_ACCOUNT_ID / CLOUDFLARE_ACCOUNT_ID     Cloudflare account id");
    println!(
        "    SHOYA_CLOUDFLARE_API_TOKEN / CLOUDFLARE_API_TOKEN       Cloudflare Workers AI token"
    );
    println!(
        "    SHOYA_TYPESAFE_API_KEY / TYPESAFE_API_KEY               TypeSafe key (System One review gate)"
    );
    println!(
        "    SHOYA_NO_UPDATE_CHECK                Disable the startup update check / auto-update"
    );
    println!(
        "    SHOYA_SESSION_DIR                    Override the crash-recovery checkpoint directory"
    );
    println!(
        "    SHOYA_SESSION_FILE                   Legacy: use the file's parent as SHOYA_SESSION_DIR"
    );
}

#[cfg(test)]
mod present_tests {
    use ratatui::buffer::{Buffer, Cell};
    use ratatui::layout::Rect;

    // Full repaint clears stale cells except a wide grapheme's trailing cell.
    #[test]
    fn full_repaint_covers_all_cells_but_wide_char_trailing() {
        let area = Rect::new(0, 0, 6, 1);
        let mut buf = Buffer::filled(area, Cell::new(" "));
        buf[(0, 0)].set_symbol("A"); // narrow
        buf[(1, 0)].set_symbol("の"); // wide: occupies cols 1-2
        // Col 3 is the wide trailing cell; cols 4-5 model stale ghosts.

        let sentinel = Buffer::filled(area, Cell::new(super::FULL_REPAINT_DIFF_SENTINEL));
        let cols: Vec<u16> = sentinel.diff(&buf).into_iter().map(|(x, _, _)| x).collect();

        assert!(cols.contains(&0), "narrow cell must be emitted");
        assert!(cols.contains(&1), "wide char anchor must be emitted");
        assert!(
            !cols.contains(&2),
            "wide char trailing cell must be skipped"
        );
        assert!(
            cols.contains(&4),
            "blank cell must be emitted to clear ghosts"
        );
        assert!(
            cols.contains(&5),
            "blank cell must be emitted to clear ghosts"
        );
    }
}
