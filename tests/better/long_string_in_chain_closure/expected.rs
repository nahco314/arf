fn f() {
    xs.iter()
        .map(|x| {
            let y = x + 1;
            check(
                y,
                "failed to read the configuration file: it exists but its contents could not be decoded as UTF-8 text",
            );
            y
        })
        .collect::<Vec<_>>();
}
