include!("../../test-support/isolated.rs");
use atp_cleaner::{CleanerRule, ParallelScanner};
use atp_safety::QuarantineStore;
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, HashSet},
    fs,
    os::unix::fs::{PermissionsExt, symlink},
    path::{Path, PathBuf},
    process::Command,
};

fn rule(pattern: String) -> CleanerRule {
    CleanerRule {
        id: "fixture".into(),
        name: "Fixture".into(),
        category: "system".into(),
        description: "Test".into(),
        paths: vec![pattern],
        requires_closed: vec![],
        risk_tier: 2,
        explanation: "Test".into(),
        keep_domains: vec![],
    }
}

type Tree = BTreeMap<PathBuf, (u32, Vec<u8>)>;
fn snapshot(root: &Path) -> Tree {
    let mut tree = Tree::new();
    for e in fs::read_dir(root).unwrap() {
        let p = e.unwrap().path();
        let m = fs::symlink_metadata(&p).unwrap();
        let payload = if m.is_symlink() {
            fs::read_link(&p)
                .unwrap()
                .as_os_str()
                .as_encoded_bytes()
                .to_vec()
        } else if m.is_dir() {
            tree.extend(snapshot(&p));
            vec![]
        } else {
            Sha256::digest(fs::read(&p).unwrap()).to_vec()
        };
        tree.insert(p, (m.permissions().mode(), payload));
    }
    tree
}

fn workspace(packages: &[(&str, usize)]) {
    if !isolated() {
        return;
    }
    let home = atp_safety::guard::home().unwrap();
    let project = home.join(".cache/thumbnails/Example Project");
    let scope = project.join("node_modules/.pnpm/node_modules/@example");
    fs::create_dir_all(&scope).unwrap();
    fs::write(
        project.join("pnpm-workspace.yaml"),
        "packages: ['packages/*']",
    )
    .unwrap();
    let mut expected = HashSet::new();
    for &(pkg, n) in packages {
        let path = project.join(pkg);
        for i in 0..n {
            let f = path.join(match i {
                0 => "package.json".into(),
                1 => "src/client.ts".into(),
                2 => "drizzle/0001.sql".into(),
                3 => ".env.local".into(),
                _ => format!("src/module{i}.ts"),
            });
            fs::create_dir_all(f.parent().unwrap()).unwrap();
            fs::write(&f, format!("fixture {pkg} {i}")).unwrap();
            expected.insert(f);
        }
        let link = scope.join(path.file_name().unwrap());
        symlink(format!("../../../../{pkg}"), &link).unwrap();
        assert_eq!(link.canonicalize().unwrap(), path);
    }
    for args in [vec!["init", "-q"], vec!["add", "--", "packages"]] {
        assert!(
            Command::new("git")
                .current_dir(&project)
                .args(args)
                .status()
                .unwrap()
                .success()
        );
    }
    if packages.len() > 1 {
        assert!(
            Command::new("git")
                .current_dir(&project)
                .args(["add", "--", "apps"])
                .status()
                .unwrap()
                .success()
        );
    }
    let before = snapshot(&project);
    let prefix = glob::Pattern::escape(home.to_str().unwrap());
    let scan = ParallelScanner::scan_rules(&[rule(format!("{prefix}/**/node_modules/*"))]);
    let r = &scan.categories[0].rules[0];
    let resolved: HashSet<_> = r
        .matched_paths
        .iter()
        .map(|p| p.canonicalize().unwrap())
        .collect();
    eprintln!(
        "{} links, {} dummy files, {} matches, {} distinct targets, {} unexpected",
        packages.len(),
        expected.len(),
        scan.total_file_count,
        resolved.len(),
        resolved.difference(&expected).count()
    );
    assert_eq!(snapshot(&project), before);
    assert_eq!(scan.total_file_count, 0);
    assert_eq!(scan.total_reclaimable_bytes, 0);
    assert!(r.sample_paths.is_empty());
    let active = rule("~/.cache/thumbnails/**".into());
    let safe = ParallelScanner::scan_rules(std::slice::from_ref(&active));
    let result = &safe.categories[0].rules[0];
    assert_eq!(
        (safe.total_file_count, safe.total_reclaimable_bytes),
        (0, 0)
    );
    assert!(result.sample_paths.is_empty());
    assert_eq!(result.skipped.get("safety.project"), Some(&1));
    let out = execute(&active, &safe);
    assert_eq!(out.files_count, 0);
    assert_eq!(snapshot(&project), before);
}
#[test]
fn pnpm_workspace_contents_are_never_junk() {
    workspace(&[("packages/db", 4)]);
}
#[test]
fn eight_pnpm_links_cannot_select_66_tracked_files() {
    workspace(&[
        ("apps/gateway", 8),
        ("apps/jobs", 9),
        ("apps/lab", 11),
        ("apps/web", 9),
        ("packages/billing", 7),
        ("packages/db", 10),
        ("packages/providers", 3),
        ("packages/shared", 9),
    ]);
}

