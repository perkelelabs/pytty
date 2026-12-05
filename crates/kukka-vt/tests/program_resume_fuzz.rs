//! Random bytes and changed copies of valid OSC 7577 reports: the parser never panics, and
//! no report has an effect (accepted or rejected) without a valid mac.

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use kukka_vt::{Verdict, check_report};
use sha2::{Digest, Sha256};

const TOKEN: &str = "fuzz-token-0123456789abcdef";
const NOW: i64 = 1_795_543_200;
const ROUNDS: usize = 20_000;

/// xorshift64: the same bytes on every run, so a failure can be repeated.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }

    fn byte(&mut self) -> u8 {
        // Mostly the bytes of the syntax, so changes reach the deeper checks.
        const SYNTAX: &[u8] = b"pidtimeargvcwdclearneedmac=:,+/0123456789abcdefABZ_.-";
        if self.below(4) == 0 {
            self.next() as u8
        } else {
            SYNTAX[self.below(SYNTAX.len())]
        }
    }
}

fn mac_of(signed: &[u8]) -> String {
    let mut hash = Sha256::new();
    hash.update(signed);
    hash.update(b":");
    hash.update(TOKEN.as_bytes());
    hash.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

fn sign(signed: &[u8]) -> Vec<u8> {
    let mut body = signed.to_vec();
    body.extend_from_slice(b":mac=");
    body.extend_from_slice(mac_of(signed).as_bytes());
    body
}

/// The mac at the end of `body` is the hash of the rest with the token.
fn has_valid_mac(body: &[u8]) -> bool {
    let Some(colon) = body.iter().rposition(|&b| b == b':') else {
        return false;
    };
    body[colon + 1..].strip_prefix(b"mac=") == Some(mac_of(&body[..colon]).as_bytes())
}

fn valid_reports() -> Vec<Vec<u8>> {
    let b64 = |text: &str| STANDARD.encode(text);
    [
        format!("pid=74877:time={NOW}:argv={},{}", b64("nvim"), b64("-S")),
        format!("pid=1:time={NOW}:clear=1"),
        format!(
            "cwd={}:argv={},,{}:time={NOW}:pid=42:need=argv",
            b64("/tmp"),
            b64("/usr/bin/vim"),
            b64("a b")
        ),
    ]
    .iter()
    .map(|signed| sign(signed.as_bytes()))
    .collect()
}

fn mutate(rng: &mut Rng, body: &mut Vec<u8>) {
    for _ in 0..=rng.below(3) {
        let at = rng.below(body.len() + 1);
        match rng.below(3) {
            0 if at < body.len() => body[at] = rng.byte(),
            1 => body.insert(at, rng.byte()),
            _ if at < body.len() => {
                body.remove(at);
            }
            _ => body.push(rng.byte()),
        }
    }
}

fn check(body: &[u8]) -> Verdict {
    check_report(body, TOKEN, NOW, |_| None)
}

#[test]
fn random_bytes_have_no_effect() {
    let mut rng = Rng(0x9e37_79b9_7f4a_7c15);
    for _ in 0..ROUNDS {
        let body: Vec<u8> = (0..rng.below(200)).map(|_| rng.byte()).collect();
        assert_eq!(check(&body), Verdict::Ignored, "{body:?}");
    }
}

#[test]
fn changed_reports_have_no_effect_without_a_valid_mac() {
    let mut rng = Rng(0x2545_f491_4f6c_dd1d);
    let valid = valid_reports();
    for report in &valid {
        assert!(matches!(check(report), Verdict::Accepted(_)));
    }
    for _ in 0..ROUNDS {
        let mut body = valid[rng.below(valid.len())].clone();
        mutate(&mut rng, &mut body);
        let verdict = check(&body);
        if verdict != Verdict::Ignored {
            assert!(has_valid_mac(&body), "{verdict:?} for {body:?}");
        }
    }
}

/// Changed and signed again: the strict parser sees every kind of damage, and decides
/// without a panic.
#[test]
fn changed_reports_with_a_new_mac_parse_without_a_panic() {
    let mut rng = Rng(0xdead_beef_cafe_f00d);
    let valid = valid_reports();
    let (mut accepted, mut rejected) = (0, 0);
    for _ in 0..ROUNDS {
        let report = &valid[rng.below(valid.len())];
        let mut signed = report[..report.len() - ":mac=".len() - 64].to_vec();
        mutate(&mut rng, &mut signed);
        match check(&sign(&signed)) {
            Verdict::Accepted(_) => accepted += 1,
            Verdict::Rejected { .. } => rejected += 1,
            Verdict::Ignored => {}
        }
    }
    assert!(accepted > 0 && rejected > 0, "{accepted} {rejected}");
}
