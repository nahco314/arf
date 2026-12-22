fn f() -> usize {
    self.a.len() * SIZE
        // Maps likely use more.
        + self.b()
        + self.c * 2
}
