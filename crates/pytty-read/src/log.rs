//! The part of a log that the page has: first its end, then what is new, and older parts when the
//! user scrolls up. A log can have hundreds of megabytes.

use std::io;

use pytty_pty::tyttyy::AgentLog;
use serde_json::Value;

use crate::items::{Items, agy, claude, codex};
use crate::{Agent, Source};

/// The first look at the end. Most of a log is not for people, so it can take several.
/// A slow network brings the newest messages soon only when it is small.
const STEP: u64 = if cfg!(test) { 64 << 10 } else { 128 << 10 };
/// The most that one look reads: one line can have a picture of some megabytes.
const MOST: u64 = if cfg!(test) { 1 << 20 } else { 24 << 20 };
/// Enough to fill a screen, with room to scroll.
const ENOUGH: usize = 60;
/// What is compared to see that a file was only added to.
const OVERLAP: usize = 64;

#[derive(Debug)]
pub struct News {
    pub items: Items,
    /// Everything that the page had goes.
    pub fresh: bool,
    pub older: Option<Older>,
}

/// The part of a file before `end`, which is the start of a line.
#[derive(Clone, Debug, PartialEq)]
pub struct Older {
    file: String,
    end: u64,
}

impl Older {
    /// The items before `end`, and what is before them.
    pub fn read(&self, source: &dyn Source, agent: Agent) -> io::Result<(Items, Option<Self>)> {
        let (items, start) = last_items(source, agent, &self.file, self.end)?;
        let before = (start > 0).then(|| Self {
            file: self.file.clone(),
            end: start,
        });
        Ok((items, before))
    }
}

fn parse(agent: Agent, lines: &[u8]) -> Items {
    let mut items = Vec::new();
    for line in lines.split(|b| *b == b'\n') {
        if let Ok(entry) = serde_json::from_slice::<Value>(line) {
            match agent {
                Agent::Claude => claude::entry(&entry, &mut items),
                Agent::Codex => codex::entry(&entry, &mut items),
                Agent::Antigravity => agy::entry(&entry, &mut items),
            }
        }
    }
    items
}

fn read(source: &dyn Source, file: &str, from: u64, to: u64) -> io::Result<Vec<u8>> {
    let data = source.read(file, from, to - from)?;
    if data.len() as u64 != to - from {
        return Err(io::Error::new(
            io::ErrorKind::UnexpectedEof,
            "the log is shorter now",
        ));
    }
    Ok(data)
}

/// The last items of the whole lines before `end`, and where the first of these lines starts.
fn last_items(source: &dyn Source, agent: Agent, file: &str, end: u64) -> io::Result<(Items, u64)> {
    last_items_with_tail(source, agent, file, end, None)
}

/// Like [`last_items`], optionally reusing an already-read chunk ending at `end`.
fn last_items_with_tail(
    source: &dyn Source,
    agent: Agent,
    file: &str,
    end: u64,
    mut prefetched: Option<(u64, Vec<u8>)>,
) -> io::Result<(Items, u64)> {
    let mut items = Vec::new();
    // What is read and not used yet: the end of a line whose start is before it.
    let mut rest: Vec<u8> = Vec::new();
    let mut start = end;
    let mut step = STEP;
    loop {
        if start == 0 {
            return Ok((items, 0));
        }
        let (from, mut data) = match prefetched.take() {
            Some((p_from, p_data)) if p_from <= start && p_from + p_data.len() as u64 == start => {
                (p_from, p_data)
            }
            _ => {
                let from = start.saturating_sub(step);
                let data = read(source, file, from, start)?;
                (from, data)
            }
        };
        data.append(&mut rest);
        start = from;
        let first = match from {
            0 => Some(0),
            _ => data.iter().position(|b| *b == b'\n').map(|at| at + 1),
        };
        if let Some(first) = first {
            let mut older = parse(agent, &data[first..]);
            older.append(&mut items);
            items = older;
            data.truncate(first);
        }
        rest = data;
        if start == 0 || items.len() >= ENOUGH || end - start >= MOST {
            // A line that is longer than that is skipped, else nobody gets past it.
            let skips = rest.len() as u64 > MOST / 2;
            let used = if skips {
                start
            } else {
                start + rest.len() as u64
            };
            return Ok((items, used));
        }
        step = (step * 2).min(MOST / 4);
    }
}

