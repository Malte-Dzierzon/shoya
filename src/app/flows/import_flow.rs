//! Import flows: scaffold a project tree from a source file (EPUB via the
//! cleanse/segment pipeline, anything else via MarkItDown), plus the
//! volume-image refresh that re-resolves EPUB image links into existing chapters.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};

use crate::model::{AppEvent, EventTx, LogLevel, ModelSet};
use crate::workspace::Workspace;

use crate::app::progress::{slugify, working_root};

/// Import driver: scaffold the tree, convert the selected source to Markdown,
/// write raw/ (+ translated/ for image-only), emit ImportProgress. Returns the slug.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn run_import(
    source: PathBuf,
    dest: PathBuf,
    title: String,
    translated_title: String,
    vol: u32,
    models: ModelSet,
    target_language: crate::model::TargetLanguage,
    synopsis_raw: String,
    translated_synopsis: String,
    append: bool,
    tx: &EventTx,
    system_one: Option<crate::llm::decisions::SystemOneHandle>,
) -> anyhow::Result<String> {
    if !crate::document_import::is_supported_import_path(&source) {
        anyhow::bail!("unsupported import source: {}", source.display());
    }

    let slug = dest
        .file_name()
        .and_then(|s| s.to_str())
        .map(|s| s.to_string())
        .unwrap_or_else(|| slugify(&title));

    // Append mode targets an existing project/volume, so scaffolding and the
    // title/synopsis/source-metadata writes are skipped — only new chapters land.
    if !append {
        // Scaffold on a blocking thread so the fs work never stalls the runtime.
        let dest = dest.clone();
        let title = title.clone();
        let models = models.clone();
        tokio::task::spawn_blocking(move || {
            crate::workspace::scaffold::create_project_for_language(
                &dest,
                &title,
                &models,
                vol,
                target_language,
            )?;
            let ws = Workspace::new(dest.clone(), vol);
            // Persist the wizard's translated title / volume synopsis (if any); empty
            // means skipped, and never clobbers an existing merge target's title.
            if !translated_title.trim().is_empty() {
                crate::workspace::scaffold::set_title(&ws, &title, &translated_title)?;
            }
            if !synopsis_raw.trim().is_empty() || !translated_synopsis.trim().is_empty() {
                crate::workspace::volume::set_synopsis(&ws, &synopsis_raw, &translated_synopsis)?;
            }
            Ok::<(), std::io::Error>(())
        })
        .await??;
    }

    if crate::document_import::is_epub_path(&source) {
        run_epub_import(source, dest.clone(), vol, append, tx, system_one.as_ref()).await?;
    } else {
        run_markitdown_import(source, dest.clone(), title, vol, append, tx).await?;
    }

    Ok(slug)
}

async fn run_epub_import(
    epub: PathBuf,
    dest: PathBuf,
    vol: u32,
    append: bool,
    tx: &EventTx,
    system_one: Option<&crate::llm::decisions::SystemOneHandle>,
) -> anyhow::Result<()> {
    let prepared = prepare_epub_import(
        epub.clone(),
        dest.join(".epub_work"),
        dest.join("images"),
        vol,
        tx,
        system_one,
    )
    .await?;
    let ws = Workspace::new(dest.clone(), vol);
    let base = if append {
        crate::workspace::translation::max_chapter_number(&ws)
    } else {
        crate::workspace::volume::set_source_metadata(
            &ws,
            epub_source_metadata(&prepared.metadata, &epub),
        )?;
        0
    };

    for (idx, chapter) in prepared.chapters.iter().enumerate() {
        write_import_chapter(
            &ws,
            base + (idx + 1) as u32,
            &chapter.body,
            chapter.image_only,
        )?;
    }
    // Per-volume faithful-export sources: byte-copy of the EPUB plus the
    // chapter -> spine hrefs map. Best-effort; export falls back to the
    // template builder when either is absent (old projects).
    {
        let vol_original = ws.vol_dir.join("original.epub");
        // M1.1: skip the copy when the stored original is this exact file
        // (same byte size + mtime) — re-imports of an unchanged EPUB skip
        // the full copy; a replaced source still recopies.
        let same = file_fingerprint(&epub)
            .and_then(|src| file_fingerprint(&vol_original).map(|dst| src == dst))
            .unwrap_or(false);
        if !same
            && let Err(e) = std::fs::copy(&epub, &vol_original)
        {
            tx.send(AppEvent::Log {
                level: LogLevel::Warn,
                msg: format!("could not store original.epub: {e}"),
            });
        }
        let mut map: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for (idx, chapter) in prepared.chapters.iter().enumerate() {
            let ch = base + (idx + 1) as u32;
            if !chapter.spine_hrefs.is_empty() {
                map.insert(ch.to_string(), chapter.spine_hrefs.clone());
            }
        }
        if let Err(e) = crate::workspace::volume::set_chapter_spine(&ws, map) {
            tx.send(AppEvent::Log {
                level: LogLevel::Warn,
                msg: format!("could not store spine map: {e}"),
            });
        }
    }
    if !append {
        // Store the detected source language for prompt/audit branching.
        if let Err(e) = crate::workspace::scaffold::set_source_language(&dest, prepared.source) {
            tx.send(AppEvent::Log {
                level: LogLevel::Warn,
                msg: format!("could not store source language: {e}"),
            });
        }
    }

    Ok(())
}