#[test]
fn quarantine_refuses_linked_parent() {
    if !isolated() {
        return;
    }
    let home = atp_safety::guard::home().unwrap();
    let store = QuarantineStore::new(home.join("q"));
    let cache = home.join(".cache/thumbnails");
    fs::create_dir_all(&cache).unwrap();
    fs::write(home.join("source"), "original").unwrap();
    symlink(&home, cache.join("linked")).unwrap();
    let path = cache.join("linked/source");
    let result = rule("~/.cache/thumbnails/**".into())
        .observe(&path)
        .and_then(|c| store.stage_files("fixture", &[c]));
    assert!(result.is_err());
    assert_eq!(fs::read(home.join("source")).unwrap(), b"original");
}

#[test]
fn undo_preserves_conflicts() {
    if !isolated() {
        return;
    }
    let home = atp_safety::guard::home().unwrap();
    let store = QuarantineStore::new(home.join("q"));
    let cache = home.join(".cache/thumbnails");
    fs::create_dir_all(&cache).unwrap();
    let path = cache.join("a");
    fs::write(&path, "original").unwrap();
    store
        .stage_files(
            "fixture",
            &[rule("~/.cache/thumbnails/**".into())
                .observe(&path)
                .unwrap()],
        )
        .unwrap();
    fs::write(&path, "replacement").unwrap();
    assert!(store.restore_session("fixture").is_err());
    assert_eq!(fs::read(&path).unwrap(), b"replacement");
}

fn execute(r: &CleanerRule, scan: &atp_cleaner::ScanSummary) -> atp_cleaner::CleanExecutionOutput {
    atp_cleaner::CleanerExecutor::execute_clean(
        std::slice::from_ref(&r.id),
        std::slice::from_ref(r),
        scan,
        &QuarantineStore::default_store(),
        &atp_safety::AuditStore::default_store().unwrap(),
        "user",
    )
    .unwrap()
}

