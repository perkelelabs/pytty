//! Triggers on real output: a shell prints lines, the trigger worker matches them and
//! highlights, marks, notifies, sets a user variable and answers a prompt.
#![cfg(unix)]

use std::sync::Arc;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use pytty_core::frame_types::{Frame, OverlayKind};
use pytty_core::{Config, Event, GridSize, Session};

fn session(script: &str, triggers: &str) -> (Session, mpsc::Receiver<()>) {
    let config = Config::from_toml(triggers).unwrap();
    assert!(
        config
            .diagnostics(pytty_core::Platform::current())
            .is_empty()
    );
    let mut session_config =
        config.session_config(None, pytty_core::Appearance::Dark, GridSize::new(80, 24));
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
        if Instant::now() >= deadline {
            let screen: Vec<String> = frame
                .rows
                .iter()
                .map(|row| {
                    row.cells
                        .iter()
                        .map(|c| c.text.as_str())
                        .collect::<String>()
                        .trim_end()
                        .to_owned()
                })
                .filter(|row| !row.is_empty())
                .collect();
            let stats = session.trigger_stats();
            panic!(
                "no {what}; events {events:?}; screen {screen:?}; lines {}, fired {}",
                stats.lines.load(std::sync::atomic::Ordering::Relaxed),
                stats.fired.load(std::sync::atomic::Ordering::Relaxed)
            );
        }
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
        .find(|o| matches!(o.kind, OverlayKind::TriggerHighlight))
        .expect("a highlight");
    assert_eq!(highlight.rect.row, 1);
    assert_eq!(
        (highlight.rect.col, highlight.rect.cols),
        (0, "error: disk".len() as u16)
    );
    assert_eq!(
        frame.rows[1].cells[0].style.fg,
        pytty_core::frame_types::Rgb::new(0xff, 0xff, 0xff)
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

fn row_text(frame: &Frame, row: u16) -> String {
    frame.rows[usize::from(row)]
        .cells
        .iter()
        .map(|c| c.text.as_str())
        .collect::<String>()
        .trim_end()
        .to_owned()
}

/// The text of the rows with trigger highlights.
fn highlighted(frame: &Frame) -> Vec<String> {
    frame
        .overlays
        .iter()
        .filter(|o| matches!(o.kind, OverlayKind::TriggerHighlight))
        .map(|o| row_text(frame, o.rect.row))
        .collect()
}

#[test]
fn every_line_of_a_flood_is_matched_and_placed() {
    // Highlights all through the flood: placed where they scrolled to, not only near the end.
    let triggers = r##"
[[triggers]]
regex = '^(\d+)$'
action = "set_user_var"
var = "n"
text = "$1"
[[triggers]]
regex = '^19\d{3}5$|^199990$'
action = "highlight"
color = "#00ff00"
"##;
    let (session, woken) = session("seq 1 200000; sleep 5", triggers);
    let (frame, _) = wait(&session, &woken, "the last line matched", |frame, _| {
        // Highlights are placed in batches: wait for the last one.
        session.user_var("n").as_deref() == Some("200000")
            && highlighted(frame).iter().any(|t| t == "199995")
    });
    let mut at_end = highlighted(&frame);
    at_end.sort();
    assert_eq!(at_end, ["199985", "199990", "199995"]);
    // Thousands of rows up, the highlights are on the lines that matched.
    session.scroll(pytty_core::Scroll::Lines(-5000));
    let mut frame = Frame::default();
    session.fill_frame(&mut frame).unwrap();
    let up = highlighted(&frame);
    assert!(up.len() >= 2, "{up:?}");
    assert!(
        up.iter()
            .all(|t| t.len() == 6 && t.starts_with("19") && t.ends_with('5')),
        "{up:?}"
    );
    let stats = session.trigger_stats();
    let load = |n: &std::sync::atomic::AtomicU64| n.load(std::sync::atomic::Ordering::Relaxed);
    assert_eq!(load(&stats.lines), 200_000);
    assert_eq!(load(&stats.lost_bytes), 0);
    // 200000 user variables, 1000 highlights in the flood and the one at its end.
    assert_eq!(load(&stats.fired), 201_001);
    assert_eq!(load(&stats.unplaced), 0);
}
