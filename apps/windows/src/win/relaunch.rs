//! Relaunch to Update on Windows (docs/windows.md#relaunch-to-update, ADR 0045). The installed
//! build starts first, and the old windows close only after it answered:
//!
//! 1. The old process makes an event and starts the installed `pytty.exe` with
//!    `--relaunched-from <process id>-<number>` ([`start`]). The number names the event.
//! 2. The new process opens the old process, sets the event, and waits for the end of the old
//!    process before it touches the scripting pipe, the session or the hotkey
//!    ([`wait_for_old`]).
//! 3. The old process gets the answer, saves the session with the restart flag, closes its
//!    windows and ends. When there is no answer, it ends the new process and goes on.
//!
//! The old process lives until the new one has its handle, so the process id names it and not
//! another program. The event is there only while the old process waits: a start with an old
//! argument does not wait for anything.

use std::hash::{BuildHasher, Hasher};
use std::io;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::{Path, PathBuf};
use std::time::Duration;

use windows::Win32::Foundation::{ERROR_ALREADY_EXISTS, GetLastError, HANDLE, WAIT_OBJECT_0};
use windows::Win32::System::Diagnostics::Debug::{SEM_FAILCRITICALERRORS, SetThreadErrorMode};
use windows::Win32::System::Threading::{
    CreateEventW, CreateProcessW, EVENT_MODIFY_STATE, GetExitCodeProcess, OpenEventW, OpenProcess,
    PROCESS_CREATION_FLAGS, PROCESS_INFORMATION, PROCESS_SYNCHRONIZE, STARTUPINFOW, SetEvent,
    TerminateProcess, WaitForMultipleObjects, WaitForSingleObject,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AllowSetForegroundWindow, IDRETRY, MB_ICONWARNING, MB_RETRYCANCEL, MB_SETFOREGROUND,
    MessageBoxW,
};
use windows::core::{PCWSTR, PWSTR, w};

use super::util::{log, pcwstr, wide};
use crate::launch::OldProcess;

/// How long the installed build may take until it answers. An antivirus program can check a
/// new file at its first start.
pub const ANSWER_LIMIT: Duration = Duration::from_secs(30);
/// How long the new process waits for the end of the old one before it asks the user.
pub const END_LIMIT: Duration = Duration::from_secs(20);

/// Why the installed build does not take over.
#[derive(Debug)]
pub enum Failure {
    /// The file is not a complete program for this Windows.
    NotAProgram(PathBuf),
    /// Windows did not start the program.
    Start(PathBuf, io::Error),
    /// The program ended before it answered, with this exit code.
    Ended(PathBuf, u32),
    /// It did not answer in this time.
    NoAnswer(PathBuf, Duration),
    /// The session is not saved, so the old windows stay.
    Save(io::Error),
}

impl Failure {
    /// The heading of the message for the user.
    pub const HEADING: &'static str = "pytty did not relaunch";

    /// What failed, what is the state now, and how to correct it.
    pub fn text(&self) -> String {
        let (what, correct) = match self {
            Self::NotAProgram(exe) => (
                format!(
                    "The new version did not start: {} is damaged or not complete.",
                    exe.display()
                ),
                INSTALL_AGAIN,
            ),
            Self::Start(exe, err) => (
                format!("The new version did not start: {} ({err}).", exe.display()),
                INSTALL_AGAIN,
            ),
            Self::Ended(exe, code) => (
                format!(
                    "The new version started and ended at once: {} (exit code {code}).",
                    exe.display()
                ),
                INSTALL_AGAIN,
            ),
            Self::NoAnswer(exe, limit) => (
                format!(
                    "The new version did not answer in {} seconds: {}.",
                    limit.as_secs(),
                    exe.display()
                ),
                "Select Relaunch to Update again. If it fails again, install pytty again. If an \
                 antivirus program stops pytty.exe, allow the file in that program.",
            ),
            Self::Save(err) => (
                format!("The windows cannot be saved for the new version: {err}."),
                "Make sure that the disk has free space and that you can write to the folder \
                 %LOCALAPPDATA%\\pytty. Then select Relaunch to Update again.",
            ),
        };
        format!(
            "{what}\n\nYour windows and the programs in them are still open, in the old \
             version.\n\nTo correct it: {correct}"
        )
    }
}

