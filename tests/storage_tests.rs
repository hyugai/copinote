use std::fs;
use std::path::PathBuf;

use copinote::config::Config;
use copinote::domain::{
    NormalizedRect, Underline, extract_underline_links, format_underline_quote, slugify,
};
use copinote::error::StorageError;
use copinote::storage::Repository;
use tempfile::TempDir;

fn setup_repo() -> (TempDir, Repository) {
    let dir = TempDir::new().expect("temp dir");
    let config = Config::for_repo_root(dir.path());
    let repo = Repository::init(config).expect("init repo");
    (dir, repo)
}

fn write_fake_pdf(dir: &TempDir, name: &str, body: &[u8]) -> PathBuf {
    let path = dir.path().join(name);
    fs::write(&path, body).expect("write fake pdf");
    path
}

#[test]
fn initializes_copinote_storage_root() {
    let (dir, repo) = setup_repo();
    assert_eq!(repo.config().storage_root, dir.path().join(".copinote"));
    assert!(dir.path().join(".copinote").is_dir());
    assert!(dir.path().join(".copinote/projects").is_dir());
}

#[test]
fn discovers_repo_root_from_nested_directory() {
    let (dir, _repo) = setup_repo();
    fs::write(dir.path().join("Cargo.toml"), "[package]\nname = \"x\"\n").unwrap();
    let nested = dir.path().join("a/b/c");
    fs::create_dir_all(&nested).unwrap();

    let discovered = Config::discover_from(&nested);
    assert_eq!(discovered.storage_root, dir.path().join(".copinote"));
}

#[test]
fn nested_notes_crud_and_legacy_chapter_rename_migration() {
    let (dir, repo) = setup_repo();
    let project = repo.create_project("Notes Proj", "").unwrap();

    // Standalone + nested notes on disk under notes/.
    let root_note = repo.create_note(&project.slug, None, "Overview").unwrap();
    assert_eq!(root_note.rel_path, "notes/overview.md");
    let child_note = repo
        .create_note(&project.slug, Some(&root_note.rel_path), "Details")
        .unwrap();
    assert_eq!(child_note.rel_path, "notes/overview/details.md");

    let tree = repo.list_notes(&project.slug).unwrap();
    assert_eq!(tree.len(), 1);
    assert_eq!(tree[0].children.len(), 1);
    assert_eq!(tree[0].children[0].rel_path, "notes/overview/details.md");

    // Delete parent cascades to nested child folder.
    repo.delete_note(&project.slug, &root_note.rel_path).unwrap();
    assert!(repo.list_notes(&project.slug).unwrap().is_empty());

    // Legacy `chapters/01-intro.md` and `chapters/c2.methods.md` migrate to `chapters/<slug>.md`.
    let pdf_path = write_fake_pdf(&dir, "old.pdf", b"%PDF-1.4 legacy");
    let mut dom = repo
        .create_dom_from_pdf(&project.slug, "Old Book", &pdf_path, 5)
        .unwrap();
    let legacy_rel = "chapters/01-intro.md".to_owned();
    let legacy_c_rel = "chapters/c2.methods.md".to_owned();
    fs::write(
        repo.chapter_path(&project.slug, &dom.slug, &legacy_rel),
        "# Intro\n",
    )
    .unwrap();
    fs::write(
        repo.chapter_path(&project.slug, &dom.slug, &legacy_c_rel),
        "# Methods\n",
    )
    .unwrap();
    dom.chapters = vec![legacy_rel.clone(), legacy_c_rel.clone()];
    copinote::storage::fs::write_toml(
        &repo.dom_manifest_path(&project.slug, &dom.slug),
        &dom,
    )
    .unwrap();

    let migrated = repo.load_dom(&project.slug, &dom.slug).unwrap();
    assert_eq!(
        migrated.chapters,
        vec!["chapters/intro.md", "chapters/methods.md"]
    );
    assert!(repo.chapter_path(&project.slug, &dom.slug, "chapters/intro.md").exists());
    assert!(repo.chapter_path(&project.slug, &dom.slug, "chapters/methods.md").exists());
    assert!(!repo.chapter_path(&project.slug, &dom.slug, &legacy_rel).exists());
    assert!(!repo.chapter_path(&project.slug, &dom.slug, &legacy_c_rel).exists());
}

