fn main() {
    let short = a.b().c();
    let names = people
        .iter()
        .filter(|p| p.age > 18)
        .map(|p| p.name.clone())
        .collect::<Vec<String>>();
    let r = std::fs::read_to_string(path)
        .map_err(|e| Error::Io(e))?
        .lines()
        .map(str::trim)
        .count();
    let c = items
        .iter()
        .map(|item| {
            let y = item + 1;
            y * 2
        })
        .sum::<i32>();
    self.very_long_field_name
        .another_long_field_name
        .yet_another_long_field_name
        .method_call(argument)
        .await;
    spawn(async move {
        work().await;
    });
}