const INSTALL_AGAIN: &str = "Install pytty again, then select Relaunch to Update again. If an \
                             antivirus program stops pytty.exe, allow the file in that program.";

/// The installed build, which waits for the end of this process.
#[derive(Debug)]
pub struct Started {
    process: OwnedHandle,
    pid: u32,
}

impl Started {
    /// It still waits; else its exit code.
    pub fn still_waits(&self) -> Result<(), u32> {
        exit_code(&self.process).map_or(Ok(()), Err)
    }

    /// The window of the new process comes to the front as the windows here go.
    pub fn allow_foreground(&self) {
        // SAFETY: a plain call with a process id. Windows refuses it when this process is not
        // in the foreground, and then the new windows open behind the others.
        let _ = unsafe { AllowSetForegroundWindow(self.pid) };
    }

    /// This process stays, so the new one must not run.
    pub fn stop(self) {
        // SAFETY: a process that this one started and that only waits.
        let _ = unsafe { TerminateProcess(raw(&self.process), 1) };
    }
}

/// Starts `exe`, the installed build, and waits for its answer. Blocks up to `limit`: call it
/// on a thread. The new process gets the environment and the working directory of this one, but
/// none of its handles and none of its arguments: `--cwd` and `--toggle-quick-terminal` say what
/// the first start opened, and the relaunch brings back what is open now.
pub fn start(exe: &Path, limit: Duration) -> Result<Started, Failure> {
    let old = OldProcess {
        pid: std::process::id(),
        // The keys of a `RandomState` are random.
        nonce: std::hash::RandomState::new().build_hasher().finish(),
    };
    start_with(exe, old, &format!("--relaunched-from {old}"), limit)
}

fn start_with(
    exe: &Path,
    old: OldProcess,
    arguments: &str,
    limit: Duration,
) -> Result<Started, Failure> {
    let failed = |err: io::Error| Failure::Start(exe.to_owned(), err);
    if !is_program(exe).map_err(failed)? {
        return Err(Failure::NotAProgram(exe.to_owned()));
    }
    let answer = create_event(old).map_err(failed)?;
    let started = create_process(exe, arguments).map_err(failed)?;
    let handles = [raw(&answer), raw(&started.process)];
    // SAFETY: two live handles. The result is the first of them that is set.
    let result = unsafe { WaitForMultipleObjects(&handles, false, millis(limit)) };
    match started.still_waits() {
        Err(code) => Err(Failure::Ended(exe.to_owned(), code)),
        Ok(()) if result == WAIT_OBJECT_0 => Ok(started),
        Ok(()) => {
            started.stop();
            Err(Failure::NoAnswer(exe.to_owned(), limit))
        }
    }
}

/// In the new process, before it opens anything that the two share: answers `old` and waits for
/// its end. After `limit`, `wait_again` decides with the process id; the function returns false
/// when it says no. Then, and when this process cannot wait, it must not go on.
pub fn wait_for_old(
    old: OldProcess,
    limit: Duration,
    mut wait_again: impl FnMut(u32) -> bool,
) -> bool {
    // SAFETY: plain calls with a process id and a NUL-terminated name.
    let process = unsafe { OpenProcess(PROCESS_SYNCHRONIZE, false, old.pid) }.map(own);
    let name = event_name(old);
    let answer = unsafe { OpenEventW(EVENT_MODIFY_STATE, false, pcwstr(&name)) }.map(own);
    let Ok(answer) = answer else {
        // Nobody waits for an answer: the old process is gone, or the argument is from an
        // earlier relaunch, and the id can be that of another program now.
        log!("relaunch: no old pytty waits, so this is a normal start");
        return true;
    };
    let process = match process {
        Ok(process) => process,
        Err(err) => {
            log!("relaunch: cannot wait for the old pytty: {err}");
            return false;
        }
    };
    // SAFETY: a live event.
    if let Err(err) = unsafe { SetEvent(raw(&answer)) } {
        log!("relaunch: cannot answer the old pytty: {err}");
        return false;
    }
    drop(answer);
    while !ends_in(&process, limit) {
        log!("relaunch: the old pytty ({}) did not end yet", old.pid);
        if !wait_again(old.pid) {
            return false;
        }
    }
    true
}