#[test]
fn resolves_xdg_storage_root_precedence() {
    let dir = TempDir::new().unwrap();
    let xdg_home = dir.path().join("xdg_home");
    let xdg_data = dir.path().join("xdg_data");
    let home = dir.path().join("home");

    let cfg = Config::from_env_values(Some(&xdg_home), Some(&xdg_data), Some(&home), dir.path());
    assert_eq!(cfg.storage_root, xdg_home.join("copinote"));

    let cfg = Config::from_env_values(None, Some(&xdg_data), Some(&home), dir.path());
    assert_eq!(cfg.storage_root, xdg_data.join("copinote"));

    let cfg = Config::from_env_values(None, None, Some(&home), dir.path());
    assert_eq!(cfg.storage_root, home.join(".local/share/copinote"));

    let cfg = Config::from_env_values(None, None, None, dir.path());
    assert_eq!(cfg.storage_root, dir.path().join(".copinote"));
}

#[test]
fn slugify_handles_punctuation_and_spaces() {
    assert_eq!(slugify("Distributed Systems 101!").unwrap(), "distributed-systems-101");
    assert_eq!(slugify("  Raft: Paper (2014) ").unwrap(), "raft-paper-2014");
    assert!(slugify("   ").is_err());
    assert!(slugify("!!!").is_err());
}

#[test]
fn project_crud_and_rename() {
    let (_dir, repo) = setup_repo();

    let created = repo
        .create_project("Distributed Systems", "Core papers")
        .expect("create project");
    assert_eq!(created.slug, "distributed-systems");
    assert_eq!(repo.list_projects().unwrap().len(), 1);

    // Duplicate slug rejected.
    let err = repo
        .create_project("distributed systems", "dup")
        .unwrap_err();
    assert!(matches!(err, StorageError::ProjectAlreadyExists(_)));

    // Rename moves directory and persists updated manifest.
    let mut edited = repo.load_project(&created.slug).unwrap();
    let old_slug = edited.slug.clone();
    edited.rename("Consensus Papers").unwrap();
    edited.description = "Updated description".into();
    let updated = repo.update_project(&old_slug, edited).unwrap();

    assert_eq!(updated.slug, "consensus-papers");
    assert!(!repo.project_dir(&old_slug).exists());
    assert!(repo.project_manifest_path(&updated.slug).exists());
    assert_eq!(
        repo.load_project("consensus-papers").unwrap().description,
        "Updated description"
    );

    repo.delete_project("consensus-papers").unwrap();
    assert!(repo.list_projects().unwrap().is_empty());
}

#[test]
fn dom_crud_copies_readonly_pdf_and_matches_sha256() {
    let (dir, repo) = setup_repo();
    let project = repo.create_project("Papers", "").unwrap();

    let pdf_path = write_fake_pdf(&dir, "raft.pdf", b"%PDF-1.4 sample content");
    let dom = repo
        .create_dom_from_pdf(&project.slug, "Raft Paper", &pdf_path, 18)
        .expect("create dom");

    let managed_pdf = repo.dom_pdf_path(&project.slug, &dom);
    assert!(managed_pdf.exists());
    assert!(fs::metadata(&managed_pdf).unwrap().permissions().readonly());
    assert!(repo.dom_annotations_path(&project.slug, &dom.slug).exists());
    assert!(repo.dom_chapters_dir(&project.slug, &dom.slug).is_dir());
    assert!(repo.dom_cache_dir(&project.slug, &dom.slug).is_dir());

    // Reject non-PDF paths.
    let txt_path = write_fake_pdf(&dir, "notes.txt", b"not a pdf");
    let err = repo
        .create_dom_from_pdf(&project.slug, "Bad", &txt_path, 1)
        .unwrap_err();
    assert!(matches!(err, StorageError::InvalidPdfPath(_)));

    // Find by SHA-256 supports /open reuse.
    let found = repo
        .find_dom_by_pdf_sha256(&project.slug, &dom.pdf_sha256)
        .unwrap()
        .expect("dom found by sha256");
    assert_eq!(found.id, dom.id);

    // Rename DOM.
    let mut edited = found;
    let old_slug = edited.slug.clone();
    edited.rename("Raft Extended").unwrap();
    let renamed = repo.update_dom(&project.slug, &old_slug, edited).unwrap();
    assert_eq!(renamed.slug, "raft-extended");
    assert!(!repo.dom_dir(&project.slug, &old_slug).exists());

    // Delete DOM cascades even with read-only managed PDF.
    repo.delete_dom(&project.slug, &renamed.slug).unwrap();
    assert!(repo.list_doms(&project.slug).unwrap().is_empty());
}

