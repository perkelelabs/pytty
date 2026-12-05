//! Program resume (OSC 7577, the Program Resume Protocol, revision 0.6): a program tells
//! the terminal how to start it again, and the terminal starts it at the next launch when
//! it is gone (ADR 0023).
//!
//! Each pane's program gets a token of its own ([`new_token`], `OSC7577_TOKEN`). A report
//! that its mac proves made with the token ([`kukka_vt::check_report`]) passes the owner
//! check: its process runs, as this user, in this pane. Then it is a [`ResumeRecord`] of
//! the pane, until its owner sends `clear` or ends. At quit the pane saves one record;
//! [`resume_command`] starts it again through the command the pane started with.
//!
//! Records live in memory; they are saved with the session at quit only.

use std::collections::HashMap;
use std::io;
use std::path::PathBuf;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use kukka_pty::ProcessFacts;
use kukka_vt::Verdict;
use serde::{Deserialize, Serialize};

/// Records a pane keeps, one for each process; a report of one more process drops the
/// oldest.
pub(crate) const MAX_RECORDS: usize = 16;
/// Reports that wait for the owner check; more that arrive before it are dropped.
pub(crate) const MAX_QUEUED: usize = 16;
/// An owner that ended this shortly before the pane was saved still counts as running:
/// at logout a program can end just before the terminal does.
pub(crate) const GRACE: Duration = Duration::from_secs(2);

/// A new token: 32 random bytes as base64url, 43 characters. `None` when the system has
/// no random bytes to give.
pub(crate) fn new_token() -> Option<String> {
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes)
        .inspect_err(|err| log::warn!("no token for program resume: {err}"))
        .ok()?;
    Some(URL_SAFE_NO_PAD.encode(bytes))
}

/// Seconds since the Unix epoch, as reports give their time.
pub(crate) fn unix_now() -> i64 {
    let since = SystemTime::now().duration_since(UNIX_EPOCH);
    since.map_or(0, |since| {
        i64::try_from(since.as_secs()).unwrap_or(i64::MAX)
    })
}

/// A program that reported how to start it again, as a pane keeps and saves it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResumeRecord {
    /// The program and its arguments, as data.
    pub argv: Vec<String>,
    /// The directory of the report: the program starts there, or not at all.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<PathBuf>,
    /// The directory of the owner when kukka took the report (without `cwd`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner_cwd: Option<PathBuf>,
    /// The user kukka ran as ([`kukka_pty::user_id`]): another one never starts it.
    pub user: String,
    /// The owner process.
    pub pid: u32,
    /// When the owner started; `None` when it could not be checked (the mac decided).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start: Option<u64>,
    /// The time of the report.
    pub time: i64,
    /// How far below the first process of the pane the owner is.
    #[serde(skip)]
    depth: Option<u32>,
    /// When the owner was first seen gone.
    #[serde(skip)]
    gone_at: Option<Instant>,
}

impl ResumeRecord {
    /// The same record, of process `pid` that started at `start`: the one that kukka
    /// started from it, which owns it from now on.
    pub(crate) fn owned_by(self, pid: u32, start: Option<u64>) -> Self {
        Self {
            pid,
            start,
            time: unix_now(),
            depth: None,
            gone_at: None,
            ..self
        }
    }
}

/// The records of a pane and the token that proves its reports.
#[derive(Default)]
pub(crate) struct Records {
    token: Option<String>,
    records: Vec<ResumeRecord>,
    /// The time of the last accepted report of each process, within the time window.
    last_time: HashMap<u32, i64>,
}

impl Records {
    pub(crate) fn new(token: Option<String>) -> Self {
        Self {
            token,
            ..Self::default()
        }
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.records.is_empty()
    }

