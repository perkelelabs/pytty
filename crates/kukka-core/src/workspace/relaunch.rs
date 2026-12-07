//! "Relaunch to Update": the notice of a newer installed build ([`crate::update`]).

use std::path::PathBuf;
use std::sync::atomic::Ordering;

use super::{Notify, Workspace, WorkspaceEvent};
use crate::update::{UpdateNotice, Watch};

impl Workspace {
    /// Look for a newer installed build of kukka, one time each minute, on a thread of its
    /// own. `running` is the version of this build (`kukka_version::VERSION`). Call it at
    /// start, after [`Workspace::enable_process_daemon`]: a new daemon file is a sign too.
    /// Does nothing on Windows, where setup does not replace a running kukka. A newer build
    /// gives [`WorkspaceEvent::UpdateInstalled`].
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

    /// In `poll_events`: what the thread found.
    pub(super) fn take_installed_build(&mut self) {
        if self.updates.take_found() {
            self.push(WorkspaceEvent::UpdateInstalled);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::time::{Duration, Instant};

    use crate::update::InfoSource;
    use crate::workspace::{Workspace, WorkspaceEvent};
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

    /// On Windows setup does not replace a running kukka, so there is no watch. Elsewhere the
    /// files of this test do not change.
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
        let dir = std::env::temp_dir().join(format!("kukka-relaunch-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let app = dir.join("kukka");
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
                .ends_with("The restart ends the programs in the panes.")
        );
        assert!(ws.update_waits());

        ws.dismiss_update_notice(false);
        assert_eq!(ws.update_notice(), None);
        assert!(ws.update_waits(), "the menu still offers the relaunch");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