#[test]
fn chapter_and_underline_linking_round_trip() {
    let (dir, repo) = setup_repo();
    let project = repo.create_project("Research", "").unwrap();
    let pdf_path = write_fake_pdf(&dir, "paper.pdf", b"%PDF-1.4 demo");
    let dom = repo
        .create_dom_from_pdf(&project.slug, "Demo Paper", &pdf_path, 10)
        .unwrap();

    // Create two chapters and verify sequential numbering.
    let ch1 = repo.create_chapter(&project.slug, &dom.slug, "Intro").unwrap();
    let ch2 = repo
        .create_chapter(&project.slug, &dom.slug, "Methods")
        .unwrap();
    assert_eq!(ch1.rel_path, "chapters/intro.md");
    assert_eq!(ch2.rel_path, "chapters/methods.md");

    let dom_reloaded = repo.load_dom(&project.slug, &dom.slug).unwrap();
    assert_eq!(dom_reloaded.chapters, vec![ch1.rel_path.clone(), ch2.rel_path.clone()]);

    // Add normalized multi-line underline.
    let r1 = NormalizedRect::from_page_coords(60.0, 200.0, 540.0, 215.0, 600.0, 800.0).unwrap();
    let r2 = NormalizedRect::from_page_coords(60.0, 220.0, 300.0, 235.0, 600.0, 800.0).unwrap();
    assert_eq!(r1.to_pixels(1200, 1600), (120, 400, 1080, 430));

    let ul = Underline::new(
        3,
        vec![r1, r2],
        "Exact extracted text span",
        "yellow",
        Some(ch2.rel_path.clone()),
    )
    .unwrap();
    let ul = repo.add_underline(&project.slug, &dom.slug, ul).unwrap();

    // Persist a chapter blockquote without the [p.N](copinote://ul/...) line.
    let mut content = repo.load_chapter(&project.slug, &dom.slug, &ch2.rel_path).unwrap();
    content.push('\n');
    let formatted = format_underline_quote(3, &ul.id, &ul.quote);
    assert_eq!(formatted, "> Exact extracted text span\n");
    assert!(!formatted.contains("copinote://ul/"));
    assert!(!formatted.contains("[p.3]"));
    content.push_str(&formatted);
    repo.save_chapter(&project.slug, &dom.slug, &ch2.rel_path, &content)
        .unwrap();

    assert!(extract_underline_links(&content).is_empty());

    let refs = repo
        .find_underline_references(&project.slug, &dom.slug, &ul.id)
        .unwrap();
    assert_eq!(refs, vec![(ch2.rel_path.clone(), 1)]);

    // Delete underline and strip matching blockquote from chapters.
    let (_removed, stripped) = repo
        .delete_underline(&project.slug, &dom.slug, &ul.id, true)
        .unwrap();
    assert_eq!(stripped, 1);

    let updated_content = repo.load_chapter(&project.slug, &dom.slug, &ch2.rel_path).unwrap();
    assert!(!updated_content.contains("> Exact extracted text span"));
    assert!(extract_underline_links(&updated_content).is_empty());
    assert!(repo
        .load_annotations(&project.slug, &dom.slug)
        .unwrap()
        .underlines
        .is_empty());

    // Delete chapter removes manifest reference and file.
    repo.delete_chapter(&project.slug, &dom.slug, &ch1.rel_path)
        .unwrap();
    let dom_after = repo.load_dom(&project.slug, &dom.slug).unwrap();
    assert_eq!(dom_after.chapters, vec![ch2.rel_path]);
    assert!(!repo.chapter_path(&project.slug, &dom.slug, &ch1.rel_path).exists());
}

