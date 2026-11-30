//! What the paths in a terminal are: file, folder or missing. Hovering asks for the path
//! under the pointer on each motion, so the answers are kept for a moment.

use std::collections::HashMap;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use kukka_pty::PathKind;
use parking_lot::Mutex;

const LIFETIME: Duration = Duration::from_secs(1);

#[derive(Debug)]
pub(crate) struct PathKinds {
    look: fn(&Path) -> io::Result<PathKind>,
    /// When each path was looked at and what it is (`None`: no answer).
    answers: Mutex<HashMap<PathBuf, (Instant, Option<PathKind>)>>,
}

impl Default for PathKinds {
    fn default() -> Self {
        Self::with_lookup(kukka_pty::path_kind)
    }
}

impl PathKinds {
    pub(crate) fn with_lookup(look: fn(&Path) -> io::Result<PathKind>) -> Self {
        Self {
            look,
            answers: Mutex::default(),
        }
    }

    /// What is at the absolute `path`; `None` when nobody could tell in time.
    pub(crate) fn kind(&self, path: &Path) -> Option<PathKind> {
        self.kind_at(path, Instant::now())
    }

    fn kind_at(&self, path: &Path, now: Instant) -> Option<PathKind> {
        let fresh = |asked: Instant| now.saturating_duration_since(asked) < LIFETIME;
        if let Some(&(asked, kind)) = self.answers.lock().get(path)
            && fresh(asked)
        {
            return kind;
        }
        let kind = (self.look)(path)
            .inspect_err(|err| log::debug!("looking at {}: {err}", path.display()))
            .ok();
        let mut answers = self.answers.lock();
        answers.retain(|_, &mut (asked, _)| fresh(asked));
        answers.insert(path.to_owned(), (now, kind));
        kind
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use super::*;

    thread_local! {
        static LOOKS: Cell<u32> = const { Cell::new(0) };
    }

    fn looks() -> u32 {
        LOOKS.get()
    }

    #[test]
    fn an_answer_is_kept_for_a_second() {
        let kinds = PathKinds::with_lookup(|path| {
            LOOKS.set(LOOKS.get() + 1);
            match path.to_str() {
                Some("/slow") => Err(io::ErrorKind::TimedOut.into()),
                Some("/folder") => Ok(PathKind::Folder),
                _ => Ok(PathKind::File),
            }
        });
        let start = Instant::now();
        let kind =
            |path: &str, ms| kinds.kind_at(Path::new(path), start + Duration::from_millis(ms));

        assert_eq!(kind("/folder", 0), Some(PathKind::Folder));
        assert_eq!(kind("/folder", 999), Some(PathKind::Folder));
        assert_eq!(looks(), 1);
        assert_eq!(kind("/folder", 1000), Some(PathKind::Folder));
        assert_eq!(looks(), 2, "asked again after a second");

        // No answer is kept too: the pointer must not wait for each motion.
        assert_eq!(kind("/slow", 1000), None);
        assert_eq!(kind("/slow", 1500), None);
        assert_eq!(looks(), 3);

        assert_eq!(kind("/file", 2100), Some(PathKind::File));
        assert_eq!(kinds.answers.lock().len(), 1, "old answers are dropped");
    }
}
