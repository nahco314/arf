//! Development tool: lexes and parses the given files and reports how many are accepted and how fast.
use std::time::Instant;
fn main() {
    let (mut ok, mut bad, mut bytes) = (0, 0, 0usize);
    let (mut tl, mut tp) = (0.0, 0.0);
    std::thread::Builder::new()
        .stack_size(1 << 30)
        .spawn(move || {
            for f in std::env::args().skip(1) {
                let Ok(src) = std::fs::read_to_string(&f) else {
                    continue;
                };
                bytes += src.len();
                let a = Instant::now();
                let toks = arf::lexer::lex(&src);
                let b = Instant::now();
                let r = toks.and_then(|t| arf::parser::parse(&src, &t).map(|_| ()));
                tl += (b - a).as_secs_f64();
                tp += b.elapsed().as_secs_f64();
                match r {
                    Ok(_) => ok += 1,
                    Err(e) => {
                        bad += 1;
                        let line = src[..e.offset as usize].matches('\n').count() + 1;
                        println!("{f}:{line}: {}", e.msg);
                    }
                }
            }
            let mb = bytes as f64 / 1e6;
            eprintln!(
                "ok {ok} bad {bad}, {mb:.1} MB, lex {:.0} MB/s, parse {:.0} MB/s",
                mb / tl,
                mb / tp
            );
        })
        .unwrap()
        .join()
        .unwrap();
}