/// (byte size, mtime) fingerprint of a file, or `None` when unreadable.
/// Used to skip redundant copies/extracts (M1.1); callers treat `None` as
/// "different" so unreadable metadata never skips real work.
fn file_fingerprint(path: &Path) -> Option<(u64, std::time::SystemTime)> {
    let meta = std::fs::metadata(path).ok()?;
    Some((meta.len(), meta.modified().ok()?))
}

struct PreparedEpubImport {
    metadata: crate::epub::Metadata,
    image_count: usize,
    chapters: Vec<PreparedImportChapter>,
    source: crate::model::SourceLanguage,
}

struct PreparedImportChapter {
    body: String,
    image_only: bool,
    spine_hrefs: Vec<String>,
}

async fn prepare_epub_import(
    epub: PathBuf,
    work_dir: PathBuf,
    images_dir: PathBuf,
    vol: u32,
    tx: &EventTx,
    system_one: Option<&crate::llm::decisions::SystemOneHandle>,
) -> anyhow::Result<PreparedEpubImport> {
    use crate::epub::import::import_with_media_prefixed;
    use crate::epub::paths::{dir_of, resolve_href};

    tx.send(AppEvent::ImportProgress {
        done: 0,
        total: 0,
        label: "extracting epub".to_string(),
    });

    let image_prefix = volume_image_prefix(vol);
    let (book, media) = {
        let epub = epub.clone();
        let work_dir = work_dir.clone();
        let images_dir = images_dir.clone();
        tokio::task::spawn_blocking(move || {
            import_with_media_prefixed(&epub, &work_dir, &images_dir, "images", &image_prefix)
        })
        .await?
        .map_err(|e| anyhow::anyhow!("epub: {e}"))?
    };

    let metadata = book.metadata.clone();
    let image_count = media.written.len();
    let doc_paths: Vec<String> = book
        .reading_order_paths()
        .into_iter()
        .map(|s| s.to_string())
        .collect();
    let total = doc_paths.len();

    let mut toc_titles: HashMap<String, String> = HashMap::new();
    for t in &book.toc {
        let title = t.title.trim();
        if !title.is_empty() {
            toc_titles
                .entry(t.content_path.clone())
                .or_insert_with(|| title.to_string());
        }
    }

    // Cleanse every spine doc, segment into logical chapters, then write them.
    // Reads + HTML cleanse overlap (bounded); the commit below polls spine by
    // spine, so progress events and `docs` keep the original order and the
    // segmentation downstream is byte-identical to the sequential loop.
    let concurrency = std::thread::available_parallelism()
        .map(|n| (n.get() / 2).clamp(2, 8))
        .unwrap_or(4);
    let throttle = std::sync::Arc::new(tokio::sync::Semaphore::new(concurrency));
    // One shared clone: per-doc image lookups are read-only.
    let media_map = std::sync::Arc::new(media.by_resolved_path.clone());
    let mut handles = Vec::with_capacity(total);
    for (i, archive_path) in doc_paths.iter().enumerate() {
        let throttle = std::sync::Arc::clone(&throttle);
        let media_map = std::sync::Arc::clone(&media_map);
        let disk = book.disk_path(archive_path);
        let archive_path = archive_path.clone();
        let toc_title = toc_titles.get(&archive_path).cloned();
        handles.push(tokio::spawn(async move {
            // Admission only; the semaphore is never closed, so this cannot fail.
            let _permit = throttle.acquire_owned().await.ok();
            let html = match tokio::fs::read_to_string(&disk).await {
                Ok(h) => h,
                // Non-text content docs (rare) are skipped rather than fatal.
                Err(_) => return (i, None),
            };
            let base_dir = dir_of(&archive_path);
            let image_map: HashMap<String, String> = collect_img_srcs(&html)
                .into_iter()
                .map(|src| {
                    // Resolve archive-relative, look up the dedup-safe basename; fall back to raw.
                    let resolved = resolve_href(&base_dir, &src);
                    let file = media_map
                        .get(&resolved)
                        .cloned()
                        .unwrap_or_else(|| base_name(&resolved));
                    (src, file)
                })
                .collect();
            let md = crate::cleanse::xhtml_to_markdown_for_source(
                &html,
                &image_map,
                crate::model::SourceLanguage::detect(&html),
            );
            let doc = crate::epub::segment::DocInput {
                archive_path: archive_path.clone(),
                markdown: md,
                toc_title: toc_title
                    .or_else(|| crate::cleanse::leading_image_title(&html))
                    .or_else(|| crate::cleanse::leading_prose_title(&html)),
                internal_link_count: count_internal_xhtml_links(&html),
                body_class: body_class(&html),
            };
            (i, Some(doc))
        }));
    }
    let mut docs: Vec<crate::epub::segment::DocInput> = Vec::with_capacity(total);
    for (i, handle) in handles.into_iter().enumerate() {
        // A task only fails when its cleanse panicked, exactly where the old
        // sequential loop would have unwound: resume instead of silently
        // dropping a chapter.
        let (_, doc) = match handle.await {
            Ok(done) => done,
            Err(e) => std::panic::resume_unwind(e.into_panic()),
        };
        match doc {
            Some(doc) => {
                docs.push(doc);
                tx.send(AppEvent::ImportProgress {
                    done: i + 1,
                    total,
                    label: format!("cleansing {}/{}", i + 1, total),
                });
            }
            None => {
                tx.send(AppEvent::ImportProgress {
                    done: i + 1,
                    total,
                    label: format!("skip {}", base_name(&doc_paths[i])),
                });
            }
        }
        tokio::task::yield_now().await;
    }

    // One classification pass over the whole spine, before any grouping: the
    // per-publisher thresholds only guess at what this answers directly.
    let roles = match crate::epub::judge::classify_spine(system_one, &docs).await {
        Some(out) => {
            // An import is not a run, so there is no usage accumulator to fold
            // into here; the log line is where this spend is accounted for.
            tx.send(AppEvent::Log {
                level: LogLevel::Info,
                msg: format!("{} ({} tok)", out.summary, out.usage.total_tokens),
            });
            out.roles
        }
        None => Vec::new(),
    };
    let sample: String = docs.iter().map(|d| d.markdown.as_str()).collect();
    let source = crate::model::SourceLanguage::detect(&sample);
    let chapters = crate::epub::segment::segment_with_roles_for_source(&docs, &roles, source);
    let chapters = chapters
        .iter()
        .map(|lc| match lc.kind {
            crate::epub::segment::LogicalKind::ImageOnly => PreparedImportChapter {
                body: lc.body.clone(),
                image_only: true,
                spine_hrefs: lc.spine_hrefs.clone(),
            },
            crate::epub::segment::LogicalKind::Prose => PreparedImportChapter {
                body: match &lc.title {
                    Some(t) => format!("# {t}\n\n{}", lc.body),
                    None => lc.body.clone(),
                },
                image_only: false,
                spine_hrefs: lc.spine_hrefs.clone(),
            },
        })
        .collect();

    Ok(PreparedEpubImport {
        metadata,
        image_count,
        chapters,
        source: crate::model::SourceLanguage::detect(&sample),
    })
}

