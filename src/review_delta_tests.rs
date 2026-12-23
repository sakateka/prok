use super::*;
use crate::review_delta::Baseline;
use std::fs;

fn background(app: &mut App, fragment: &str) -> Color {
    let buffer = screen(app, 110, 26);
    let y = (0..buffer.area.height)
        .find(|&y| row_text(&buffer, y).contains(fragment))
        .unwrap_or_else(|| panic!("missing {fragment} in {}", screen_text(&buffer)));
    buffer[(app.preview_area.x, y)].bg
}

#[test]
fn baseline_follows_successful_decisions_not_opening_or_failed_saves() {
    let dir = fixture();
    let state = tempfile::tempdir().unwrap();
    change(dir.path());
    let open = || {
        let mut app = application(dir.path(), state.path());
        app.key(KeyCode::Enter);
        app
    };
    let mut first = open();
    let regular = first.theme.added_bg;
    assert_eq!(background(&mut first, "answer = 100"), regular);
    first.key(KeyCode::Char('m'));
    let saved = fs::read_to_string(&first.store.path).unwrap();
    assert!(!saved.contains("answer"));
    let path = dir.path().join("one.rs");
    fs::write(&path, "fn one() {\n\tlet answer = 100;\nfresh();\n").unwrap();
    let mut app = open();
    assert!(!app.marks[0]);
    assert_eq!(background(&mut app, "answer = 100"), regular);
    assert_eq!(background(&mut app, "answer = 1;"), app.theme.removed_bg);
    let recent = background(&mut app, "+fresh");
    assert_ne!(recent, regular);
    let removed = background(&mut app, "-}");
    assert_ne!(removed, app.theme.removed_bg);
    assert_ne!(removed, recent);
    assert_eq!(background(&mut app, "@@ "), Color::Reset);
    assert_eq!(background(&mut app, " fn one"), Color::Reset);
    app.save_positions().unwrap();
    let mut reopened = application(dir.path(), state.path());
    assert_eq!(background(&mut reopened, "+fresh"), recent);
    assert_eq!(fs::read_to_string(&app.store.path).unwrap(), saved);
    app.store.path = app.store.path.join("not-a-directory");
    app.key(KeyCode::Char('m'));
    assert!(app.status.contains("not saved"));
    assert_eq!(background(&mut app, "+fresh"), recent);
    reopened.key(KeyCode::Char('m'));
    assert_eq!(background(&mut reopened, "+fresh"), regular);
    let mut accepted = application(dir.path(), state.path());
    assert!(accepted.marks[0]);
    assert_eq!(background(&mut accepted, "+fresh"), regular);
    accepted.key(KeyCode::Char('m'));
    fs::write(&path, "fn one() {\nnewer();\n}\n").unwrap();
    assert_eq!(background(&mut open(), "+newer"), regular);
}

#[test]
fn selection_search_notes_wrap_theme_and_file_cycle_keep_the_right_rows() {
    let dir = fixture();
    let state = tempfile::tempdir().unwrap();
    change(dir.path());
    application(dir.path(), state.path()).key(KeyCode::Char('m'));
    let long = format!("fresh{}", "x".repeat(115));
    fs::write(
        dir.path().join("one.rs"),
        format!("fn one() {{\n\tlet answer = 100;\n{long}\n}}\n"),
    )
    .unwrap();
    fs::write(
        dir.path().join("review.notes"),
        "#one.rs:3:1\nLatest note\n",
    )
    .unwrap();
    let mut app = application(dir.path(), state.path());
    app.key(KeyCode::Enter);
    let before = background(&mut app, "+fresh");
    app.key(KeyCode::Char('a'));
    assert_eq!(background(&mut app, "+fresh"), before);
    app.key_event(ctrl('j'));
    assert_eq!(background(&mut app, "answer = 200"), app.theme.added_bg);
    app.key_event(ctrl('k'));
    run_command(&mut app, "colorscheme review-classic");
    let after = background(&mut app, "+fresh");
    assert_ne!(after, before);
    assert_ne!(after, app.theme.added_bg);
    assert_eq!(background(&mut app, "answer = 100"), app.theme.added_bg);
    app.set_line_wrap(true);
    let buffer = screen(&mut app, 70, 32);
    let segments: Vec<_> = (0..32)
        .filter(|&y| row_text(&buffer, y).contains("xxxxxxxx"))
        .collect();
    assert!(segments.len() > 1);
    for &y in &segments {
        assert_eq!(buffer[(app.preview_area.x, y)].bg, after);
    }
    let row = app
        .preview
        .as_ref()
        .unwrap()
        .locations
        .iter()
        .position(|&loc| loc == (None, Some(3)))
        .unwrap();
    app.cursor = (row, 1);
    assert!(screen_text(&screen(&mut app, 70, 32)).contains("Latest note"));
    app.key(KeyCode::Char('V'));
    let selected = screen(&mut app, 70, 32);
    assert!(
        selected[(app.preview_area.x, segments[0])]
            .modifier
            .contains(Modifier::REVERSED)
    );
    app.key(KeyCode::Char('y'));
    assert_eq!(app.clipboard.take().unwrap(), format!("+{long}\n"));
    app.key(KeyCode::Char('/'));
    type_text(&mut app, "fresh");
    app.key(KeyCode::Enter);
    let matched = screen(&mut app, 70, 32);
    assert_eq!(
        matched[(app.preview_area.x + 1, segments[0])].bg,
        app.theme.current_match.bg.unwrap()
    );
}

