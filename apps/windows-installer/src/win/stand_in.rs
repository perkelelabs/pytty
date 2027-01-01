//! Tests: a program that stands in for pytty or for a shell. It is a copy of this test program.

use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::thread;
use std::time::Duration;

/// Runs until it is dropped, 120 s at most.
pub struct StandIn(Child);

impl StandIn {
    pub fn copy_to(exe: &Path) {
        std::fs::copy(std::env::current_exe().unwrap(), exe).unwrap();
    }

    /// Starts `exe`, a copy of this program, with the working directory `cwd`.
    pub fn start(exe: &Path, cwd: &Path) -> Self {
        let child = Command::new(exe)
            .args(["--ignored", "--exact", "win::stand_in::keeps_running"])
            .current_dir(cwd)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        Self(child)
    }

    pub fn pid(&self) -> u32 {
        self.0.id()
    }

    pub fn runs(&mut self) -> bool {
        self.0.try_wait().unwrap().is_none()
    }
}

impl Drop for StandIn {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[test]
#[ignore = "the program that StandIn starts"]
fn keeps_running() {
    thread::sleep(Duration::from_secs(120));
}
