//! Triggers on real output: a shell prints lines, the trigger worker matches them and
//! highlights, marks, notifies, sets a user variable and answers a prompt.
#![cfg(unix)]

use std::sync::Arc;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use kukka_core::frame_types::{Frame, OverlayKind};
use kukka_core::{Config, Event, GridSize, Session};

fn session(script: &str, triggers: &str) -> (Session, mpsc::Receiver<()>) {
    let config = Config::from_toml(triggers).unwrap();
    assert!(
        config
            .diagnostics(kukka_core::Platform::current())
            .is_empty()
    );
    let mut session_config =
        config.session_config(None, kukka_core::Appearance::Dark, GridSize::new(80, 24));
    session_config.command = vec!["/bin/sh".into(), "-c".into(), script.into()];
    let (wake, woken) = mpsc::channel();
    let session = Session::spawn(
        session_config,
        Arc::new(move || {
            let _ = wake.send(());
        }),
    )
    .unwrap();
    (session, woken)
}

/// Poll the session until `done` holds for its frame and the events so far.
fn wait(
    session: &Session,
    woken: &mpsc::Receiver<()>,
    what: &str,
    mut done: impl FnMut(&Frame, &[Event]) -> bool,
) -> (Frame, Vec<Event>) {
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut frame = Frame::default();
    let mut events = Vec::new();
    loop {
        session.fill_frame(&mut frame).unwrap();
        events.extend(session.poll_events());
        if done(&frame, &events) {
            return (frame, events);
        }
        assert!(Instant::now() < deadline, "no {what}; events {events:?}");
        let _ = woken.recv_timeout(Duration::from_millis(20));
    }
}

#[test]
fn triggers_act_on_output() {
    let triggers = r##"
[[triggers]]
regex = 'error: (\w+)'
action = "highlight"
color = "#ff0000"
text_color = "#ffffff"

[[triggers]]
regex = 'error: (\w+) (\w+)'
action = "notify"
text = "$1 is $2"

[[triggers]]
regex = 'status=(\w+)'
action = "set_user_var"
var = "status"
text = "$1"

[[triggers]]
regex = '^== done'
action = "mark"

[[triggers]]
regex = 'Password:'
action = "send_text"
text = "hunter2\n"
instant = true
"##;
    let script = r"printf 'ok\nerror: disk full\nstatus=green\n== done\n'; printf 'Password: '; read answer; echo; echo got-$answer; sleep 5";
    let (session, woken) = session(script, triggers);
    let (frame, events) = wait(&session, &woken, "answered prompt", |frame, _| {
        frame.rows.iter().any(|row| {
            row.cells
                .iter()
                .map(|c| c.text.as_str())
                .collect::<String>()
                .contains("got-hunter2")
        })
    });
    // Highlight: on the row with the error, white text over red.
    let highlight = frame
        .overlays
        .iter()
        .find(|o| o.kind == OverlayKind::TriggerHighlight)
        .expect("a highlight");
    assert_eq!(highlight.rect.row, 1);
    assert_eq!(
        (highlight.rect.col, highlight.rect.cols),
        (0, "error: disk".len() as u16)
    );
    assert_eq!(
        frame.rows[1].cells[0].style.fg,
        kukka_core::frame_types::Rgb::new(0xff, 0xff, 0xff)
    );
    // Mark on the "== done" row.
    assert!(
        frame
            .overlays
            .iter()
            .any(|o| matches!(o.kind, OverlayKind::PromptMark { .. }) && o.rect.row == 3),
        "{:?}",
        frame.overlays
    );
    // Notification with the captures, and the user variable.
    assert!(
        events
            .iter()
            .any(|e| matches!(e, Event::Notification { body, .. } if body == "disk is full")),
        "{events:?}"
    );
    assert_eq!(session.user_var("status").as_deref(), Some("green"));
    assert!(
        session
            .trigger_stats()
            .lines
            .load(std::sync::atomic::Ordering::Relaxed)
            >= 4
    );
}

#[test]
fn floods_are_skipped_not_waited_for() {
    let triggers = "[[triggers]]\nregex = 'never-matches-kukka'\naction = \"mark\"\n";
    let (session, woken) = session("seq 1 200000; echo finished-kukka; sleep 5", triggers);
    wait(&session, &woken, "end of output", |frame, _| {
        frame.rows.iter().any(|row| {
            row.cells
                .iter()
                .map(|c| c.text.as_str())
                .collect::<String>()
                .contains("finished-kukka")
        })
    });
    let stats = session.trigger_stats();
    let lines = stats.lines.load(std::sync::atomic::Ordering::Relaxed);
    let skipped = stats
        .skipped_rows
        .load(std::sync::atomic::Ordering::Relaxed);
    assert!(lines + skipped > 0, "the worker saw the output");
    assert!(lines <= 200_001, "{lines}");
}
