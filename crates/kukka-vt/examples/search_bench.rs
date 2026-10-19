// Temporary benchmark (deleted after measuring).
use std::time::Instant;
use kukka_vt::{RenderView, SearchQuery, Vt};

fn main() {
    let mut vt = Vt::new(120, 40).unwrap();
    vt.set_scrollback_limit(None).unwrap();
    let mut buf = String::new();
    for i in 0..100_000 {
        let extra = if i % 7 == 0 { "wrapped ".repeat(20) } else { String::new() };
        let wide = if i % 50 == 0 { "\u{65e5}\u{672c}\u{8a9e} " } else { "" };
        buf.push_str(&format!("line {i:06} {wide}the quick brown fox jumps over the lazy dog {extra}\r\n"));
        if buf.len() > 1 << 20 { vt.feed(buf.as_bytes()); buf.clear(); }
    }
    vt.feed(buf.as_bytes());
    let t = Instant::now();
    let s = vt.search(&SearchQuery::literal("lazy")).unwrap();
    println!("literal 'lazy': {:?} matches={} truncated={}", t.elapsed(), s.total_matches, s.truncated);
    let t = Instant::now();
    let s = vt.search(&SearchQuery::regex(r"line 0\d{4}5 ")).unwrap();
    println!("regex: {:?} matches={}", t.elapsed(), s.total_matches);
    let t = Instant::now();
    let s = vt.search(&SearchQuery::literal("\u{8a9e} the")).unwrap();
    println!("wide literal: {:?} matches={}", t.elapsed(), s.total_matches);
    let mut more = String::new();
    for i in 0..1000 { more.push_str(&format!("more {i} \u{8a9e} the end\r\n")); }
    vt.feed(more.as_bytes());
    let t = Instant::now();
    let s = vt.search_progress();
    println!("incremental after 1000 rows: {:?} matches={}", t.elapsed(), s.total_matches);
    let mut view = RenderView::new().unwrap();
    let t = Instant::now();
    for _ in 0..100 {
        vt.feed(b"x");
        let frame = vt.begin_render(&mut view).unwrap().finish().unwrap();
        let _ = frame.search_highlights();
    }
    println!("100 frames with active search + 1 byte output each: {:?}", t.elapsed());
}