pub struct Log {
    agent: Agent,
    file: String,
    /// Up to here it is read.
    at: u64,
    /// The bytes before `at`.
    last: Vec<u8>,
    /// The start of a line that is not complete yet.
    rest: Vec<u8>,
}

impl Log {
    pub fn new(agent: Agent) -> Self {
        Self {
            agent,
            file: String::new(),
            at: 0,
            last: Vec::new(),
            rest: Vec::new(),
        }
    }

    /// `now` has more than what [`Self::news`] read: it takes a long part in steps, so a
    /// connection that breaks loses only the last one.
    pub fn is_behind(&self, now: &AgentLog) -> bool {
        now.file == self.file && self.at < now.size
    }

    /// What `now` has that the last call had not, or the next step of it ([`Self::is_behind`]).
    pub fn news(&mut self, source: &dyn Source, now: &AgentLog) -> io::Result<Option<News>> {
        if now.file != self.file || now.size < self.at {
            return self.fresh(source, now).map(Some);
        }
        if now.size == self.at {
            return Ok(None);
        }
        let overlap = self.last.len() as u64;
        let to = now.size.min(self.at + STEP);
        let mut data = read(source, &self.file, self.at - overlap, to)?;
        if !data.starts_with(&self.last) {
            // It was written again, and is longer than before.
            return self.fresh(source, now).map(Some);
        }
        data.drain(..self.last.len());
        self.took(&data, to);
        self.rest.extend(data);
        let items = match self.rest.iter().rposition(|b| *b == b'\n') {
            Some(at) => {
                let whole = at + 1;
                let items = parse(self.agent, &self.rest[..whole]);
                self.rest.drain(..whole);
                items
            }
            None => Vec::new(),
        };
        if self.rest.capacity() > 256 * 1024 && self.rest.len() < 64 * 1024 {
            self.rest.shrink_to(256 * 1024);
        }
        Ok((!items.is_empty()).then_some(News {
            items,
            fresh: false,
            older: None,
        }))
    }

    fn took(&mut self, data: &[u8], to: u64) {
        self.last
            .extend(&data[data.len().saturating_sub(OVERLAP)..]);
        self.last.drain(..self.last.len().saturating_sub(OVERLAP));
        self.at = to;
    }

