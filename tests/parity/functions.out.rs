fn f() {}
fn add(a: u32, b: u32) -> u32 {
    a + b
}
pub(crate) async unsafe fn g<'a, T, const N: usize>(x: &'a mut T, [a, ..]: [u8; N])
where
    T: Iterator<Item = &'a str> + 'a,
{
}
const extern "C" fn h(_: u8) {}
fn too_many_parameters(
    first_parameter: &str,
    second_parameter: Option<Vec<u8>>,
    third: impl Fn(u8) -> u8,
) -> Result<(), Error> {
    Ok(())
}
fn long_return_type(
    input: &str,
) -> Result<HashMap<String, Vec<(usize, usize)>>, Box<dyn Error + Send + Sync>> {
    todo!()
}
fn pointers(a: *const u8, b: *mut u8, c: &dyn Any, d: fn(u8) -> u8, e: !) {}
