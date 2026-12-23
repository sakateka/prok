use super::*;

fn await_agent(app: &mut App) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while app.agent.running() {
        app.poll_agent();
        assert!(std::time::Instant::now() < deadline, "agent timed out");
        std::thread::yield_now();
    }
}

fn configure(app: &mut App, script: &str) {
    app.agent.config = config::Config::parse(&format!(
        "[agent]\nenabled = true\ncommand = ['sh', '-c', '''{script}''']\n"
    ))
    .unwrap()
    .agent;
}

#[test]
fn question_stays_with_its_selection_and_only_an_explicit_save_writes_a_comment() {
    let directory = fixture();
    change(directory.path());
    let state = tempfile::tempdir().unwrap();
    let notes = directory.path().join("review.notes");
    let comments = directory.path().join("review-HEAD.comments");
    std::fs::write(&notes, "#one.rs:2:1\nOriginal note\n").unwrap();
    let mut app = application(directory.path(), state.path());
    app.key(KeyCode::Enter);
    configure(&mut app, "cat > question; printf 'First answer'");
    screen(&mut app, 100, 24);
    let viewport = app.preview_area;
    type_text(&mut app, "6jVjga");
    assert_eq!(app.command.as_ref().unwrap().text, "ask ");
    type_text(&mut app, "Почему так?");
    app.key(KeyCode::Enter);
    assert!(app.selection.is_none(), "{}", app.status);
    app.key_event(ctrl('j'));
    await_agent(&mut app);
    let prompt = std::fs::read_to_string(directory.path().join("question")).unwrap();
    for expected in [
        "Почему так?",
        "one.rs",
        "answer = 1;",
        "answer = 100;",
        "Original note",
    ] {
        assert!(prompt.contains(expected), "{prompt}");
    }
    assert!(!prompt.contains("two.rs"));
    assert!(!screen_text(&screen(&mut app, 100, 24)).contains("First answer"));
    app.key_event(ctrl('k'));
    let text = screen_text(&screen(&mut app, 100, 24));
    assert!(
        text.contains("First answer") && text.contains("Original note"),
        "{text}"
    );
    assert_eq!(app.preview_area, viewport);
    assert!(!comments.exists());
    app.key(KeyCode::Esc);
    assert!(app.preview.is_some());
    assert!(!screen_text(&screen(&mut app, 100, 24)).contains("First answer"));
    configure(&mut app, "cat > followup; printf 'Refined answer'");
    type_text(&mut app, "rExplain further");
    app.key(KeyCode::Enter);
    await_agent(&mut app);
    let followup = std::fs::read_to_string(directory.path().join("followup")).unwrap();
    for expected in ["Почему так?", "First answer", "Explain further"] {
        assert!(followup.contains(expected), "{followup}");
    }
    app.key(KeyCode::Char('c'));
    let editor = app.editor.as_ref().unwrap();
    assert_eq!(editor.text(), "Refined answer");
    assert_eq!(editor.title, "one.rs:old 2, new 2 (mixed)");
    app.key(KeyCode::Esc);
    assert!(!comments.exists());
    type_text(&mut app, "c!");
    app.key(KeyCode::Enter);
    assert!(
        std::fs::read_to_string(comments)
            .unwrap()
            .contains("Refined answer!")
    );
    assert_eq!(
        std::fs::read_to_string(notes).unwrap(),
        "#one.rs:2:1\nOriginal note\n"
    );
    app.key(KeyCode::Char('c'));
    assert_eq!(app.editor.as_ref().unwrap().text(), "Refined answer!");
}

