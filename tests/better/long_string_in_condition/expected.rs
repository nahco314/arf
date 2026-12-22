fn f() {
    if x.contains(
        "failed to read the configuration file: it exists but its contents could not be decoded as UTF-8 text",
    ) {
        a()
    } else {
        b(1, 2)
    }
}