#[test]
fn chapter_save_points_round_trip_and_cleanup_on_delete() {
    use copinote::domain::ChapterSavePoint;

    let dir = TempDir::new().unwrap();
    let repo = Repository::init(Config::for_repo_root(dir.path())).unwrap();
    let project = repo.create_project("Study", "").unwrap();
    let pdf_path = dir.path().join("book.pdf");
    std::fs::write(&pdf_path, b"%PDF-1.4 stub").unwrap();
    let mut dom = repo
        .create_dom_from_pdf(&project.slug, "Book", &pdf_path, 10)
        .unwrap();
    let ch1 = repo.create_chapter(&project.slug, &dom.slug, "Intro").unwrap();
    let ch2 = repo
        .create_chapter(&project.slug, &dom.slug, "Methods")
        .unwrap();

    // Legacy dom.toml without chapter_save_points loads cleanly with empty map.
    dom = repo.load_dom(&project.slug, &dom.slug).unwrap();
    assert!(dom.chapter_save_points.is_empty());

    let sp = ChapterSavePoint {
        page: 7,
        scroll_px: 120,
        text_scroll: 4,
        note_row: 3,
    };
    assert!(dom.set_save_point(&ch1.rel_path, sp.clone()));
    assert!(!dom.set_save_point(&ch1.rel_path, sp.clone()));
    dom.set_save_point(
        &ch2.rel_path,
        ChapterSavePoint {
            page: 9,
            scroll_px: 0,
            text_scroll: 0,
            note_row: 1,
        },
    );
    let dom_slug = dom.slug.clone();
    repo.update_dom(&project.slug, &dom_slug, dom).unwrap();

    let reloaded = repo.load_dom(&project.slug, &dom_slug).unwrap();
    assert_eq!(reloaded.save_point(&ch1.rel_path), Some(&sp));

    // Deleting ch1 removes its save point while preserving ch2's.
    repo.delete_chapter(&project.slug, &dom_slug, &ch1.rel_path)
        .unwrap();
    let after = repo.load_dom(&project.slug, &dom_slug).unwrap();
    assert!(after.save_point(&ch1.rel_path).is_none());
    assert_eq!(after.save_point(&ch2.rel_path).map(|s| s.page), Some(9));
}

#[test]
fn nested_projects_crud_rename_propagation_and_cascade_delete() {
    let dir = TempDir::new().unwrap();
    let repo = Repository::init(Config::for_repo_root(dir.path())).unwrap();

    let root = repo.create_project("Research", "").unwrap();
    assert!(root.parent.is_none());

    let child = repo
        .create_project_under("Quantum", "", Some(&root.slug))
        .unwrap();
    assert_eq!(child.parent.as_deref(), Some("research"));

    let grand = repo
        .create_project_under("Algorithms", "", Some(&child.slug))
        .unwrap();
    assert_eq!(grand.parent.as_deref(), Some("quantum"));

    let other = repo.create_project("Other", "").unwrap();
    assert_eq!(repo.list_child_projects(None).unwrap().len(), 2);
    assert_eq!(
        repo.list_child_projects(Some("research"))
            .unwrap()
            .into_iter()
            .map(|p| p.slug)
            .collect::<Vec<_>>(),
        vec!["quantum"]
    );
    assert_eq!(
        repo.descendant_project_slugs("research").unwrap(),
        vec!["quantum", "algorithms"]
    );

    // Renaming root propagates parent slug to child.
    let mut renamed_root = repo.load_project(&root.slug).unwrap();
    renamed_root.rename("Science").unwrap();
    let renamed_root = repo.update_project(&root.slug, renamed_root).unwrap();
    assert_eq!(
        repo.load_project(&child.slug).unwrap().parent.as_deref(),
        Some(renamed_root.slug.as_str())
    );

    // Deleting renamed root cascades to child and grandchild, leaving Other untouched.
    repo.delete_project(&renamed_root.slug).unwrap();
    assert!(repo.load_project(&child.slug).is_err());
    assert!(repo.load_project(&grand.slug).is_err());
    assert!(repo.load_project(&other.slug).is_ok());
}