    /// Check a report that arrived at `now` (Unix seconds): the mac and the time, then
    /// the owner with `facts` ([`kukka_pty::PtyMaster::process_facts`]). An owner that
    /// ended, runs as another user or not in the pane fails, and the report is rejected.
    /// When `facts` cannot check processes at all (a Flatpak host agent of an older
    /// version), the mac alone decides; any other error (an agent that does not answer
    /// in time) rejects the report. A rejected report removes the records of its owner.
    pub(crate) fn report(
        &mut self,
        body: &[u8],
        now: i64,
        facts: impl Fn(u32) -> io::Result<Option<ProcessFacts>>,
        cwd_of: impl Fn(u32) -> Option<PathBuf>,
    ) {
        let Some(token) = &self.token else {
            return;
        };
        self.last_time
            .retain(|_, time| *time >= now.saturating_sub(kukka_vt::TIME_WINDOW));
        let last = |pid| self.last_time.get(&pid).copied();
        let report = match kukka_vt::check_report(body, token, now, last) {
            Verdict::Ignored => return,
            Verdict::Rejected { pid } => {
                if let Some(pid) = pid {
                    self.remove(pid);
                }
                return;
            }
            Verdict::Accepted(report) => report,
        };
        let pid = report.pid;
        let owner = match facts(pid) {
            Ok(Some(owner)) if owner.same_user && owner.depth.is_some() => Some(owner),
            Ok(_) => {
                log::debug!("a program resume report of process {pid} failed the owner check");
                self.remove(pid);
                return;
            }
            Err(err) if err.kind() == io::ErrorKind::Unsupported => {
                log::debug!("process {pid} cannot be checked ({err}): its mac decides");
                None
            }
            Err(err) => {
                log::warn!("a program resume report of process {pid} is rejected: {err}");
                self.remove(pid);
                return;
            }
        };
        self.last_time.insert(pid, report.time);
        self.remove(pid);
        let Some(argv) = report.argv else {
            return;
        };
        if self.records.len() >= MAX_RECORDS
            && let Some(oldest) = (0..self.records.len()).min_by_key(|&i| self.records[i].time)
        {
            self.records.remove(oldest);
        }
        let cwd = report.cwd.map(PathBuf::from);
        self.records.push(ResumeRecord {
            owner_cwd: cwd.is_none().then(|| cwd_of(pid)).flatten(),
            cwd,
            argv,
            user: kukka_pty::user_id(),
            pid,
            start: owner.map(|owner| owner.start),
            time: report.time,
            depth: owner.and_then(|owner| owner.depth),
            gone_at: None,
        });
    }

    fn remove(&mut self, pid: u32) {
        self.records.retain(|record| record.pid != pid);
    }

    /// Forget the records whose owner ended more than [`GRACE`] before `now`; one that
    /// ends now is noted, and forgiven when its owner is seen again (a lookup that
    /// failed for a moment). `start_of` tells when a process started
    /// ([`kukka_pty::PtyMaster::process_start`]). A record whose owner was not checked
    /// stays until `clear`.
    pub(crate) fn check_owners(
        &mut self,
        now: Instant,
        start_of: impl Fn(u32) -> io::Result<Option<u64>>,
    ) {
        self.records.retain_mut(|record| {
            let Some(start) = record.start else {
                return true;
            };
            let gone = match start_of(record.pid) {
                Ok(Some(owner)) => owner != start,
                Ok(None) => true,
                Err(_) => false,
            };
            if !gone {
                record.gone_at = None;
                return true;
            }
            let since = *record.gone_at.get_or_insert(now);
            now.saturating_duration_since(since) <= GRACE
        });
    }

    /// The record to resume, after [`Records::check_owners`]: the owner nearest to the
    /// first process of the pane (an ancestor before what it started), then the newest
    /// report. ponytail: of owners that are not ancestors of each other (stopped jobs) the
    /// nearest wins, not the foreground one.
    pub(crate) fn choose(
        &mut self,
        now: Instant,
        start_of: impl Fn(u32) -> io::Result<Option<u64>>,
    ) -> Option<ResumeRecord> {
        self.check_owners(now, start_of);
        let key = |r: &&ResumeRecord| (r.depth.unwrap_or(u32::MAX), std::cmp::Reverse(r.time));
        self.records.iter().min_by_key(key).cloned()
    }

    /// Keep `record` again (a pane attached to its program again), when its owner still
    /// runs: `facts` as in [`Records::report`].
    pub(crate) fn adopt(
        &mut self,
        record: ResumeRecord,
        facts: impl Fn(u32) -> io::Result<Option<ProcessFacts>>,
    ) {
        let depth = match (record.start, facts(record.pid)) {
            (None, _) => None,
            (Some(start), Ok(Some(owner))) if owner.start == start => owner.depth,
            (Some(_), Ok(_)) => return,
            (Some(_), Err(_)) => None,
        };
        self.remove(record.pid);
        self.records.push(ResumeRecord { depth, ..record });
    }
}

