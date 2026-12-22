struct A<'a, T: 'a + ?Sized = u8, const N: usize = 3>(&'a T)
where
    T: Debug;
fn f<T>(t: T)
where
    T: for<'a> Fn(&'a u8) -> &'a u8,
    Vec<T>: Clone,
{
}
impl<
    First: SomeLongTraitName + AnotherLongTraitName,
    Second: SomeLongTraitName + AnotherLongTraitName,
> Foo<First, Second>
{
}
type F = Box<dyn Fn(u8) -> Result<u8, E> + Send + 'static>;
fn g() -> impl Iterator<Item = u8> + 'static {
    x::<u8>();
    <T as Trait>::call()
}