#[test]
fn review_is_scoped_atomic_and_tracks_projected_and_deleted_lines() {
    let directory = fixture();
    change(directory.path());
    let state = tempfile::tempdir().unwrap();
    let mut app = application(directory.path(), state.path());
    configure(
        &mut app,
        "cat > input; printf '#one.rs:2:1\\nAdded issue\\n#one.rs:old:2:1\\nRemoved issue\\n#two.rs:2:1\\nOther issue\\n'",
    );
    run_command(&mut app, "review all");
    await_agent(&mut app);
    let prompt = std::fs::read_to_string(directory.path().join("input")).unwrap();
    assert!(prompt.contains("answer = 100;") && prompt.contains("answer = 200;"));
    app.key_event(alt('n'));
    let popup = screen_text(&screen(&mut app, 100, 24));
    assert!(
        popup.contains("Added issue") && popup.contains("Removed issue"),
        "{popup}"
    );
    assert!(!popup.contains("Other issue"));
    app.key(KeyCode::Esc);
    app.key(KeyCode::Enter);
    type_text(&mut app, "6j");
    let old = screen_text(&screen(&mut app, 100, 24));
    assert!(old.contains("Removed issue") && !old.contains("Added issue"));
    type_text(&mut app, "ja");
    let new = screen_text(&screen(&mut app, 100, 24));
    assert!(new.contains("Added issue") && !new.contains("Removed issue"));
    run_command(&mut app, "review");
    await_agent(&mut app);
    let prompt = std::fs::read_to_string(directory.path().join("input")).unwrap();
    assert!(!prompt.contains("answer = 200;"));
    assert!(app.status.starts_with("Agent:"), "{}", app.status);
    assert!(screen_text(&screen(&mut app, 100, 24)).contains("Added issue"));
    configure(&mut app, "cat >/dev/null; echo NO_FINDINGS");
    run_command(&mut app, "review");
    await_agent(&mut app);
    assert!(!screen_text(&screen(&mut app, 100, 24)).contains("Added issue"));
    app.key_event(ctrl('j'));
    app.key_event(alt('n'));
    assert!(app.notes_popup.is_none());
    type_text(&mut app, "gg7j");
    app.virtualtext = false;
    app.key_event(alt('n'));
    assert!(screen_text(&screen(&mut app, 100, 24)).contains("Other issue"));
    assert!(!directory.path().join("review.notes").exists());
    assert!(!directory.path().join("review-HEAD.comments").exists());
}

#[test]
fn agent_status_identifies_the_cli_before_sending_without_exposing_other_arguments() {
    let directory = fixture();
    change(directory.path());
    let state = tempfile::tempdir().unwrap();
    let mut app = application(directory.path(), state.path());
    app.agent.config.enabled = true;
    run_command(&mut app, "agent");
    assert!(app.status.contains("omp -p · model: CLI default"));
    assert!(app.status.contains("no tools · no session"));
    app.agent.config = config::Config::parse(
        "[agent]\nenabled=true\ncommand=['/usr/bin/codex','exec','-m','test-model','--other','private']",
    ).unwrap().agent;
    app.key(KeyCode::Enter);
    type_text(&mut app, "ga");
    let legend = row_text(&screen(&mut app, 100, 24), 23);
    assert!(
        legend.contains("codex exec · model: test-model"),
        "{legend}"
    );
    assert!(!legend.contains("private"));
}

#[test]
fn disabled_busy_and_cancelled_requests_do_not_publish_results() {
    let directory = fixture();
    change(directory.path());
    let state = tempfile::tempdir().unwrap();
    let mut app = application(directory.path(), state.path());
    app.key(KeyCode::Enter);
    run_command(&mut app, "ask explain");
    assert!(app.status.contains("disabled"));
    configure(&mut app, "cat >/dev/null; exec sleep 30");
    app.agent
        .config
        .command
        .extend(["sh", "--api-key", "private", "--token=hidden"].map(String::from));
    run_command(&mut app, "ask explain");
    let running = screen_text(&screen(&mut app, 100, 24));
    assert_eq!(running.matches("Agent running").count(), 1);
    assert!(running.contains("Agent running · sh · :agent cancel"));
    assert!(running.contains("Question · one.rs"));
    assert!(!running.contains("exec sleep"));
    run_command(&mut app, "agent");
    assert_eq!(
        screen_text(&screen(&mut app, 100, 24))
            .matches("Agent running")
            .count(),
        1
    );
    run_command(&mut app, "agent status");
    let popup = screen_text(&screen(&mut app, 100, 24));
    assert!(popup.contains("Agent command"));
    assert!(popup.contains("sh -c 'cat >/dev/null; exec sleep 30'"));
    assert!(popup.contains("--api-key [redacted]") && popup.contains("--token=[redacted]"));
    assert!(!popup.contains("private") && !popup.contains("hidden") && !popup.contains("explain"));
    app.key(KeyCode::Esc);
    run_command(&mut app, "review all");
    assert!(app.status.contains("busy"));
    run_command(&mut app, "agent cancel");
    assert!(!app.agent.running());
    run_command(&mut app, "agent status");
    assert!(app.notes_popup.is_none());
    assert_eq!(app.status, "No agent request running");
    configure(&mut app, "cat >/dev/null; echo 'New result'");
    run_command(&mut app, "ask again");
    await_agent(&mut app);
    assert!(
        screen_text(&screen(&mut app, 100, 24)).contains("New result"),
        "{}",
        app.status
    );
}