/// The command that starts `argv` again through `launch`, the command the pane started
/// with (ADR 0023): zsh, bash, sh and dash with their login flag, `-i` (the startup files
/// run) and a fixed script, with `argv` as its positional parameters. `exec` and `command`
/// run the program found on `PATH`, not a function or a builtin of the same name. Any
/// other command, and no command: `argv` is the first process.
pub(crate) fn resume_command(launch: &[String], argv: &[String]) -> Vec<String> {
    let Some((program, login)) = crate::shell_integration::interactive_shell(launch) else {
        return argv.to_vec();
    };
    let program = program.to_string_lossy().into_owned();
    let name = program.rsplit(['/', '\\']).next().unwrap_or_default();
    let name = name.trim_start_matches('-').to_ascii_lowercase();
    let name = name.strip_suffix(".exe").unwrap_or(&name);
    let script = match name {
        "zsh" => r#"exec command -- "$@""#,
        "bash" | "sh" | "dash" => r#"exec "$@""#,
        _ => return argv.to_vec(),
    };
    let mut command = vec![program.clone()];
    if login {
        command.push("-l".into());
    }
    command.extend(["-i", "-c", script, name].map(String::from));
    command.extend(argv.iter().cloned());
    command
}

#[cfg(test)]
mod tests {
    use sha2::{Digest, Sha256};

    use super::*;

    const TOKEN: &str = "a-token-of-the-pane-0123456789";
    const NOW: i64 = 1_795_543_200;

    fn report(signed: &str) -> Vec<u8> {
        let mut hash = Sha256::new();
        hash.update(format!("{signed}:{TOKEN}"));
        let mac: String = hash.finalize().iter().map(|b| format!("{b:02x}")).collect();
        format!("{signed}:mac={mac}").into_bytes()
    }

    fn argv(pid: u32, time: i64, words: &[&str]) -> Vec<u8> {
        let base64 = base64::engine::general_purpose::STANDARD_NO_PAD;
        let words: Vec<String> = words.iter().map(|w| base64.encode(w)).collect();
        report(&format!("pid={pid}:time={time}:argv={}", words.join(",")))
    }

    fn owner(start: u64, depth: u32) -> io::Result<Option<ProcessFacts>> {
        Ok(Some(ProcessFacts {
            start,
            same_user: true,
            depth: Some(depth),
        }))
    }

    fn no_cwd(_: u32) -> Option<PathBuf> {
        None
    }

    fn pids(records: &Records) -> Vec<u32> {
        records.records.iter().map(|r| r.pid).collect()
    }

    #[test]
    fn tokens_are_new_and_fit_the_specification() {
        let (a, b) = (new_token().unwrap(), new_token().unwrap());
        assert_ne!(a, b);
        assert_eq!(a.len(), 43);
        assert!(
            a.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        );
    }

    #[test]
    fn a_report_that_passes_the_owner_check_is_kept_and_clear_removes_it() {
        let mut records = Records::new(Some(TOKEN.into()));
        records.report(
            &argv(7, NOW, &["nvim", "a b"]),
            NOW,
            |_| owner(11, 1),
            no_cwd,
        );
        let kept = &records.records[0];
        assert_eq!(kept.argv, ["nvim", "a b"]);
        assert_eq!((kept.pid, kept.start, kept.depth), (7, Some(11), Some(1)));
        assert_eq!(kept.user, kukka_pty::user_id());
        // A newer report of the same process replaces it; clear removes it.
        records.report(
            &argv(7, NOW + 1, &["nvim", "c"]),
            NOW + 1,
            |_| owner(11, 1),
            no_cwd,
        );
        assert_eq!(records.records.len(), 1);
        assert_eq!(records.records[0].argv, ["nvim", "c"]);
        let clear = report(&format!("pid=7:time={}:clear=1", NOW + 2));
        records.report(&clear, NOW + 2, |_| owner(11, 1), no_cwd);
        assert!(records.is_empty());
        // Sent again within the time window, the older report has no effect.
        records.report(
            &argv(7, NOW + 1, &["nvim"]),
            NOW + 3,
            |_| owner(11, 1),
            no_cwd,
        );
        assert!(records.is_empty());
    }