#[test]
fn mixed_projects_links_and_extra_roots_survive_cache_clean_and_undo() {
    use atp_safety::ProtectedValidator;
    use std::os::unix::ffi::OsStrExt;
    if !isolated() {
        return;
    }
    let home = atp_safety::guard::home().unwrap();
    let projects = home.join("Projects");
    fs::create_dir_all(projects.join("Backups/No Git")).unwrap();
    let secret = projects
        .join("Backups/No Git")
        .join(std::ffi::OsStr::from_bytes(b"draft-\xff"));
    fs::write(&secret, "draft").unwrap();
    assert!(ProtectedValidator::validate(&secret).is_err());
    assert!(ProtectedValidator::validate(&projects).is_err());
    assert!(ProtectedValidator::validate(&home.join("Projects-old")).is_ok());
    let root = home.join(".cache/thumbnails");
    let markers = [
        "package.json",
        "pnpm-workspace.yaml",
        "yarn.lock",
        "Cargo.toml",
        "pyproject.toml",
        "go.mod",
        ".hg",
        ".svn",
        ".git",
        "package-lock.json",
        "requirements.txt",
    ];
    for marker in markers {
        let dir = root.join(format!("project-{marker}"));
        fs::create_dir_all(dir.join("node_modules/untracked/dist")).unwrap();
        fs::write(dir.join(marker), "gitdir: ../main/.git/worktrees/linked").unwrap();
        fs::write(dir.join(".env.local"), "draft").unwrap();
        fs::write(dir.join("node_modules/untracked/dist/output"), "build").unwrap();
    }
    let git = root.join("nested/mixed");
    fs::create_dir_all(git.join("target/debug")).unwrap();
    for (name, bytes) in [
        (".gitignore", "target/"),
        ("src.rs", "fn main(){}"),
        ("target/debug/output", "ignored"),
        ("local.py", "untracked"),
    ] {
        fs::write(git.join(name), bytes).unwrap();
    }
    for args in [vec!["init", "-q"], vec!["add", "src.rs"]] {
        assert!(
            Command::new("git")
                .current_dir(&git)
                .args(args)
                .status()
                .unwrap()
                .success()
        );
    }
    let extra = root.join("Keep Me");
    fs::create_dir(&extra).unwrap();
    fs::write(extra.join("data"), "private").unwrap();
    let other = home.join("unmarked");
    fs::create_dir(&other).unwrap();
    fs::write(other.join("data"), "private").unwrap();
    symlink(&other, root.join("external")).unwrap();
    symlink(other.join("data"), root.join("file")).unwrap();
    symlink("../external", root.join("nested/link")).unwrap();
    symlink("missing", root.join("broken")).unwrap();
    symlink(".", root.join("cycle")).unwrap();
    symlink(&projects, root.join("projects")).unwrap();
    fs::hard_link(other.join("data"), root.join("hard")).unwrap();
    let valid = root.join("nested/preview.png");
    fs::write(&valid, "cache").unwrap();
    fs::set_permissions(&valid, fs::Permissions::from_mode(0o640)).unwrap();
    let before = (snapshot(&root), snapshot(&other), snapshot(&projects));
    let r = rule("~/.cache/thumbnails/**".into());
    let mut overlap = r.clone();
    overlap.id = "overlap".into();
    let scan = ParallelScanner::scan_rules(&[r.clone(), overlap]);
    assert_eq!(
        (scan.total_file_count, scan.total_reclaimable_bytes),
        (1, 5)
    );
    assert_eq!(scan.categories[0].rules[0].sample_paths, [valid.clone()]);
    assert!(r.observe(&secret).is_err());
    assert!(r.observe(&other.join("data")).is_err());
    let output = execute(&r, &scan);
    assert_eq!((output.files_count, output.bytes_staged), (1, 5));
    assert!(!valid.exists());
    QuarantineStore::default_store()
        .restore_session(&output.session_id)
        .unwrap();
    assert_eq!(
        (snapshot(&root), snapshot(&other), snapshot(&projects)),
        before
    );
    fs::rename(&root, home.join("moved")).unwrap();
    symlink(home.join("moved"), &root).unwrap();
    assert_eq!(ParallelScanner::scan_rules(&[r]).total_file_count, 0);
}

#[test]
fn execution_drops_changed_candidates_and_never_rescans() {
    if !isolated() {
        return;
    }
    let home = atp_safety::guard::home().unwrap();
    let cache = home.join(".cache/thumbnails");
    fs::create_dir_all(cache.join("parent")).unwrap();
    fs::create_dir_all(cache.join("new_project")).unwrap();
    for file in ["parent/a", "new_project/draft", "changed", "modified"] {
        fs::write(cache.join(file), "before").unwrap();
    }
    let r = rule("~/.cache/thumbnails/**".into());
    let plans = atp_cleaner::Previews::default();
    let preview = plans
        .issue(ParallelScanner::scan_rules(std::slice::from_ref(&r)))
        .unwrap();
    assert_eq!(preview.total_file_count, 4);
    fs::rename(cache.join("parent"), home.join("saved")).unwrap();
    symlink(home.join("saved"), cache.join("parent")).unwrap();
    fs::rename(cache.join("changed"), home.join("old")).unwrap();
    fs::write(cache.join("changed"), "second").unwrap();
    fs::write(cache.join("modified"), "third version").unwrap();
    fs::write(cache.join("arrived"), "unreviewed").unwrap();
    fs::write(cache.join("new_project/Cargo.toml"), "project").unwrap();
    let before = (snapshot(&cache), snapshot(&home.join("saved")));
    let ids = std::slice::from_ref(&r.id);
    assert!(plans.take("forged", ids).is_err());
    let reviewed = plans.take(&preview.preview_id, ids).unwrap();
    assert!(plans.take(&preview.preview_id, ids).is_err());
    let output = execute(&r, &reviewed);
    assert_eq!(output.files_count, 0);
    assert_eq!(output.skipped.values().sum::<usize>(), 4);
    assert_eq!((snapshot(&cache), snapshot(&home.join("saved"))), before);
    assert_eq!(fs::read(home.join("old")).unwrap(), b"before");
    let audit = atp_safety::AuditStore::default_store().unwrap();
    let row = &audit.list_recent(1).unwrap()[0];
    assert!(row.details_json.contains("identity_changed"));
    assert!(!row.details_json.contains("draft"));
}