#[test]
fn delete_chapter_cascades_nested_child_notes() {
    let dir = TempDir::new().unwrap();
    let repo = Repository::init(Config::for_repo_root(dir.path())).unwrap();
    let proj = repo.create_project("Books", "").unwrap();
    let pdf = dir.path().join("sample.pdf");
    fs::write(&pdf, b"%PDF-1.4 stub").unwrap();
    let dom = repo
        .create_dom_from_pdf(&proj.slug, "Sample", &pdf, 6)
        .unwrap();

    repo.create_structured_chapter_at_rel(&proj.slug, &dom.slug, "chapters/ch1.md", "Ch1", 1, &[])
        .unwrap();
    repo.create_structured_chapter_at_rel(
        &proj.slug,
        &dom.slug,
        "chapters/ch1/sec1.md",
        "Sec1",
        2,
        &[],
    )
    .unwrap();
    repo.create_structured_chapter_at_rel(
        &proj.slug,
        &dom.slug,
        "chapters/ch1/sec1/sub.md",
        "Sub",
        3,
        &[],
    )
    .unwrap();
    repo.create_structured_chapter_at_rel(&proj.slug, &dom.slug, "chapters/ch2.md", "Ch2", 4, &[])
        .unwrap();

    repo.delete_chapter(&proj.slug, &dom.slug, "chapters/ch1.md")
        .unwrap();
    let after = repo.load_dom(&proj.slug, &dom.slug).unwrap();
    assert_eq!(after.chapters, vec!["chapters/ch2.md"]);
    assert!(!repo.chapter_path(&proj.slug, &dom.slug, "chapters/ch1.md").exists());
    assert!(!repo
        .chapter_path(&proj.slug, &dom.slug, "chapters/ch1/sec1.md")
        .exists());
    assert!(!repo
        .chapter_path(&proj.slug, &dom.slug, "chapters/ch1/sec1/sub.md")
        .exists());
    assert!(repo.chapter_path(&proj.slug, &dom.slug, "chapters/ch2.md").exists());
}

