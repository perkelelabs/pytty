//! "Relaunch to Update": the notice of a newer installed build ([`crate::update`]).

use std::path::PathBuf;
use std::sync::atomic::Ordering;

use super::{Notify, Workspace, WorkspaceEvent};
use crate::layout::WindowId;
use crate::update::{UpdateNotice, Watch};

/// Relaunch to Update, and the launch that follows it.
#[derive(Default)]
pub(super) struct Restart {
    /// The quit to come is a restart ([`Workspace::restarting`]).
    pub(super) requested: bool,
    /// This launch follows a restart ([`Workspace::restarted`]).
    pub(super) followed: bool,
    /// The hotkey window is on the screen ([`Workspace::set_hotkey_window_shown`]).
    pub(super) hotkey_shown: bool,
    /// The hotkey window of the restart, with its programs, that the frontend has not
    /// shown yet.
    pub(super) hotkey_waiting: Option<WindowId>,
    /// That window was on the screen at the restart.
    pub(super) hotkey_was_shown: bool,
}

impl Workspace {
    /// Look for a newer installed build of pytty, one time each minute, on a thread of its
    /// own. `running` is the version of this build (`pytty_version::VERSION`). Call it at
    /// start, after [`Workspace::enable_process_daemon`]: a new daemon file is a sign too.
    /// A newer build gives [`WorkspaceEvent::UpdateInstalled`].
    pub fn watch_installed_build(&mut self, running: &str) {
        let Some(watch) = Watch::for_this_app(self.processes.program()) else {
            return;
        };
        self.watch_installed_build_with(running, watch, super::default_state_dir());
    }

    /// [`Workspace::watch_installed_build`] for the files of `watch`, with the state file
    /// of a declined build in `state_dir`.
    pub fn watch_installed_build_with(
        &mut self,
        running: &str,
        watch: Watch,
        state_dir: Option<PathBuf>,
    ) {
        let notifier = self.notifier.clone();
        let pending = self.notify_pending.clone();
        let notify = move || {
            if !pending.swap(true, Ordering::AcqRel) {
                notifier(Notify::Workspace);
            }
        };
        self.updates.start(running, watch, state_dir, notify);
    }

    /// Look for a newer installed build now, without the wait of 10 s for the files to stay
    /// the same. The result comes as from the thread, through [`Workspace::poll_events`].
    pub fn check_installed_build(&self) {
        self.updates.check_now();
    }

    /// The notice of a newer installed build for the banner row of each terminal window
    /// (the hotkey window too); `None`: no row. It goes after a dismiss for the run
    /// ([`Workspace::dismiss_update_notice`]), and comes again when one more build is
    /// installed.
    pub fn update_notice(&self) -> Option<UpdateNotice> {
        self.updates.notice(self.keeps_programs())
    }

    /// A newer build is installed: `relaunch_to_update` starts it. Also true after a
    /// dismiss of its notice.
    pub fn update_waits(&self) -> bool {
        self.updates.waits()
    }

    /// "Dismiss" of the notice: it goes from every window for this run. With `never_again`
    /// (the check box "Do not show again for this version") the build is saved as declined in
    /// the state directory, and its notice never comes again; that of the next build does.
    /// Hide the row of each window after the call.
    pub fn dismiss_update_notice(&mut self, never_again: bool) {
        self.updates.dismiss(never_again);
    }

    /// The quit that comes is Relaunch to Update. After the normal shutdown
    /// ([`Workspace::save_on_quit`]) the frontend starts the installed build: on Linux an
    /// `execv` of the same program, in a Flatpak the portal `Spawn` with the latest version,
    /// on macOS a helper that opens the bundle when the app is gone. On Windows the installed
    /// build starts first and waits for the end of this process, so the frontend can stay when
    /// the start fails ([`Workspace::cancel_restart`]).
    pub fn restarting(&self) -> bool {
        self.restart.requested
    }

    /// The installed build did not start, and this process stays: the next quit is a normal
    /// one. The notice and the menu item stay too, so the user can try again. Only for a
    /// frontend that did not close anything yet.
    pub fn cancel_restart(&mut self) {
        self.restart.requested = false;
    }

    /// [`Workspace::save_on_quit`] for a frontend that stays when the save fails
    /// ([`Workspace::cancel_restart`]).
    pub fn save_for_restart(&self) -> std::io::Result<()> {
        self.save_to_or_stay(super::default_state_dir().as_deref())
    }