#[derive(Default)]
pub(crate) struct RefreshImageReport {
    pub(crate) images: usize,
    pub(crate) raw_files: usize,
    pub(crate) translated_files: usize,
}

pub(crate) async fn run_volume_image_refresh(
    source: PathBuf,
    dest: PathBuf,
    vol: u32,
    tx: &EventTx,
    system_one: Option<&crate::llm::decisions::SystemOneHandle>,
) -> anyhow::Result<RefreshImageReport> {
    let work_dir = dest
        .join(".epub_image_refresh")
        .join(format!("Vol_{vol:02}"));
    let _ = tokio::fs::remove_dir_all(&work_dir).await;
    let prepared = prepare_epub_import(
        source.clone(),
        work_dir,
        dest.join("images"),
        vol,
        tx,
        system_one,
    )
    .await?;
    let ws = Workspace::new(dest, vol);
    crate::workspace::volume::set_source_metadata(
        &ws,
        epub_source_metadata(&prepared.metadata, &source),
    )?;

    let mut report = RefreshImageReport {
        images: prepared.image_count,
        ..Default::default()
    };
    let total = prepared.chapters.len();
    for (idx, chapter) in prepared.chapters.iter().enumerate() {
        let ch = (idx + 1) as u32;
        let images = markdown_image_basenames(&chapter.body);
        if !images.is_empty() {
            if rewrite_markdown_image_file(&ws.raw(ch), &images)? {
                report.raw_files += 1;
            }
            if rewrite_markdown_image_file(&ws.translated(ch), &images)? {
                report.translated_files += 1;
            }
        }
        tx.send(AppEvent::ImportProgress {
            done: idx + 1,
            total,
            label: format!("rewriting image links {}/{}", idx + 1, total),
        });
        tokio::task::yield_now().await;
    }

    Ok(report)
}