    #[test]
    fn a_failed_owner_check_rejects_the_report_and_removes_the_records_of_its_owner() {
        let mut records = Records::new(Some(TOKEN.into()));
        records.report(&argv(7, NOW, &["vim"]), NOW, |_| owner(1, 1), no_cwd);
        let other_user = |_| {
            Ok(Some(ProcessFacts {
                start: 1,
                same_user: false,
                depth: Some(1),
            }))
        };
        records.report(&argv(7, NOW, &["vim"]), NOW, other_user, no_cwd);
        assert!(records.is_empty());
        let elsewhere = |_| {
            Ok(Some(ProcessFacts {
                start: 1,
                same_user: true,
                depth: None,
            }))
        };
        records.report(&argv(7, NOW, &["vim"]), NOW, elsewhere, no_cwd);
        records.report(&argv(8, NOW, &["vim"]), NOW, |_| Ok(None), no_cwd);
        assert!(records.is_empty());
        // Without a token nothing is taken; without a valid mac nothing is removed.
        records.report(&argv(9, NOW, &["vim"]), NOW, |_| owner(1, 1), no_cwd);
        let mut forged = argv(9, NOW + 1, &["sh"]);
        *forged.last_mut().unwrap() ^= 1;
        records.report(&forged, NOW + 1, |_| Ok(None), no_cwd);
        assert_eq!(pids(&records), [9]);
        let mut tokenless = Records::new(None);
        tokenless.report(&argv(9, NOW, &["vim"]), NOW, |_| owner(1, 1), no_cwd);
        assert!(tokenless.is_empty());
    }

    #[test]
    fn without_an_owner_check_the_mac_decides_and_the_record_stays() {
        let mut records = Records::new(Some(TOKEN.into()));
        let unknown = |_| Err(io::Error::from(io::ErrorKind::Unsupported));
        records.report(&argv(7, NOW, &["vim"]), NOW, unknown, |_| Some("/w".into()));
        assert_eq!(records.records[0].start, None);
        assert_eq!(records.records[0].owner_cwd.as_deref(), Some("/w".as_ref()));
        records.check_owners(Instant::now(), |_| Ok(None));
        assert_eq!(pids(&records), [7]);
    }

    #[test]
    fn a_report_that_the_agent_does_not_check_in_time_is_rejected() {
        let mut records = Records::new(Some(TOKEN.into()));
        records.report(&argv(7, NOW, &["vim"]), NOW, |_| owner(5, 1), no_cwd);
        let late = |_| Err(io::Error::from(io::ErrorKind::TimedOut));
        records.report(&argv(8, NOW, &["sh"]), NOW, late, no_cwd);
        assert_eq!(pids(&records), [7], "not taken");
        records.report(&argv(7, NOW + 1, &["vim", "a"]), NOW + 1, late, no_cwd);
        assert!(records.is_empty(), "as a failed owner check");
    }

    #[test]
    fn an_owner_that_ended_goes_after_the_grace() {
        let mut records = Records::new(Some(TOKEN.into()));
        records.report(&argv(7, NOW, &["vim"]), NOW, |_| owner(5, 1), no_cwd);
        records.report(&argv(8, NOW, &["less"]), NOW, |_| owner(6, 2), no_cwd);
        let start = Instant::now();
        // 8 ended; 7's pid went to a new process.
        let start_of = |pid| Ok((pid == 7).then_some(99));
        records.check_owners(start, start_of);
        assert_eq!(pids(&records), [7, 8], "within the grace");
        records.check_owners(start + GRACE + Duration::from_millis(1), start_of);
        assert!(records.is_empty());
    }

    #[test]
    fn an_owner_seen_again_is_not_gone() {
        let mut records = Records::new(Some(TOKEN.into()));
        records.report(&argv(7, NOW, &["vim"]), NOW, |_| owner(5, 1), no_cwd);
        let start = Instant::now();
        // Two lookups that fail for a moment, more than the grace apart.
        let later = start + GRACE * 2;
        records.check_owners(start, |_| Ok(None));
        records.check_owners(start + Duration::from_millis(1), |_| Ok(Some(5)));
        records.check_owners(later, |_| Ok(None));
        assert_eq!(pids(&records), [7]);
        records.check_owners(later + GRACE + Duration::from_millis(1), |_| Ok(None));
        assert!(records.is_empty());
    }

    #[test]
    fn the_nearest_owner_then_the_newest_report_is_chosen() {
        let mut records = Records::new(Some(TOKEN.into()));
        records.report(&argv(8, NOW, &["less"]), NOW, |_| owner(1, 2), no_cwd);
        records.report(&argv(7, NOW - 5, &["vim"]), NOW, |_| owner(1, 1), no_cwd);
        records.report(&argv(9, NOW - 1, &["top"]), NOW, |_| owner(1, 1), no_cwd);
        let chosen = records.choose(Instant::now(), |_| Ok(Some(1))).unwrap();
        assert_eq!(chosen.argv, ["top"]);
    }