#[test]
fn custom_rules_cannot_reenable_dev_or_claim_arbitrary_directories() {
    if !isolated() {
        return;
    }
    for raw in [
        "**/node_modules/*",
        "/tmp/*",
        "~/Projects/**",
        "~/**",
        "~/.cache/**",
        "~/.cache/thumbnails/../../x",
        "~/.cache/thumbnails//x",
        "~/.cache/thumbnails/./x",
        "/etc/*",
        "~/.config/**",
    ] {
        assert!(rule(raw.into()).validate_safety().is_err(), "{raw}");
    }
    let engine = atp_cleaner::RuleEngine::discover_and_load().unwrap();
    for id in [
        "stale-node-modules",
        "system-tmp",
        "python-pycache",
        "rust-target-dirs",
        "flatpak-unused-runtimes",
    ] {
        assert!(engine.get_rule(id).is_none());
        let mut r = rule("~/.cache/thumbnails/**".into());
        r.id = id.into();
        assert_eq!(
            r.validate_safety().unwrap_err().code,
            "cleaner.disabled_rule"
        );
        let scan = ParallelScanner::scan_rules(std::slice::from_ref(&r));
        assert_eq!(scan.total_file_count, 0);
        assert_eq!(
            atp_cleaner::CleanerExecutor::execute_clean(
                &[id.into()],
                &[r],
                &scan,
                &QuarantineStore::default_store(),
                &atp_safety::AuditStore::default_store().unwrap(),
                "scheduled"
            )
            .unwrap_err()
            .code,
            "cleaner.disabled_rule"
        );
    }
    let mut chrome = engine.get_rule("chrome-cache").unwrap().clone();
    chrome.requires_closed.clear();
    assert!(chrome.validate_safety().is_err());
}

#[test]
fn quarantine_rejects_tampering_interrupted_purge_and_linked_restore() {
    if !isolated() {
        return;
    }
    let home = atp_safety::guard::home().unwrap();
    let root = home.join(".cache/thumbnails");
    fs::create_dir_all(&root).unwrap();
    let path = root.join("file");
    fs::write(&path, b"data").unwrap();
    let r = rule("~/.cache/thumbnails/**".into());
    let store = QuarantineStore::default_store();
    for bad in ["", "..", "../x", "/tmp", "a/b", "."] {
        assert!(
            store
                .stage_files(bad, &[r.observe(&path).unwrap()])
                .is_err()
        );
        assert!(store.purge_session(bad).is_err());
        assert!(store.restore_session(bad).is_err());
    }
    let mut m = store
        .stage_files("safe", &[r.observe(&path).unwrap()])
        .unwrap();
    let manifest = store.manifest_path("safe");
    let journal = manifest.with_file_name("pending.json");
    let saved = fs::read(&manifest).unwrap();
    let backup = store
        .session_files_dir("safe")
        .join(&m.files[0].relative_path);
    m.files[0].relative_path = "../escape".into();
    fs::write(&manifest, serde_json::to_vec(&m).unwrap()).unwrap();
    assert!(store.restore_session("safe").is_err());
    assert!(store.purge_session("safe").is_err());
    fs::write(&manifest, &saved).unwrap();
    fs::rename(&manifest, &journal).unwrap();
    assert!(store.purge_session("safe").is_err());
    fs::write(&backup, b"evil").unwrap();
    assert!(store.restore_session("safe").is_err());
    assert!(!path.exists());
    fs::write(&backup, b"data").unwrap();
    fs::rename(&root, home.join("saved")).unwrap();
    symlink(home.join("saved"), &root).unwrap();
    assert!(store.restore_session("safe").is_err());
    assert!(backup.exists());
    assert!(!path.exists());
    fs::remove_file(&root).unwrap();
    fs::rename(home.join("saved"), &root).unwrap();
    store.restore_session("safe").unwrap();
    assert_eq!(fs::read(path).unwrap(), b"data");
}