/// The question when the old process does not end. True: wait again.
pub fn ask_to_wait(pid: u32) -> bool {
    if super::util::capturing_logs() {
        // A debug script: nobody is there to answer.
        return false;
    }
    let text = wide(&old_does_not_end_text(pid));
    // SAFETY: a modal message box with NUL-terminated strings.
    let pressed = unsafe {
        MessageBoxW(
            None,
            pcwstr(&text),
            w!("pytty"),
            MB_RETRYCANCEL | MB_ICONWARNING | MB_SETFOREGROUND,
        )
    };
    pressed == IDRETRY
}

fn old_does_not_end_text(pid: u32) -> String {
    format!(
        "The old version of pytty did not end yet, so the new version waits. The two cannot run \
         with the same windows at the same time.\n\n\
         To correct it: select Retry to wait again. If it does not help, end the process \
         pytty.exe with the ID {pid} on the Details page of Task Manager, then select Retry.\n\n\
         With Cancel, the new version does not start. When the old version has ended, start pytty \
         from the Start menu. Your windows come back then."
    )
}

fn event_name(old: OldProcess) -> Vec<u16> {
    wide(&format!(r"Local\pytty-relaunch-{old}"))
}

/// The event with which the new process answers.
fn create_event(old: OldProcess) -> io::Result<OwnedHandle> {
    let name = event_name(old);
    // SAFETY: a NUL-terminated name; a manual-reset event that is not set.
    let event = unsafe { CreateEventW(None, true, false, pcwstr(&name)) }.map(own)?;
    // SAFETY: the error of the call above.
    if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
        return Err(io::Error::from(io::ErrorKind::AlreadyExists));
    }
    Ok(event)
}

/// Whether `exe` starts as a 64-bit Windows program does. For a file without this header (a
/// copy that is not complete), Windows shows its own message about a 16-bit program, and
/// `CreateProcessW` returns only after the user closed it.
fn is_program(exe: &Path) -> io::Result<bool> {
    use std::io::{Read, Seek, SeekFrom};
    // The offset of the PE header is at 0x3C. The header starts with its signature (4 bytes) and
    // the file header (20 bytes). Then comes the number that says 64-bit.
    let read = |file: &mut std::fs::File| -> io::Result<bool> {
        let mut dos = [0; 64];
        file.read_exact(&mut dos)?;
        let offset = u32::from_le_bytes([dos[60], dos[61], dos[62], dos[63]]);
        file.seek(SeekFrom::Start(offset.into()))?;
        let mut pe = [0; 26];
        file.read_exact(&mut pe)?;
        Ok(dos.starts_with(b"MZ") && pe.starts_with(b"PE\0\0") && pe[24..] == [0x0B, 0x02])
    };
    match read(&mut std::fs::File::open(exe)?) {
        Err(err) if err.kind() == io::ErrorKind::UnexpectedEof => Ok(false),
        result => result,
    }
}