    #[test]
    fn a_pane_keeps_at_most_sixteen_records() {
        let mut records = Records::new(Some(TOKEN.into()));
        for pid in 1..=MAX_RECORDS as u32 + 1 {
            let time = NOW - 30 + i64::from(pid);
            records.report(&argv(pid, time, &["vim"]), NOW, |_| owner(1, 1), no_cwd);
        }
        assert_eq!(records.records.len(), MAX_RECORDS);
        assert!(!pids(&records).contains(&1), "the oldest went");
    }

    #[test]
    fn an_adopted_record_stays_only_while_its_owner_runs() {
        let mut records = Records::new(None);
        let record = ResumeRecord {
            argv: vec!["vim".into()],
            cwd: None,
            owner_cwd: None,
            user: kukka_pty::user_id(),
            pid: 7,
            start: Some(5),
            time: NOW,
            depth: None,
            gone_at: None,
        };
        records.adopt(record.clone(), |_| owner(6, 1));
        assert!(records.is_empty());
        records.adopt(record, |_| owner(5, 1));
        assert_eq!(records.records[0].depth, Some(1));
    }

    #[test]
    fn a_shell_starts_the_program_with_its_arguments_as_data() {
        let argv = words(&["nvim", "$(reboot)", "a; b"]);
        assert_eq!(
            resume_command(&words(&["/bin/zsh", "-l"]), &argv),
            words(&[
                "/bin/zsh",
                "-l",
                "-i",
                "-c",
                r#"exec command -- "$@""#,
                "zsh",
                "nvim",
                "$(reboot)",
                "a; b"
            ])
        );
        assert_eq!(
            resume_command(&words(&["/usr/bin/bash"]), &argv)[..5],
            words(&["/usr/bin/bash", "-i", "-c", r#"exec "$@""#, "bash"])
        );
        assert_eq!(
            resume_command(&words(&["dash", "-i"]), &argv)[1..4],
            words(&["-i", "-c", r#"exec "$@""#])
        );
        // Other shells, commands with arguments and no command: the program itself.
        let launches: [&[&str]; 5] = [
            &["fish", "-l"],
            &["pwsh"],
            &["bash", "-c", "x"],
            &["htop"],
            &[],
        ];
        for launch in launches {
            assert_eq!(resume_command(&words(launch), &argv), argv, "{launch:?}");
        }
    }

    /// The real zsh and bash, as login shells of the pane, give the program its arguments
    /// as they were. The user's startup files stay out: `HOME` and `ZDOTDIR` are an empty
    /// directory. A shell that is not installed is skipped.
    #[cfg(unix)]
    #[test]
    fn real_shells_start_the_program_with_its_arguments_as_data() {
        let hostile = [
            "$(echo no)",
            "a; echo no",
            "`echo no`",
            "a b",
            "'\"",
            "*",
            "-n",
            "",
        ];
        let home = std::env::temp_dir().join(format!("kukka-resume-shells-{}", std::process::id()));
        std::fs::create_dir_all(&home).unwrap();
        // Without startup files an interactive zsh can offer its new-user menu.
        std::fs::write(home.join(".zshrc"), "").unwrap();
        let mut argv = words(&["printf", "[%s]"]);
        argv.extend(words(&hostile));
        let expected: String = hostile.iter().map(|word| format!("[{word}]")).collect();
        for name in ["zsh", "bash"] {
            let found = ["/bin", "/usr/bin"].map(|dir| format!("{dir}/{name}"));
            let Some(shell) = found
                .into_iter()
                .find(|path| std::path::Path::new(path).exists())
            else {
                eprintln!("skipped: no {name}");
                continue;
            };
            let command = resume_command(&[shell.clone(), "-l".into()], &argv);
            let output = std::process::Command::new(&command[0])
                .args(&command[1..])
                .env("HOME", &home)
                .env("ZDOTDIR", &home)
                .stdin(std::process::Stdio::null())
                .output()
                .unwrap();
            let stderr = String::from_utf8_lossy(&output.stderr);
            assert_eq!(
                String::from_utf8_lossy(&output.stdout),
                expected,
                "{shell}: {stderr}"
            );
        }
        let _ = std::fs::remove_dir_all(&home);
    }

    fn words(words: &[&str]) -> Vec<String> {
        words.iter().map(|word| (*word).to_owned()).collect()
    }
}
