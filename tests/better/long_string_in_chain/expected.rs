fn f() {
    let x = builder
        .name("a")
        .about(
            "failed to read the configuration file: it exists but its contents could not be decoded as UTF-8 text",
        )
        .arg(1, 2)
        .build();
}