/// `CreateProcessW` and not `std::process::Command`, which lets the new process inherit
/// handles: a pipe of a pane or of the scripting server must close with this process.
fn create_process(exe: &Path, arguments: &str) -> io::Result<Started> {
    let application: Vec<u16> = exe.as_os_str().encode_wide().chain([0]).collect();
    // A path has no quotation mark.
    let mut command: Vec<u16> = std::iter::once(u16::from(b'"'))
        .chain(exe.as_os_str().encode_wide())
        .chain(format!("\" {arguments}").encode_utf16())
        .chain([0])
        .collect();
    let startup = STARTUPINFOW {
        cb: size_of::<STARTUPINFOW>() as u32,
        ..Default::default()
    };
    let mut info = PROCESS_INFORMATION::default();
    // pytty says why the start failed, so Windows does not do it too. Only for this thread, which
    // ends after the start.
    // SAFETY: a plain call. When it fails, only the message of Windows can show.
    let _ = unsafe { SetThreadErrorMode(SEM_FAILCRITICALERRORS, None) };
    // SAFETY: NUL-terminated buffers that outlive the call; no environment block and no
    // directory, so the new process gets those of this one.
    unsafe {
        CreateProcessW(
            PCWSTR(application.as_ptr()),
            Some(PWSTR(command.as_mut_ptr())),
            None,
            None,
            false,
            PROCESS_CREATION_FLAGS(0),
            None,
            PCWSTR::null(),
            &startup,
            &mut info,
        )?;
    }
    drop(own(info.hThread));
    Ok(Started {
        process: own(info.hProcess),
        pid: info.dwProcessId,
    })
}

fn own(handle: HANDLE) -> OwnedHandle {
    // SAFETY: a handle that a call above just gave to this process.
    unsafe { OwnedHandle::from_raw_handle(handle.0) }
}

fn raw(handle: &OwnedHandle) -> HANDLE {
    HANDLE(handle.as_raw_handle())
}

fn millis(time: Duration) -> u32 {
    // `u32::MAX` means no limit.
    u32::try_from(time.as_millis()).map_or(u32::MAX - 1, |ms| ms.min(u32::MAX - 1))
}

fn ends_in(process: &OwnedHandle, limit: Duration) -> bool {
    // SAFETY: a live process handle.
    unsafe { WaitForSingleObject(raw(process), millis(limit)) == WAIT_OBJECT_0 }
}

/// The exit code of a process that has ended.
fn exit_code(process: &OwnedHandle) -> Option<u32> {
    ends_in(process, Duration::ZERO).then(|| {
        let mut code = 0;
        // SAFETY: a live process handle and a valid place for the code.
        let _ = unsafe { GetExitCodeProcess(raw(process), &mut code) };
        code
    })
}

