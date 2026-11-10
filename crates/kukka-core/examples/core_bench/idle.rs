//! Idle wakeups: sessions sitting at a prompt (half of them with a trigger, which runs a
//! worker thread) for a while, counting the process's context switches meanwhile. Each
//! switch is a thread waking up; an idle core should cause none.

use std::sync::Arc;
use std::time::Duration;

use kukka_core::{Appearance, Config, GridSize};

use crate::{sys, util};

pub fn run(sessions: usize, seconds: u64, command: &[&str], size: GridSize) {
    let triggers = Config::from_toml("[[triggers]]\nregex = 'error'\naction = \"notify\"\n")
        .expect("trigger config");
    let mut all = Vec::new();
    for i in 0..sessions {
        let mut config = util::session_config(command, size);
        if i % 2 == 1 {
            config.triggers = triggers
                .session_config(None, Appearance::Dark, size)
                .triggers;
        }
        all.push(util::spawn(config));
    }
    for (session, signal) in &all {
        util::settle(
            session,
            signal,
            Duration::from_millis(300),
            Duration::from_secs(10),
        );
    }
    // Let anything that runs once after output (compression of idle scrollback) pass.
    std::thread::sleep(Duration::from_secs(12));
    let before = sys::usage();
    std::thread::sleep(Duration::from_secs(seconds));
    let after = sys::usage();
    let wakeups = match (before.switches, after.switches) {
        // This thread's own sleep and the two reads are a few of them.
        (Some(a), Some(b)) => format!("{}", b.saturating_sub(a)),
        _ => "n/a".to_owned(),
    };
    println!(
        "idle: {sessions} sessions ({} with a trigger) for {seconds} s: {wakeups} context switches",
        sessions / 2
    );
    drop(Arc::new(all));
}
