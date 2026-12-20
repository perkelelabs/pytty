//! Predictive local echo state machine (Phase 3).
//!
//! When round-trip latency to a `pyttyd` session exceeds `threshold_ms`, printable
//! keystrokes and backspaces are buffered locally so the frontend can display them
//! immediately at the cursor as a preedit overlay. Predictions are strictly disabled
//! when PTY `ECHO` is off (password prompts), on the alternate screen (full-screen
//! TUIs), or when RTT is below the configured threshold.

use std::collections::VecDeque;
use std::time::Instant;

#[derive(Clone, Debug, PartialEq, Eq)]
struct PendingEdit {
    seq: u64,
    kind: EditKind,
    sent_at: Instant,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum EditKind {
    Char(char),
    Backspace,
}

/// Pure, hardware-free predictive echo tracker for one terminal session.
#[derive(Debug)]
pub struct PredictiveEcho {
    threshold_ms: u32,
    rtt_ms: Option<f64>,
    echo_enabled: bool,
    alt_screen: bool,
    pending: VecDeque<PendingEdit>,
    /// Start times of sequenced inputs awaiting acknowledgement (for RTT estimation).
    in_flight: VecDeque<(u64, Instant)>,
}

impl Default for PredictiveEcho {
    fn default() -> Self {
        Self::new(50)
    }
}

impl PredictiveEcho {
    pub fn new(threshold_ms: u32) -> Self {
        Self {
            threshold_ms,
            rtt_ms: None,
            echo_enabled: true,
            alt_screen: false,
            pending: VecDeque::new(),
            in_flight: VecDeque::new(),
        }
    }

    pub fn set_threshold_ms(&mut self, threshold_ms: u32) {
        self.threshold_ms = threshold_ms;
    }

    pub fn threshold_ms(&self) -> u32 {
        self.threshold_ms
    }

    pub fn rtt_ms(&self) -> Option<u32> {
        self.rtt_ms.map(|v| v.round() as u32)
    }

    pub fn set_rtt_ms(&mut self, rtt_ms: u32) {
        self.rtt_ms = Some(f64::from(rtt_ms));
    }

    pub fn set_echo_enabled(&mut self, echo_enabled: bool) {
        self.echo_enabled = echo_enabled;
        if !echo_enabled {
            self.pending.clear();
        }
    }

    pub fn set_alt_screen(&mut self, alt_screen: bool) {
        self.alt_screen = alt_screen;
        if alt_screen {
            self.pending.clear();
        }
    }

    pub fn is_active(&self) -> bool {
        self.echo_enabled
            && !self.alt_screen
            && self
                .rtt_ms
                .is_some_and(|r| r >= f64::from(self.threshold_ms))
    }

    /// Record outgoing user input bytes tagged with `seq`.
    pub fn on_input(&mut self, seq: u64, bytes: &[u8], now: Instant) {
        if seq == 0 {
            return;
        }
        self.in_flight.push_back((seq, now));
        if self.in_flight.len() > 256 {
            self.in_flight.pop_front();
        }
        if !self.is_active() {
            return;
        }
        // Control sequences (ESC...), Enter, Ctrl-C, etc. clear local predictions so
        // cursor jumps or password prompts never leave stale text on screen.
        if bytes.contains(&0x1b)
            || bytes.contains(&b'\r')
            || bytes.contains(&b'\n')
            || bytes.contains(&0x03)
            || bytes.contains(&0x04)
            || bytes.contains(&b'\t')
        {
            self.pending.clear();
            return;
        }
        let Ok(text) = std::str::from_utf8(bytes) else {
            return;
        };
        for ch in text.chars() {
            match ch {
                '\x7f' | '\x08' => {
                    if matches!(self.pending.back().map(|e| e.kind), Some(EditKind::Char(_))) {
                        self.pending.pop_back();
                    } else {
                        self.pending.push_back(PendingEdit {
                            seq,
                            kind: EditKind::Backspace,
                            sent_at: now,
                        });
                    }
                }
                c if !c.is_control() => {
                    self.pending.push_back(PendingEdit {
                        seq,
                        kind: EditKind::Char(c),
                        sent_at: now,
                    });
                }
                _ => {
                    self.pending.clear();
                    return;
                }
            }
        }
    }

    /// Update RTT and drop predicted edits acknowledged by `Output` or `EchoAck`.
    pub fn on_ack(&mut self, input_ack: u64, echo_enabled: bool, now: Instant) {
        self.set_echo_enabled(echo_enabled);
        let mut measured = None;
        while let Some(&(seq, sent_at)) = self.in_flight.front() {
            if seq <= input_ack {
                self.in_flight.pop_front();
                measured = Some(now.saturating_duration_since(sent_at).as_secs_f64() * 1000.0);
            } else {
                break;
            }
        }
        if let Some(sample) = measured {
            self.rtt_ms = Some(match self.rtt_ms {
                Some(prev) => prev * 0.75 + sample * 0.25,
                None => sample,
            });
        }
        while let Some(front) = self.pending.front() {
            if front.seq <= input_ack {
                self.pending.pop_front();
            } else {
                break;
            }
        }
        if !self.is_active() {
            self.pending.clear();
        }
    }

    /// Return the predicted text to show at the cursor, if any.
    pub fn overlay_text(&self) -> Option<String> {
        if !self.is_active() || self.pending.is_empty() {
            return None;
        }
        let mut out = String::new();
        for edit in &self.pending {
            if let EditKind::Char(c) = edit.kind {
                out.push(c);
            }
        }
        (!out.is_empty()).then_some(out)
    }

    /// Clear all pending predictions (for example on disconnect or resync).
    pub fn clear(&mut self) {
        self.pending.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn disabled_below_latency_threshold() {
        let mut pe = PredictiveEcho::new(50);
        let t0 = Instant::now();
        pe.set_rtt_ms(10);
        pe.on_input(1, b"hello", t0);
        assert_eq!(pe.overlay_text(), None);
    }

    #[test]
    fn disabled_when_echo_is_off_or_alt_screen() {
        let mut pe = PredictiveEcho::new(50);
        let t0 = Instant::now();
        pe.set_rtt_ms(150);

        pe.set_echo_enabled(false);
        pe.on_input(1, b"secret", t0);
        assert_eq!(pe.overlay_text(), None);

        pe.set_echo_enabled(true);
        pe.set_alt_screen(true);
        pe.on_input(2, b"vim", t0);
        assert_eq!(pe.overlay_text(), None);
    }

    #[test]
    fn predicts_immediately_at_150ms_and_clears_on_ack() {
        let mut pe = PredictiveEcho::new(50);
        let t0 = Instant::now();
        pe.set_rtt_ms(150);

        pe.on_input(1, b"hi", t0);
        assert_eq!(pe.overlay_text().as_deref(), Some("hi"));

        pe.on_input(2, b"!", t0 + Duration::from_millis(10));
        assert_eq!(pe.overlay_text().as_deref(), Some("hi!"));

        pe.on_input(3, b"\x7f", t0 + Duration::from_millis(20));
        assert_eq!(pe.overlay_text().as_deref(), Some("hi"));

        pe.on_ack(1, true, t0 + Duration::from_millis(150));
        assert_eq!(pe.overlay_text(), None);

        pe.on_input(4, b"ok\r", t0 + Duration::from_millis(160));
        assert_eq!(pe.overlay_text(), None);
    }
}