    fn fresh(&mut self, source: &dyn Source, now: &AgentLog) -> io::Result<News> {
        *self = Self::new(self.agent);
        // The last line can be incomplete. Keep the final overlap bytes and the complete
        // prefix of the chunk that holds the last newline to avoid re-reading them.
        let mut end = now.size;
        let mut rest = Vec::new();
        let mut last_overlap = Vec::new();
        let mut prefetched = None;
        let mut step = STEP;
        while end > 0 {
            let from = end.saturating_sub(step);
            step = (step * 2).min(MOST / 4);
            let mut data = read(source, &now.file, from, end)?;
            if end == now.size {
                let keep = data.len().saturating_sub(OVERLAP);
                last_overlap = data[keep..].to_vec();
            }
            let line = data
                .iter()
                .rposition(|b| *b == b'\n')
                .map_or(0, |at| at + 1);
            let mut tail = data.split_off(line);
            tail.append(&mut rest);
            rest = tail;
            end = from + line as u64;
            if line > 0 || rest.len() as u64 > MOST {
                if line > 0 && !data.is_empty() {
                    prefetched = Some((from, data));
                }
                break;
            }
        }
        let (items, start) = last_items_with_tail(source, self.agent, &now.file, end, prefetched)?;
        self.last = last_overlap;
        self.at = now.size;
        self.rest = rest;
        self.file.clone_from(&now.file);
        let older = (start > 0).then(|| Older {
            file: now.file.clone(),
            end: start,
        });
        Ok(News {
            items,
            fresh: true,
            older,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;
    use std::time::Duration;

    struct Memory(Mutex<Vec<u8>>);

    impl Memory {
        fn new(text: &str) -> Self {
            Self(Mutex::new(text.as_bytes().to_vec()))
        }

        fn set(&self, text: &str) {
            *self.0.lock().unwrap() = text.as_bytes().to_vec();
        }

        fn now(&self, file: &str) -> AgentLog {
            AgentLog {
                file: file.to_owned(),
                size: self.0.lock().unwrap().len() as u64,
                ..AgentLog::default()
            }
        }
    }

    impl Source for Memory {
        fn log(&self, _: &str, _: &AgentLog, _: Duration) -> io::Result<AgentLog> {
            Ok(self.now("a"))
        }

        fn read(&self, _: &str, from: u64, len: u64) -> io::Result<Vec<u8>> {
            let data = self.0.lock().unwrap();
            let from = data.len().min(from as usize);
            let to = data.len().min(from + len as usize);
            Ok(data[from..to].to_vec())
        }
    }

    fn line(text: &str) -> String {
        format!("{{\"type\":\"user\",\"message\":{{\"content\":\"{text}\"}}}}\n")
    }

    fn texts(items: &Items) -> Vec<&str> {
        items.iter().map(|i| i["text"].as_str().unwrap()).collect()
    }

    #[test]
    fn it_follows_a_file_that_grows_shrinks_and_changes() {
        let memory = Memory::new("");
        let mut log = Log::new(Agent::Claude);
        let mut news = |file: &str| {
            let news = log.news(&memory, &memory.now(file)).unwrap();
            news.map(|news| (texts(&news.items).join(" "), news.fresh))
        };
        let is = |text: &str, fresh| Some((text.to_owned(), fresh));
        assert_eq!(news("a"), is("", true));
        assert_eq!(news("a"), None);
        let text = line("one") + &line("tv\u{e5}");
        // In the middle of the last character.
        let cut = text.len() - 5;
        memory.0.lock().unwrap().extend(&text.as_bytes()[..cut]);
        assert_eq!(news("a"), is("one", false));
        memory.set(&text);
        assert_eq!(news("a"), is("tv\u{e5}", false));
        memory.set(&(text.clone() + "\n{broken\n" + &line("three")));
        assert_eq!(news("a"), is("three", false));
        memory.set(&line("short"));
        assert_eq!(news("a"), is("short", true));
        memory.set(&(line("other") + &line("and longer than it was")));
        assert_eq!(news("a"), is("other and longer than it was", true));
        assert_eq!(news("b"), is("other and longer than it was", true));
    }

    #[test]
    fn the_end_comes_first_and_the_rest_when_it_is_asked_for() {
        // Lines that nobody sees, and one with a picture that is larger than a step.
        let noise = format!(
            "{{\"type\":\"api-request\",\"x\":\"{}\"}}\n",
            "x".repeat(900)
        );
        let picture = format!("{{\"type\":\"x\",\"x\":\"{}\"}}\n", "x".repeat(300 << 10));
        let mut text = String::new();
        for i in 0..400 {
            text += &line(&format!("m{i}"));
            text += &noise;
            if i == 200 {
                text += &picture;
            }
        }
        text += "{\"type\":\"user\",\"mess";
        let memory = Memory::new(&text);
        let mut log = Log::new(Agent::Claude);
        let first = log.news(&memory, &memory.now("a")).unwrap().unwrap();
        assert_eq!(texts(&first.items).last(), Some(&"m399"));
        assert!(first.items.len() >= ENOUGH && first.items.len() < 300);
        let mut all = first.items;
        let mut older = first.older;
        let mut looks = 0;
        while let Some(part) = older {
            let (mut items, before) = part.read(&memory, Agent::Claude).unwrap();
            items.append(&mut all);
            all = items;
            older = before;
            looks += 1;
        }
        let wanted: Vec<String> = (0..400).map(|i| format!("m{i}")).collect();
        assert_eq!(texts(&all), wanted);
        assert!(looks > 2);
        let end = "age\":{\"content\":\"last\"}}\n";
        memory.set(&(text + end));
        let news = log.news(&memory, &memory.now("a")).unwrap().unwrap();
        assert_eq!((texts(&news.items), news.fresh), (vec!["last"], false));
    }

    #[test]
    fn a_line_that_is_too_long_does_not_stop_the_way_up() {
        let huge = format!("{{\"x\":\"{}\"}}\n", "x".repeat(MOST as usize * 2));
        let memory = Memory::new(&(line("before") + &huge + &line("after")));
        let mut log = Log::new(Agent::Claude);
        let first = log.news(&memory, &memory.now("a")).unwrap().unwrap();
        assert_eq!(texts(&first.items), ["after"]);
        let mut older = first.older;
        let mut found = Vec::new();
        for _ in 0..8 {
            let Some(part) = older else { break };
            let (items, before) = part.read(&memory, Agent::Claude).unwrap();
            found.extend(items);
            older = before;
        }
        assert_eq!(texts(&found), ["before"]);
        assert_eq!(older, None);
    }

    #[test]
    fn fresh_reads_small_log_in_one_call() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        struct Counting {
            inner: Memory,
            reads: AtomicUsize,
        }

        impl Source for Counting {
            fn log(&self, _: &str, _: &AgentLog, _: Duration) -> io::Result<AgentLog> {
                Ok(self.inner.now("a"))
            }

            fn read(&self, file: &str, from: u64, len: u64) -> io::Result<Vec<u8>> {
                self.reads.fetch_add(1, Ordering::Relaxed);
                self.inner.read(file, from, len)
            }
        }

        let initial = line("one") + &line("two") + "{\"type\":\"user\",\"mess";
        let source = Counting {
            inner: Memory::new(&initial),
            reads: AtomicUsize::new(0),
        };
        let mut log = Log::new(Agent::Claude);
        let first = log.news(&source, &source.inner.now("a")).unwrap().unwrap();
        assert_eq!(source.reads.load(Ordering::Relaxed), 1);
        assert!(first.fresh);
        assert_eq!(texts(&first.items), ["one", "two"]);
        assert_eq!(first.older, None);

        // Appending completes the partial trailing line and reuses the saved overlap bytes.
        source
            .inner
            .set(&(initial.clone() + "age\":{\"content\":\"three\"}}\n"));
        let next = log.news(&source, &source.inner.now("a")).unwrap().unwrap();
        assert_eq!((texts(&next.items), next.fresh), (vec!["three"], false));

        // Overwriting with longer content triggers a fresh reload via overlap mismatch.
        source
            .inner
            .set(&(line("replaced") + &line("longer replacement content")));
        let replaced = log.news(&source, &source.inner.now("a")).unwrap().unwrap();
        assert!(replaced.fresh);
        assert_eq!(
            texts(&replaced.items),
            ["replaced", "longer replacement content"]
        );
    }

    #[test]
    fn news_shrinks_oversized_rest_buffer_after_draining() {
        let mut log = Log::new(Agent::Claude);
        let initial = line("seed");
        let memory = Memory::new(&initial);
        let _ = log.news(&memory, &memory.now("a")).unwrap();
        // Simulate a previously large partial line buffer.
        log.rest = Vec::with_capacity(512 * 1024);
        assert!(log.rest.capacity() > 256 * 1024);
        memory.set(&(initial + &line("next")));
        let news = log.news(&memory, &memory.now("a")).unwrap().unwrap();
        assert_eq!(texts(&news.items), ["next"]);
        assert!(log.rest.capacity() <= 256 * 1024);
    }
}