#[test]
fn unsafe_cookie_images_and_live_databases_never_enter_a_plan() {
    if !isolated() {
        return;
    }
    let home = atp_safety::guard::home().unwrap();
    let rule = atp_cleaner::RuleEngine::discover_and_load()
        .unwrap()
        .get_rule("chrome-cookies")
        .unwrap()
        .clone();
    let profile = home.join(".config/google-chrome/Default");
    fs::create_dir_all(&profile).unwrap();
    let db = profile.join("Cookies");
    fs::write(&db, b"not a database").unwrap();
    fs::write(profile.join("Cookies-wal"), b"active").unwrap();
    assert!(rule.scan().0.is_empty());
    fs::remove_file(profile.join("Cookies-wal")).unwrap();
    assert!(rule.scan().0.is_empty());
    assert_eq!(fs::read(db).unwrap(), b"not a database");
}

#[test]
fn unreviewed_custom_rule_change_invalidates_previous_preview() {
    if !isolated() {
        return;
    }
    let root = atp_safety::guard::home().unwrap().join(".cache/thumbnails");
    fs::create_dir_all(&root).unwrap();
    fs::write(root.join("a"), "original").unwrap();
    let r = rule("~/.cache/thumbnails/**".into());
    let scan = ParallelScanner::scan_rules(&[r]);
    let modified = rule("~/.cache/thumbnails/b".into());
    assert!(
        atp_cleaner::CleanerExecutor::execute_clean(
            &["fixture".into()],
            &[modified],
            &scan,
            &QuarantineStore::default_store(),
            &atp_safety::AuditStore::default_store().unwrap(),
            "user"
        )
        .is_err()
    );
    assert_eq!(fs::read(root.join("a")).unwrap(), b"original");
}

#[test]
fn legacy_safe_cache_can_be_restored_but_never_automatically_purged() {
    if !isolated() {
        return;
    }
    let root = atp_safety::guard::home().unwrap().join(".cache/thumbnails");
    fs::create_dir_all(&root).unwrap();
    let store = QuarantineStore::default_store();
    let dir = store.session_files_dir("q_100_abcd");
    fs::create_dir_all(&dir).unwrap();
    let file = dir.join("00000_preview");
    fs::write(&file, b"cache").unwrap();
    let manifest = serde_json::json!({"session_id":"q_100_abcd","created_at":100,"rule_ids":["system-thumbnails"],
        "total_bytes":5,"files":[{"original_path":root.join("preview"),"relative_path":"00000_preview","size_bytes":5,
            "sha256":format!("{:x}",Sha256::digest(b"cache")),"unix_mode":file.metadata().unwrap().permissions().mode()}]});
    fs::write(
        store.manifest_path("q_100_abcd"),
        serde_json::to_vec(&manifest).unwrap(),
    )
    .unwrap();
    let audit = atp_safety::AuditStore::default_store().unwrap();
    let m = store.read_manifest("q_100_abcd").unwrap();
    audit.record_quarantine_session(&m, 101).unwrap();
    assert_eq!(audit.purge_expired(&store, "startup").unwrap(), (0, 0));
    audit.restore(&store, "user", "q_100_abcd").unwrap();
    assert_eq!(fs::read(root.join("preview")).unwrap(), b"cache");
}

#[test]
fn undo_rejects_even_an_in_scope_manifest_redirect() {
    if !isolated() {
        return;
    }
    let root = atp_safety::guard::home().unwrap().join(".cache/thumbnails");
    fs::create_dir_all(&root).unwrap();
    let original = root.join("a");
    fs::write(&original, "cache").unwrap();
    let store = QuarantineStore::default_store();
    let mut m = store
        .stage_files(
            "test",
            &[rule("~/.cache/thumbnails/**".into())
                .observe(&original)
                .unwrap()],
        )
        .unwrap();
    m.files[0].original_path = root.join("redirect");
    fs::write(store.manifest_path("test"), serde_json::to_vec(&m).unwrap()).unwrap();
    assert!(store.restore_session("test").is_err());
    assert!(!root.join("redirect").exists());
    assert!(store.session_files_dir("test").join("00000000").exists());
}