    /// This launch follows Relaunch to Update: [`Workspace::restore_on_launch`] restored the
    /// windows with their last frames, also with `[restore] enabled` off.
    pub fn restarted(&self) -> bool {
        self.restart.followed
    }

    /// The frontend shows (`true`) or hides the hotkey window. A restart saves it, so that
    /// the hotkey window shows again after the restart ([`Workspace::hotkey_was_shown`]).
    pub fn set_hotkey_window_shown(&mut self, shown: bool) {
        self.restart.hotkey_shown = shown;
    }

    /// The hotkey window of the restart waits, and was on the screen: after the restore,
    /// show it as the hotkey does (its toggle calls [`Workspace::open_hotkey_window`]).
    pub fn hotkey_was_shown(&self) -> bool {
        self.restart.hotkey_waiting.is_some() && self.restart.hotkey_was_shown
    }

    /// The hotkey window of the restart while it waits for the hotkey: the frontend does not
    /// have it, but events can name it (a bell, `ActivateWindow` from a notification). Show
    /// it as the hotkey does.
    pub fn waiting_hotkey_window(&self) -> Option<WindowId> {
        self.restart.hotkey_waiting
    }

    /// [`Workspace::open_hotkey_window`]: the hotkey window of a restart, now with its
    /// events for the frontend; `None` when there is none.
    pub(super) fn open_waiting_hotkey_window(&mut self) -> Option<WindowId> {
        let window = self.restart.hotkey_waiting.take()?;
        self.window(window)?;
        // As a new window: the key one until the frontend says otherwise.
        let before = self.keyboard_focus(&[window]);
        if let Some(w) = self.windows.iter_mut().find(|w| w.id == window) {
            w.focused = true;
        }
        self.sync_focus(&before, &[window]);
        self.push(WorkspaceEvent::WindowOpened(window));
        self.push(WorkspaceEvent::LayoutChanged(window));
        Some(window)
    }