#[test]
fn copy_note_dom_chapter_and_project_deep_clones_with_unique_slugs() {
    let dir = TempDir::new().unwrap();
    let repo = Repository::init(Config::for_repo_root(dir.path())).unwrap();

    let p1 = repo.create_project("Alpha", "Source").unwrap();
    let p2 = repo.create_project("Beta", "Target").unwrap();
    let sub = repo
        .create_project_under("Sub", "Child project", Some(&p1.slug))
        .unwrap();

    // Standalone note with nested child note.
    let parent_note = repo.create_note(&p1.slug, None, "Overview").unwrap();
    repo.save_note(&p1.slug, &parent_note.rel_path, "# Overview\nParent body\n")
        .unwrap();
    let child_note = repo
        .create_note(&p1.slug, Some(&parent_note.rel_path), "Details")
        .unwrap();
    repo.save_note(&p1.slug, &child_note.rel_path, "# Details\nChild body\n")
        .unwrap();

    // Copy note into same project (deduplicates to overview-2.md) and self-nest without infinite loop.
    let dup_rel = repo
        .copy_note(&p1.slug, &parent_note.rel_path, &p1.slug, None)
        .unwrap();
    assert_eq!(dup_rel, "notes/overview-2.md");
    assert_eq!(
        repo.load_note(&p1.slug, "notes/overview-2/details.md").unwrap(),
        "# Details\nChild body\n"
    );

    let self_nested = repo
        .copy_note(
            &p1.slug,
            &parent_note.rel_path,
            &p1.slug,
            Some(&parent_note.rel_path),
        )
        .unwrap();
    assert_eq!(self_nested, "notes/overview/overview.md");
    assert!(repo
        .note_path(&p1.slug, "notes/overview/overview/details.md")
        .exists());

    // DOM with PDF, chapter + nested section, and a cache PNG that must NOT be copied.
    let pdf = dir.path().join("paper.pdf");
    fs::write(&pdf, b"%PDF-1.4 stub").unwrap();
    let dom = repo
        .create_dom_from_pdf(&p1.slug, "Paper", &pdf, 4)
        .unwrap();
    repo.create_structured_chapter_at_rel(&p1.slug, &dom.slug, "chapters/ch1.md", "Ch1", 1, &[])
        .unwrap();
    repo.create_structured_chapter_at_rel(
        &p1.slug,
        &dom.slug,
        "chapters/ch1/sec1.md",
        "Sec1",
        2,
        &[],
    )
    .unwrap();
    fs::write(
        repo.dom_cache_dir(&p1.slug, &dom.slug).join("p1.png"),
        b"cached-png",
    )
    .unwrap();

    // Copy DOM into Beta (keeps slug `paper`, skips cache, keeps chapters & new id).
    let copied_dom = repo.copy_dom(&p1.slug, &dom.slug, &p2.slug).unwrap();
    assert_eq!(copied_dom.slug, "paper");
    assert_ne!(copied_dom.id, dom.id);
    assert!(repo.dom_pdf_path(&p2.slug, &copied_dom).exists());
    assert!(repo
        .chapter_path(&p2.slug, &copied_dom.slug, "chapters/ch1/sec1.md")
        .exists());
    assert!(!repo
        .dom_cache_dir(&p2.slug, &copied_dom.slug)
        .join("p1.png")
        .exists());

    // Copy DOM again into Beta -> deduplicated slug `paper-2`.
    let copied_dom2 = repo.copy_dom(&p1.slug, &dom.slug, &p2.slug).unwrap();
    assert_eq!(copied_dom2.slug, "paper-2");
    assert_eq!(copied_dom2.title, "Paper 2");

    // Cross-type copy: note -> chapter and chapter -> note.
    let new_ch = repo
        .copy_note_to_chapter(&p1.slug, &parent_note.rel_path, &p2.slug, &copied_dom.slug, None)
        .unwrap();
    assert_eq!(new_ch, "chapters/overview.md");
    assert!(repo
        .chapter_path(&p2.slug, &copied_dom.slug, "chapters/overview/details.md")
        .exists());
    let new_note = repo
        .copy_chapter_to_note(&p1.slug, &dom.slug, "chapters/ch1.md", &p2.slug, None)
        .unwrap();
    assert_eq!(new_note, "notes/ch1.md");
    assert!(repo.note_path(&p2.slug, "notes/ch1/sec1.md").exists());

    // Deep-copy project Alpha (with child project Sub, notes, DOM) under Beta.
    let cloned_proj = repo.copy_project(&p1.slug, Some(&p2.slug)).unwrap();
    assert_eq!(cloned_proj.slug, "alpha-2");
    assert_eq!(cloned_proj.parent.as_deref(), Some(p2.slug.as_str()));
    assert_ne!(cloned_proj.id, p1.id);
    let cloned_children = repo.list_child_projects(Some(&cloned_proj.slug)).unwrap();
    assert_eq!(cloned_children.len(), 1);
    assert_ne!(cloned_children[0].slug, sub.slug);
    assert_eq!(
        cloned_children[0].parent.as_deref(),
        Some(cloned_proj.slug.as_str())
    );
    assert_eq!(repo.list_doms(&cloned_proj.slug).unwrap().len(), 1);
}
