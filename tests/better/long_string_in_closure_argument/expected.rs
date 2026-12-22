fn f() {
    if let Err(e) = attr.parse(|meta| {
        if meta.path == NAME {
            return Err(meta.error(
                "failed to read the configuration file: it exists but its contents could not be decoded as UTF-8 text",
            ));
        }
        Ok(())
    }) {
        report(e)
    }
}