async fn run_markitdown_import(
    source: PathBuf,
    dest: PathBuf,
    title: String,
    vol: u32,
    append: bool,
    tx: &EventTx,
) -> anyhow::Result<()> {
    let source_name = source
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("source")
        .to_string();
    tx.send(AppEvent::ImportProgress {
        done: 0,
        total: 0,
        label: format!("converting {source_name}"),
    });

    let progress_tx = tx.clone();
    let converted = tokio::task::spawn_blocking(move || {
        crate::document_import::convert_markitdown_path(&source, &title, move |progress| {
            progress_tx.send(AppEvent::ImportProgress {
                done: 0,
                total: 0,
                label: format!("markitdown · {progress}"),
            });
        })
    })
    .await??;

    if converted.degraded {
        tx.send(AppEvent::Log {
            level: LogLevel::Warn,
            msg: format!("{source_name}: MarkItDown reported a degraded conversion"),
        });
    }

    let ws = Workspace::new(dest, vol);
    let base = if append {
        crate::workspace::translation::max_chapter_number(&ws)
    } else {
        0
    };
    let total = converted.chapters.len();
    if total == 0 {
        anyhow::bail!("MarkItDown produced no chapters");
    }
    if !append {
        // Detect once over the converted text; same heuristic as the EPUB path.
        let sample: String = converted.chapters.iter().map(|c| c.body.as_str()).collect();
        let source = crate::model::SourceLanguage::detect(&sample);
        if let Err(e) = crate::workspace::scaffold::set_source_language(&ws.root, source) {
            tx.send(AppEvent::Log {
                level: LogLevel::Warn,
                msg: format!("could not store source language: {e}"),
            });
        }
    }
    for (idx, chapter) in converted.chapters.iter().enumerate() {
        let ch_number = base + (idx + 1) as u32;
        write_import_chapter(&ws, ch_number, &chapter.body, chapter.image_only)?;
        tx.send(AppEvent::ImportProgress {
            done: idx + 1,
            total,
            label: format!("writing chapter {}/{}", idx + 1, total),
        });
        tokio::task::yield_now().await;
    }

    Ok(())
}

fn write_import_chapter(
    ws: &Workspace,
    chapter: u32,
    body: &str,
    image_only: bool,
) -> std::io::Result<()> {
    crate::workspace::translation::write_raw(ws, chapter, body)?;
    if image_only {
        crate::workspace::translation::write_image_only(ws, chapter, body)?;
    }
    Ok(())
}

const SOURCE_FILE_METADATA_KEY: &str = "Source file";