    /// In `poll_events`: what the thread found.
    pub(super) fn take_installed_build(&mut self) {
        if self.updates.take_found() {
            self.push(WorkspaceEvent::UpdateInstalled);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};
    use std::time::{Duration, Instant};

    use crate::action::{Action, Platform};
    use crate::config::RestoredFrame;
    use crate::layout::PaneId;
    use crate::update::{InfoSource, Installed};
    use crate::workspace::{Unavailable, WindowFrame, Workspace, WorkspaceEvent};
    use crate::{Config, Notifier};

    fn replace(path: &Path, text: &str) {
        let new = path.with_extension("new");
        std::fs::write(&new, text).unwrap();
        std::fs::rename(&new, path).unwrap();
    }

    /// Polls until `event` comes, for 10 s at most.
    fn wait_for(ws: &mut Workspace, event: &WorkspaceEvent) -> bool {
        let deadline = Instant::now() + Duration::from_secs(10);
        while Instant::now() < deadline {
            if ws.poll_events().contains(event) {
                return true;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        false
    }

    /// The files of this test do not change.
    #[test]
    fn this_build_gives_no_notice() {
        let notifier: Notifier = std::sync::Arc::new(|_| {});
        let (mut ws, _) = Workspace::new(Config::default(), notifier);
        ws.watch_installed_build("1.2.3");
        ws.check_installed_build();
        std::thread::sleep(Duration::from_millis(300));
        assert!(!ws.poll_events().contains(&WorkspaceEvent::UpdateInstalled));
        assert_eq!(ws.update_notice(), None);
        assert!(!ws.update_waits());
    }

    #[test]
    fn a_newer_installed_build_gives_one_notice() {
        let dir = std::env::temp_dir().join(format!("pytty-relaunch-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let app = dir.join("pytty");
        std::fs::write(&app, "a").unwrap();
        let notifier: Notifier = std::sync::Arc::new(|_| {});
        let (mut ws, _) = Workspace::new(Config::default(), notifier);
        let watch = crate::update::Watch {
            files: vec![app.clone()],
            marker: None,
            info: InfoSource::File(dir.join("build-info")),
        };
        ws.watch_installed_build_with("1.2.3", watch, Some(dir.clone()));
        assert_eq!(ws.update_notice(), None);
        assert!(!ws.update_waits());

        replace(
            &dir.join("build-info"),
            "version = \"1.2.4\"\nbuild = \"1\"\n",
        );
        replace(&app, "b");
        ws.check_installed_build();
        assert!(wait_for(&mut ws, &WorkspaceEvent::UpdateInstalled));
        let notice = ws.update_notice().unwrap();
        assert_eq!(notice.version.as_deref(), Some("1.2.4"));
        // No daemon: the relaunch ends the programs.
        assert!(
            notice
                .text
                .ends_with("Relaunching ends programs in the panes.")
        );
        assert!(ws.update_waits());

        ws.dismiss_update_notice(false);
        assert_eq!(ws.update_notice(), None);
        assert!(ws.update_waits(), "the menu still offers the relaunch");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A workspace that watches the file `pytty` in `dir`, with a window, and with the
    /// notice of the installed build `version`. Keeps the original `pytty` open, as the
    /// running app holds its executable, so the file system cannot reuse its inode on a
    /// second replace.
    fn notice_of(dir: &Path, version: &str) -> (Workspace, PaneId, std::fs::File) {
        let app = dir.join("pytty");
        std::fs::write(&app, "a").unwrap();
        let running = std::fs::File::open(&app).unwrap();
        let mut ws = workspace(|_| {});
        let window = ws.open_window(None).unwrap();
        let watch = crate::update::Watch {
            files: vec![app],
            marker: None,
            info: InfoSource::File(dir.join("build-info")),
        };
        ws.watch_installed_build_with("1.2.3", watch, Some(dir.to_owned()));
        install(dir, version);
        ws.check_installed_build();
        assert!(wait_for(&mut ws, &WorkspaceEvent::UpdateInstalled));
        assert!(ws.update_notice().is_some());
        let pane = ws.focused_pane(window).unwrap();
        (ws, pane, running)
    }

    /// A package manager installs `version`: new files by a rename.
    fn install(dir: &Path, version: &str) {
        replace(
            &dir.join("build-info"),
            &format!("version = \"{version}\"\nbuild = \"1\"\n"),
        );
        replace(&dir.join("pytty"), version);
    }

    /// The installed build is not newer any more: the row and the menu item go.
    #[test]
    fn the_notice_goes_when_the_installed_build_is_not_newer() {
        let dir = temp("relaunch-older");
        let (mut ws, _, _running) = notice_of(&dir, "1.2.4");
        install(&dir, "1.2.3");
        ws.check_installed_build();
        assert!(wait_for(&mut ws, &WorkspaceEvent::UpdateInstalled));
        assert_eq!(ws.update_notice(), None);
        assert!(!ws.update_waits());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The files change again after the notice (plan, failure row 11): the relaunch does not
    /// start a build that is half installed. The notice goes until the files stay the same.
    #[test]
    fn the_relaunch_checks_the_files_again() {
        let dir = temp("relaunch-again");
        let (mut ws, pane, _running) = notice_of(&dir, "1.2.4");
        install(&dir, "1.2.5");
        ws.perform(Action::RelaunchToUpdate, pane).unwrap();
        let events = ws.poll_events();
        assert!(!events.contains(&WorkspaceEvent::Quit));
        assert!(events.contains(&WorkspaceEvent::UpdateInstalled));
        assert!(!ws.restarting());
        assert_eq!(ws.update_notice(), None);

        ws.check_installed_build();
        assert!(wait_for(&mut ws, &WorkspaceEvent::UpdateInstalled));
        let notice = ws.update_notice().unwrap();
        assert_eq!(notice.version.as_deref(), Some("1.2.5"));
        ws.perform(Action::RelaunchToUpdate, pane).unwrap();
        assert!(ws.poll_events().contains(&WorkspaceEvent::Quit));
        assert!(ws.restarting());
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("pytty-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn workspace(change: impl FnOnce(&mut Config)) -> Workspace {
        let mut config = Config::default();
        change(&mut config);
        let notifier: Notifier = std::sync::Arc::new(|_| {});
        Workspace::new(config, notifier).0
    }

    /// As the thread does when it finds a newer build.
    fn newer_build_waits(ws: &mut Workspace) {
        let installed = Installed::new("1.2.3", None, None);
        ws.updates.set_installed(installed);
        assert!(ws.update_waits());
    }

    #[test]
    fn relaunch_to_update_needs_a_newer_build_and_quits() {
        let mut ws = workspace(|_| {});
        let window = ws.open_window(None).unwrap();
        let pane = ws.focused_pane(window).unwrap();
        let info = ws.action_info(Action::RelaunchToUpdate, pane);
        assert_eq!(info.unavailable, Some(Unavailable::NoNewerBuild));
        assert!(!ws.perform(Action::RelaunchToUpdate, pane).unwrap());
        ws.poll_events();
        assert!(!ws.restarting());

        newer_build_waits(&mut ws);
        assert_eq!(
            ws.action_info(Action::RelaunchToUpdate, pane).unavailable,
            None
        );
        // An idle shell: nothing to ask.
        ws.perform(Action::RelaunchToUpdate, pane).unwrap();
        assert!(ws.poll_events().contains(&WorkspaceEvent::Quit));
        assert!(ws.restarting());
    }

    /// Windows starts the installed build before it closes anything. When this fails, or when
    /// the session cannot be saved, pytty goes on and the user can try again.
    #[test]
    fn a_relaunch_that_fails_leaves_the_windows_and_the_notice() {
        let dir = temp("relaunch-fails");
        let mut ws = workspace(|_| {});
        let window = ws.open_window(None).unwrap();
        let pane = ws.focused_pane(window).unwrap();
        newer_build_waits(&mut ws);
        ws.perform(Action::RelaunchToUpdate, pane).unwrap();
        assert!(ws.restarting());

        // A file where the state directory must be.
        let blocked = dir.join("blocked");
        std::fs::write(&blocked, "").unwrap();
        assert!(ws.save_to_or_stay(Some(&blocked)).is_err());
        assert!(ws.save_to_or_stay(None).is_err());
        ws.cancel_restart();
        assert!(!ws.restarting());
        assert!(ws.session(pane).is_some(), "the pane is there");
        assert!(ws.update_waits() && ws.update_notice().is_some());

        // The next quit is a normal one.
        let file = dir.join(super::super::restore::STATE_FILE);
        ws.save_to(Some(&dir)).unwrap();
        assert!(
            !std::fs::read_to_string(&file)
                .unwrap()
                .contains("restart = true")
        );
        // The second try saves the restart, and leaves no other file.
        ws.perform(Action::RelaunchToUpdate, pane).unwrap();
        ws.save_to_or_stay(Some(&dir)).unwrap();
        assert!(
            std::fs::read_to_string(&file)
                .unwrap()
                .contains("restart = true")
        );
        assert!(!dir.join("session.check").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_relaunch_question_names_what_ends() {
        let prompt = super::super::format_close_prompt(
            Platform::Linux,
            Action::RelaunchToUpdate,
            &["vim".into()],
            1,
            false,
        );
        assert_eq!(prompt.heading, "Relaunch to Update?");
        assert_eq!(
            prompt.body,
            "1 program is still running: vim. The relaunch will end it."
        );
        assert_eq!(prompt.confirm, "Relaunch");
    }

    /// The restart restores also with `[restore] enabled` off, with the last frames of the
    /// windows also with `window_frame = "default"`, and only one time.
    #[test]
    fn a_restart_comes_back_once_without_session_restore() {
        let dir = temp("restart");
        let off = |config: &mut Config| {
            config.restore.enabled = false;
            config.restore.window_frame = RestoredFrame::DefaultSize;
        };
        let mut ws = workspace(off);
        let window = ws.open_window(None).unwrap();
        let frame = WindowFrame {
            x: 40.0,
            y: 30.0,
            width: 700.0,
            height: 500.0,
        };
        ws.set_window_frame(window, frame);
        newer_build_waits(&mut ws);
        ws.perform(Action::RelaunchToUpdate, ws.focused_pane(window).unwrap())
            .unwrap();
        ws.save_to(Some(&dir)).unwrap();
        let text = std::fs::read_to_string(dir.join(super::super::restore::STATE_FILE));
        assert!(text.unwrap().contains("restart = true"));
        drop(ws);

        let mut ws = workspace(off);
        let windows = ws.restore_from(Some(&dir)).unwrap();
        assert!(ws.restarted());
        assert_eq!(windows.len(), 1);
        assert_eq!(ws.window_frame(windows[0]), Some(frame));
        assert!(!dir.join(super::super::restore::STATE_FILE).exists());
        // A quit after it saves nothing: session restore is off.
        ws.save_to(Some(&dir)).unwrap();
        drop(ws);
        let mut ws = workspace(off);
        assert!(ws.restore_from(Some(&dir)).unwrap().is_empty());
        assert!(!ws.restarted());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Without a daemon the restart keeps the hotkey window with new shells: it waits for the
    /// hotkey and was on the screen.
    #[test]
    fn the_hotkey_window_waits_for_the_hotkey() {
        let dir = temp("restart-hotkey");
        let hotkey = |config: &mut Config| config.hotkey.shortcut = "ctrl+`".into();
        let mut ws = workspace(hotkey);
        let window = ws.open_window(None).unwrap();
        let quick = ws.open_hotkey_window().unwrap();
        ws.set_hotkey_window_shown(true);
        newer_build_waits(&mut ws);
        ws.perform(Action::RelaunchToUpdate, ws.focused_pane(window).unwrap())
            .unwrap();
        ws.save_to(Some(&dir)).unwrap();
        let text = std::fs::read_to_string(dir.join(super::super::restore::STATE_FILE));
        assert!(text.unwrap().contains("[hotkey]\nshown = true"));
        drop(ws);

        let mut ws = workspace(hotkey);
        let windows = ws.restore_from(Some(&dir)).unwrap();
        let events = ws.poll_events();
        assert_eq!(windows.len(), 1, "the hotkey window is not one of them");
        let opened: Vec<_> = (events.iter())
            .filter_map(|event| match event {
                WorkspaceEvent::WindowOpened(id) => Some(*id),
                _ => None,
            })
            .collect();
        assert_eq!(opened, windows);
        assert!(ws.hotkey_was_shown());
        let before = ws.waiting_hotkey_window();
        let waiting = ws.open_hotkey_window().unwrap();
        assert_eq!(before, Some(waiting));
        assert_eq!(ws.waiting_hotkey_window(), None);
        assert!(!windows.contains(&waiting) && waiting != quick);
        assert!(
            ws.poll_events()
                .contains(&WorkspaceEvent::WindowOpened(waiting))
        );
        assert!(!ws.hotkey_was_shown());
        // The next press makes a new one as before.
        assert_ne!(ws.open_hotkey_window().unwrap(), waiting);

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// With an empty `hotkey.shortcut` the hotkey window waits too: the toggle command of a
    /// desktop shortcut (Sway `bindsym`), the desktop action, the scripting request and the
    /// action `toggle_hotkey_window` show it.
    #[test]
    fn the_hotkey_window_waits_also_without_a_shortcut() {
        let dir = temp("restart-hotkey-no-shortcut");
        let mut ws = workspace(|_| {});
        let window = ws.open_window(None).unwrap();
        ws.open_hotkey_window().unwrap();
        newer_build_waits(&mut ws);
        ws.perform(Action::RelaunchToUpdate, ws.focused_pane(window).unwrap())
            .unwrap();
        ws.save_to(Some(&dir)).unwrap();
        drop(ws);

        let mut ws = workspace(|_| {});
        let windows = ws.restore_from(Some(&dir)).unwrap();
        assert_eq!(windows.len(), 1);
        let waiting = ws.waiting_hotkey_window();
        assert!(waiting.is_some(), "the hotkey window waits");
        assert_eq!(ws.windows.len(), 2);
        assert_eq!(ws.open_hotkey_window().ok(), waiting);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The hotkey was pressed before the restore: the frontend has that hotkey window, so the
    /// restore does not make a second one that nothing can show.
    #[test]
    fn a_hotkey_window_of_before_the_restore_stays_the_hotkey_window() {
        let dir = temp("restart-hotkey-first");
        let hotkey = |config: &mut Config| config.hotkey.shortcut = "ctrl+`".into();
        let mut ws = workspace(hotkey);
        let window = ws.open_window(None).unwrap();
        ws.open_hotkey_window().unwrap();
        newer_build_waits(&mut ws);
        ws.perform(Action::RelaunchToUpdate, ws.focused_pane(window).unwrap())
            .unwrap();
        ws.save_to(Some(&dir)).unwrap();
        drop(ws);

        let mut ws = workspace(hotkey);
        let first = ws.open_hotkey_window().unwrap();
        let windows = ws.restore_from(Some(&dir)).unwrap();
        assert_eq!(windows.len(), 1);
        assert_eq!(ws.hotkey_window, Some(first));
        assert_eq!(ws.waiting_hotkey_window(), None);
        assert_eq!(ws.windows.len(), 2, "no window waits");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