/// The tests use this test program as the other process.
#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::process::{Child, Command, Stdio};
    use std::time::Instant;

    use super::*;

    const SOON: Duration = Duration::from_secs(20);
    const SHORT: Duration = Duration::from_millis(200);
    /// What the stand-in of the new process does, and the folder for its files.
    const ROLE: &str = "PYTTY_RELAUNCH_TEST_ROLE";
    const DIR: &str = "PYTTY_RELAUNCH_TEST_DIR";

    /// Ends its process when the test ends, also after a failure.
    struct Guard(Child);

    impl Drop for Guard {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    fn this_program() -> PathBuf {
        std::env::current_exe().unwrap()
    }

    fn temp(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("pytty-relaunch-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn until(what: &str, mut done: impl FnMut() -> bool) {
        let start = Instant::now();
        while !done() {
            assert!(start.elapsed() < SOON, "{what}");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// Runs the ignored test `name` of this program as another process.
    fn stand_in(name: &str, role: &str, dir: &Path) -> Guard {
        let child = Command::new(this_program())
            .args([
                "--ignored",
                "--exact",
                &format!("win::relaunch::tests::{name}"),
            ])
            .env(ROLE, role)
            .env(DIR, dir)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        Guard(child)
    }

    fn old_process(name: &str) -> OldProcess {
        OldProcess {
            pid: std::process::id(),
            nonce: name
                .bytes()
                .fold(7, |n, b| n * 31 % (1 << 40) + u64::from(b)),
        }
    }

    /// The other process: waits for the old one with the argument in `<dir>\old`.
    #[test]
    #[ignore = "the program that the tests start"]
    fn stand_in_new() {
        let dir = PathBuf::from(std::env::var_os(DIR).unwrap());
        let old = std::fs::read_to_string(dir.join("old")).unwrap();
        let role = std::env::var(ROLE).unwrap();
        let mut asked = 0;
        let go = wait_for_old(old.parse().unwrap(), SHORT, |pid| {
            asked += 1;
            std::fs::write(dir.join("asked"), pid.to_string()).unwrap();
            role == "patient"
        });
        std::fs::write(dir.join("result"), format!("{go} {}", asked > 0)).unwrap();
    }

    /// The other process: an old pytty that starts a new one and then ends.
    #[test]
    #[ignore = "the program that the tests start"]
    fn stand_in_old() {
        let dir = PathBuf::from(std::env::var_os(DIR).unwrap());
        let old = old_process("old");
        std::fs::write(dir.join("old"), old.to_string()).unwrap();
        let answer = create_event(old).unwrap();
        std::fs::write(dir.join("ready"), "").unwrap();
        assert!(ends_in(&answer, SOON), "the event is set");
        std::fs::write(dir.join("answered"), "").unwrap();
        until("the test lets the old process end", || {
            dir.join("end").exists()
        });
    }

    /// Two other processes: the new one answers at once, goes on only after the end of the old
    /// one, and asks again and again when the old one takes long.
    #[test]
    fn the_new_process_waits_for_the_end_of_the_old_one() {
        let dir = temp("waits");
        let mut old = stand_in("stand_in_old", "", &dir);
        until("the old process is ready", || dir.join("ready").exists());
        let mut new = stand_in("stand_in_new", "patient", &dir);
        until("the new process answers", || dir.join("answered").exists());
        let id = old.0.id().to_string();
        until(
            "it asks when the old one does not end, and names it",
            || std::fs::read_to_string(dir.join("asked")).is_ok_and(|asked| asked == id),
        );
        std::thread::sleep(SHORT * 2);
        assert!(!dir.join("result").exists(), "it waits");
        assert!(new.0.try_wait().unwrap().is_none());

        std::fs::write(dir.join("end"), "").unwrap();
        assert!(old.0.wait().unwrap().success());
        assert!(new.0.wait().unwrap().success());
        let result = std::fs::read_to_string(dir.join("result")).unwrap();
        assert_eq!(result, "true true");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// The old process does not end and the user selects Cancel: the new one gives up.
    #[test]
    fn the_new_process_gives_up_when_the_user_says_so() {
        let dir = temp("gives-up");
        let old = stand_in("stand_in_old", "", &dir);
        until("the old process is ready", || dir.join("ready").exists());
        let mut new = stand_in("stand_in_new", "impatient", &dir);
        assert!(new.0.wait().unwrap().success());
        let result = std::fs::read_to_string(dir.join("result")).unwrap();
        assert_eq!(result, "false true");
        drop(old);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// An id that no process has, and the id of a program that is not the old pytty: nobody made
    /// the event, so the start goes on at once.
    #[test]
    fn an_argument_of_an_earlier_relaunch_does_not_wait() {
        let start = Instant::now();
        for pid in [u32::MAX - 3, std::process::id()] {
            let old = OldProcess { pid, nonce: 1 };
            assert!(wait_for_old(old, SOON, |_| panic!("no question")));
        }
        assert!(start.elapsed() < Duration::from_secs(5));
    }

    /// The event is there, but the process id is not valid: it must not run next to an old
    /// pytty that it cannot wait for, and it must not answer.
    #[test]
    fn a_process_that_it_cannot_wait_for_gets_no_answer() {
        let old = OldProcess {
            pid: u32::MAX - 3,
            nonce: 2,
        };
        let answer = create_event(old).unwrap();
        assert!(!wait_for_old(old, SHORT, |_| panic!("no question")));
        assert!(!ends_in(&answer, Duration::ZERO), "the event is not set");
        assert!(create_event(old).is_err(), "a name is for one relaunch");
    }

    /// This test program does not know the argument and ends with an error, as a build from
    /// before the relaunch does.
    #[test]
    fn a_new_process_that_ends_at_once_is_a_failure() {
        let failure = start(&this_program(), SOON).unwrap_err();
        assert!(
            matches!(&failure, Failure::Ended(_, code) if *code != 0),
            "{failure:?}"
        );
        let text = failure.text();
        assert!(
            text.contains("ended at once") && text.contains("To correct it: "),
            "{text}"
        );
    }

    #[test]
    fn a_missing_or_broken_program_is_a_failure() {
        let dir = temp("broken");
        let missing = dir.join("pytty.exe");
        let failure = start(&missing, SOON).unwrap_err();
        assert!(matches!(&failure, Failure::Start(..)), "{failure:?}");
        let text = failure.text();
        assert!(text.contains(&missing.display().to_string()), "{text}");
        assert!(text.contains("are still open") && text.contains("Install pytty again"));
        // Files that are not complete. Windows must not get them: it shows a message of its own
        // on the screen for each, and waits for the user.
        let program = std::fs::read(this_program()).unwrap();
        for broken in [&b""[..], b"not a program", &program[..64], &program[..100]] {
            std::fs::write(&missing, broken).unwrap();
            let failure = start(&missing, SOON).unwrap_err();
            assert!(matches!(&failure, Failure::NotAProgram(_)), "{failure:?}");
            let text = failure.text();
            assert!(text.contains("is damaged or not complete"), "{text}");
        }
        assert!(is_program(&this_program()).unwrap());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Starts an ignored test of this program with [`start_with`].
    fn start_stand_in(
        name: &str,
        dir: &Path,
        old: OldProcess,
        limit: Duration,
    ) -> Result<Started, Failure> {
        // The folder is a second filter of the test program, which matches no test.
        let test = format!("win::relaunch::tests::{name}");
        let arguments = format!("--ignored --exact {test} \"{}\"", dir.display());
        start_with(&this_program(), old, &arguments, limit)
    }

    #[test]
    #[ignore = "the program that the tests start"]
    fn stand_in_silent() {
        std::thread::sleep(SOON * 2);
    }

    #[test]
    #[ignore = "the program that the tests start"]
    fn stand_in_answers() {
        let dir = PathBuf::from(std::env::args_os().next_back().unwrap());
        let old = std::fs::read_to_string(dir.join("old")).unwrap();
        assert!(wait_for_old(old.parse().unwrap(), SOON, |_| false));
    }

    /// A program that runs but does not answer is ended after the limit.
    #[test]
    fn a_new_process_that_does_not_answer_is_ended() {
        let dir = temp("silent");
        let old = old_process("silent");
        let limit = Duration::from_secs(1);
        let begin = Instant::now();
        let failure = start_stand_in("stand_in_silent", &dir, old, limit).unwrap_err();
        assert!(matches!(failure, Failure::NoAnswer(..)), "{failure:?}");
        assert!((limit..SOON).contains(&begin.elapsed()));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// This process is the old one: it gets the answer, the new process waits, and when this
    /// process decides to stay, the new one ends.
    #[test]
    fn the_old_process_gets_the_answer_and_can_still_stay() {
        let dir = temp("answers");
        let old = old_process("answers");
        std::fs::write(dir.join("old"), old.to_string()).unwrap();
        let started = start_stand_in("stand_in_answers", &dir, old, SOON).unwrap();
        std::thread::sleep(SHORT);
        assert_eq!(started.still_waits(), Ok(()));
        let process = started.process.try_clone().unwrap();
        started.stop();
        assert!(ends_in(&process, SOON));
        assert_eq!(exit_code(&process), Some(1));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn each_message_says_what_to_do() {
        let exe = PathBuf::from(r"C:\pytty\pytty.exe");
        for failure in [
            Failure::NotAProgram(exe.clone()),
            Failure::Start(exe.clone(), io::Error::other("x")),
            Failure::Ended(exe.clone(), 2),
            Failure::NoAnswer(exe, ANSWER_LIMIT),
            Failure::Save(io::Error::other("x")),
        ] {
            let text = failure.text();
            assert_eq!(text.matches("To correct it: ").count(), 1, "{text}");
            assert!(text.contains("still open"), "{text}");
        }
        assert!(old_does_not_end_text(77).contains("ID 77"));
    }
}