fn epub_source_metadata(
    metadata: &crate::epub::Metadata,
    source: &Path,
) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    out.insert(
        SOURCE_FILE_METADATA_KEY.to_string(),
        source_file_display(source),
    );
    insert_metadata(&mut out, "Title", metadata.title.as_deref());
    if metadata.authors.is_empty() {
        insert_metadata(&mut out, "Authors", metadata.creator.as_deref());
    } else {
        out.insert("Authors".to_string(), metadata.authors.join(", "));
    }
    insert_metadata(&mut out, "Language", metadata.language.as_deref());
    insert_metadata(&mut out, "Publisher", metadata.publisher.as_deref());
    insert_metadata(&mut out, "Date", metadata.date.as_deref());
    insert_metadata(&mut out, "Description", metadata.description.as_deref());
    insert_metadata(&mut out, "Identifier", metadata.identifier.as_deref());
    insert_metadata(
        &mut out,
        "Cover image",
        metadata.cover_image_path.as_deref(),
    );
    out
}

fn source_file_display(source: &Path) -> String {
    std::fs::canonicalize(source)
        .unwrap_or_else(|_| source.to_path_buf())
        .to_string_lossy()
        .into_owned()
}

pub(crate) fn volume_source_file(ws: &Workspace) -> Option<PathBuf> {
    let data = crate::workspace::volume::load(ws);
    data.source_metadata
        .get(SOURCE_FILE_METADATA_KEY)
        .map(PathBuf::from)
        .map(|path| {
            if path.is_absolute() {
                path
            } else {
                ws.root.join(path)
            }
        })
}

pub(crate) fn epub_source_files() -> Vec<(PathBuf, u64)> {
    crate::workspace::scan::find_unimported_epubs(&working_root())
}
pub(crate) fn volume_image_prefix(vol: u32) -> String {
    format!("vol{vol}_")
}

pub(crate) fn rewrite_markdown_image_file(path: &Path, image_names: &[String]) -> std::io::Result<bool> {
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(e),
    };
    let (updated, rewrites) = rewrite_markdown_image_links(&text, image_names);
    if rewrites == 0 || updated == text {
        return Ok(false);
    }
    crate::workspace::data_block::atomic_write(path, &updated)?;
    Ok(true)
}

pub(crate) fn markdown_image_basenames(markdown: &str) -> Vec<String> {
    let mut names = Vec::new();
    for target in markdown_image_targets(markdown) {
        if let Some(name) = image_target_basename(target) {
            names.push(name.to_string());
        }
    }
    names
}

pub(crate) fn rewrite_markdown_image_links(markdown: &str, image_names: &[String]) -> (String, usize) {
    let mut out = String::with_capacity(markdown.len());
    let mut cursor = 0;
    let mut search = 0;
    let mut image_idx = 0;
    let mut rewrites = 0;

    while let Some(rel_start) = markdown[search..].find("![") {
        let start = search + rel_start;
        let Some(label_end_rel) = markdown[start + 2..].find("](") else {
            break;
        };
        let target_start = start + 2 + label_end_rel + 2;
        let Some(target_end_rel) = markdown[target_start..].find(')') else {
            break;
        };
        let target_end = target_start + target_end_rel;
        let target = &markdown[target_start..target_end];
        if image_target_basename(target).is_some() {
            if let Some(new_name) = image_names.get(image_idx) {
                out.push_str(&markdown[cursor..target_start]);
                out.push_str(&rewrite_image_target(target, new_name));
                cursor = target_end;
                rewrites += 1;
            }
            image_idx += 1;
        }
        search = target_end + 1;
    }

    out.push_str(&markdown[cursor..]);
    (out, rewrites)
}

fn markdown_image_targets(markdown: &str) -> Vec<&str> {
    let mut targets = Vec::new();
    let mut search = 0;
    while let Some(rel_start) = markdown[search..].find("![") {
        let start = search + rel_start;
        let Some(label_end_rel) = markdown[start + 2..].find("](") else {
            break;
        };
        let target_start = start + 2 + label_end_rel + 2;
        let Some(target_end_rel) = markdown[target_start..].find(')') else {
            break;
        };
        let target_end = target_start + target_end_rel;
        targets.push(&markdown[target_start..target_end]);
        search = target_end + 1;
    }
    targets
}

fn image_target_basename(target: &str) -> Option<&str> {
    let path = target_path_part(target);
    let lower = path.to_ascii_lowercase();
    if lower.contains("://") || (!lower.contains("/images/") && !lower.starts_with("images/")) {
        return None;
    }
    let name = path.rsplit('/').next().unwrap_or(path);
    (!name.is_empty()).then_some(name)
}