#[test]
fn ordered_rows_ignore_shift_context_and_disappearance_but_preserve_repetitions() {
    let dir = fixture();
    change(dir.path());
    let mut item = capture(dir.path(), &["HEAD"]).items.remove(0);
    item.patch = b"@@ -1 +1,2 @@\n-old\n+a\n+b\n".to_vec();
    let compare = |patch: &str| {
        let mut revised = item.clone();
        revised.patch = patch.as_bytes().to_vec();
        Baseline::capture(&item).unwrap().changes(&revised).clone()
    };
    assert!(compare("@@ -50 +51,2 @@\n-old\n+a\n+b\n").is_empty());
    assert!(compare("@@ -1 +1 @@\n-old\n+a\n").is_empty());
    let changed = compare("@@ -1 +1,2 @@\n-old\n+a\n+c\n");
    assert_eq!(changed, [(None, Some(2))].into());
    let repeated = compare("@@ -1 +1,3 @@\n-old\n+a\n+a\n+b\n");
    assert_eq!(repeated.len(), 1);
    assert!(repeated.contains(&(None, Some(1))) || repeated.contains(&(None, Some(2))));
    assert!(compare("@@ -1,2 +1,3 @@\n context\n-old\n+a\n+b\n").is_empty());
    assert!(compare(&format!("@@ -0,0 +1,20000 @@\n{}", "+x\n".repeat(20000))).is_empty());
    for unsupported in [
        b"Binary files a and b differ\n".as_slice(),
        b"old mode 100644\nnew mode 100755\n",
        b"+unstructured\n",
        b"@@ -0,0 +1 @@\n+\xff\n",
    ] {
        item.patch = unsupported.to_vec();
        assert!(Baseline::capture(&item).is_none());
    }
}

#[test]
fn full_patch_survives_a_large_rewrite_with_only_new_rows_accented() {
    let dir = fixture();
    let state = tempfile::tempdir().unwrap();
    let path = dir.path().join("changes.txt");
    let revision = |prefix: &str| {
        let mut text = String::from("already reviewed\n");
        for number in 0..2500 {
            text.push_str(&format!("{prefix}-{number}\n"));
        }
        text
    };
    fs::write(&path, revision("before")).unwrap();
    git_run(dir.path(), &["add", "changes.txt"]);
    application(dir.path(), state.path()).key(KeyCode::Char('m'));
    fs::write(&path, revision("after")).unwrap();
    let mut app = application(dir.path(), state.path());
    app.key(KeyCode::Enter);
    let preview = app.preview.as_ref().unwrap();
    let patch = std::str::from_utf8(&app.capture.items[0].patch).unwrap();
    assert!(
        preview
            .lines
            .iter()
            .map(ToString::to_string)
            .eq(patch.lines())
    );
    let changes = app.review_delta().unwrap();
    assert!(!changes.contains(&(None, Some(1))));
    assert!((2..=2501).all(|n| changes.contains(&(None, Some(n)))));
    assert_eq!(background(&mut app, "+already reviewed"), Color::Reset);
    assert_ne!(background(&mut app, "+after-0"), Color::Reset);
}

#[test]
fn legacy_marks_and_unrelated_paths_never_invent_history() {
    let dir = fixture();
    let state = tempfile::tempdir().unwrap();
    change(dir.path());
    let app = application(dir.path(), state.path());
    let item = &app.capture.items[0];
    fs::create_dir_all(app.store.path.parent().unwrap()).unwrap();
    let legacy = serde_json::json!({"version":3,"marks":{(state::digest([&item.new_path])):item.patch_identity()}});
    fs::write(&app.store.path, legacy.to_string()).unwrap();
    assert!(application(dir.path(), state.path()).marks[0]);
    fs::write(dir.path().join("one.rs"), "new();\n").unwrap();
    let mut revised = application(dir.path(), state.path());
    revised.key(KeyCode::Enter);
    assert_eq!(background(&mut revised, "+new"), revised.theme.added_bg);
    app.store.save_mark(item, true).unwrap();
    let mut renamed = item.clone();
    renamed.old_path = b"unrelated.rs".to_vec();
    let pair = [renamed.clone(), revised.capture.items[0].clone()];
    let (_, baselines) = app.store.load_reviews(&pair).unwrap();
    assert!(!baselines.contains_key(&0));
    assert!(baselines.contains_key(&1));
    assert!(app.store.load_reviews(&[renamed]).unwrap().1.is_empty());
    let other = fixture();
    fs::write(other.path().join("one.rs"), "new();\n").unwrap();
    let mut separate = application(other.path(), state.path());
    separate.key(KeyCode::Enter);
    assert_eq!(background(&mut separate, "+new"), separate.theme.added_bg);
}

#[test]
fn stale_instances_preserve_both_comparisons_across_arguments() {
    let dir = fixture();
    let state = tempfile::tempdir().unwrap();
    change(dir.path());
    let mut first = application(dir.path(), state.path());
    let mut second = application(dir.path(), state.path());
    first.key(KeyCode::Char('m'));
    second.key(KeyCode::Char('j'));
    second.key(KeyCode::Char('m'));
    for name in ["one.rs", "two.rs"] {
        fs::write(dir.path().join(name), "replacement();\n").unwrap();
    }
    let mut revised = App::new(
        capture(dir.path(), &["-M", "HEAD"]),
        state::Store::at(state.path(), dir.path(), &["-M".into(), "HEAD".into()]),
    );
    revised.key(KeyCode::Enter);
    assert_ne!(
        background(&mut revised, "+replacement"),
        revised.theme.added_bg
    );
    revised.key_event(ctrl('j'));
    assert_ne!(
        background(&mut revised, "+replacement"),
        revised.theme.added_bg
    );
}
