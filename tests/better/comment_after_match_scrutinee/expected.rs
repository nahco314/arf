fn f() {
    match x /* why */ {
        A => 1,
        B => g(1, 2),
        C if d => 3,
    }
}