fn rewrite_image_target(target: &str, new_basename: &str) -> String {
    let path = target_path_part(target);
    let suffix = &target[path.len()..];
    let prefix = path
        .rfind('/')
        .map(|idx| &path[..=idx])
        .unwrap_or("../../images/");
    format!("{prefix}{new_basename}{suffix}")
}

fn target_path_part(target: &str) -> &str {
    let query = target.find('?');
    let fragment = target.find('#');
    let end = match (query, fragment) {
        (Some(q), Some(f)) => q.min(f),
        (Some(q), None) => q,
        (None, Some(f)) => f,
        (None, None) => target.len(),
    };
    &target[..end]
}

pub(crate) fn insert_metadata(out: &mut BTreeMap<String, String>, key: &str, value: Option<&str>) {
    if let Some(value) = value.map(str::trim).filter(|value| !value.is_empty()) {
        out.insert(key.to_string(), value.to_string());
    }
}

/// Count `<a href="…​.xhtml…">` links in raw HTML — the in-spine TOC/nav signal.
pub(crate) fn count_internal_xhtml_links(html: &str) -> usize {
    let lower = html.to_ascii_lowercase();
    let mut count = 0;
    let mut rest = lower.as_str();
    while let Some(p) = rest.find("<a") {
        let after = &rest[p + 2..];
        // Confirm a real <a tag start (next char whitespace or '>').
        let is_tag = after
            .chars()
            .next()
            .map(|c| c.is_whitespace() || c == '>')
            .unwrap_or(false);
        let end = after.find('>').unwrap_or(after.len());
        let tag = &after[..end];
        if is_tag && tag.contains("href") && tag.contains(".xhtml") {
            count += 1;
        }
        rest = &after[end..];
    }
    count
}

/// First `<body class="…">` value, if any (segmenter's nav/TOC + page-kind hint).
pub(crate) fn body_class(html: &str) -> Option<String> {
    let lower = html.to_ascii_lowercase();
    let pos = lower.find("<body")?;
    let rest = &html[pos..];
    let end = rest.find('>').map(|e| e + 1).unwrap_or(rest.len());
    extract_attr(&rest[..end], "class")
}

/// Extract the trailing path component of a '/'-separated archive path.
pub(crate) fn base_name(path: &str) -> String {
    path.rsplit('/').next().unwrap_or(path).to_string()
}

/// Cheap scan for raw `<img>` / SVG `<image>` source strings.
pub(crate) fn collect_img_srcs(html: &str) -> Vec<String> {
    let mut out = Vec::new();
    let bytes = html.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        // Check `<image` first so SVG tags do not get caught as `<img`.
        let rest = &bytes[i..];
        let (matched, prefer_src) = if rest.starts_with(b"<image") {
            (true, false)
        } else if rest.starts_with(b"<img") {
            (true, true)
        } else {
            (false, false)
        };
        if matched {
            let tag_end = html[i..].find('>').map(|e| i + e).unwrap_or(bytes.len());
            let tag = &html[i..tag_end];
            let src = if prefer_src {
                extract_attr(tag, "src")
                    .or_else(|| extract_attr(tag, "xlink:href"))
                    .or_else(|| extract_attr(tag, "href"))
            } else {
                extract_attr(tag, "xlink:href")
                    .or_else(|| extract_attr(tag, "href"))
                    .or_else(|| extract_attr(tag, "src"))
            };
            if let Some(src) = src {
                out.push(src);
            }
            i = tag_end + 1;
        } else {
            i += 1;
        }
    }
    out
}

/// Pull `attr="value"` (or `attr='value'`) out of a tag fragment.
fn extract_attr(tag: &str, attr: &str) -> Option<String> {
    let lower = tag.to_ascii_lowercase();
    let key = format!("{attr}=");
    let pos = lower.find(&key)?;
    let after = &tag[pos + key.len()..];
    let bytes = after.as_bytes();
    let first = *bytes.first()?;
    if first == b'"' || first == b'\'' {
        let quote = first as char;
        let rest = &after[1..];
        let end = rest.find(quote)?;
        Some(rest[..end].to_string())
    } else {
        // Unquoted: read until whitespace or tag end.
        let end = after
            .find(|c: char| c.is_whitespace() || c == '>' || c == '/')
            .unwrap_or(after.len());
        Some(after[..end].to_string())
    }
}
