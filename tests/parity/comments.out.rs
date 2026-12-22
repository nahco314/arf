//! crate   docs

/// item docs
fn a() {
    // leading
    let x = 1; // trailing
    let y = 2;

    // after blank lines

    foo(
        a, // first
        b,
    );
    match x {
        // about one
        1 => 2, // trailing one

        /* two */
        2 => 3,
    }
    // last
}

struct S {
    // about x
    x: u8, // trailing x
    /// doc y
    y: u8,
}
// end of file
