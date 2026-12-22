#![allow(dead_code)]
extern crate core;
mod a;
mod b;
pub(crate) const N: usize = 1 + 2 * 3;
pub static mut COUNT: u32 = 0;
type Pair<T> = (T, T);
#[derive(Debug, Clone, Copy)]
pub struct Point<T> {
    pub x: T,
    y: T,
}
struct Unit;
struct Tuple(pub u8, u16);
enum Shape {
    Empty,
    Circle { radius: f64 },
    Rect(f64, f64),
    Tagged = 4,
}
union U {
    a: u8,
    b: i8,
}
trait Draw: Debug + Clone {
    const ID: u32;
    type Out;
    fn draw(&self) -> Self::Out;
    fn twice(&self) {
        self.draw();
        self.draw();
    }
}
impl<T: Copy> Draw for Point<T>
where
    T: Debug,
{
    const ID: u32 = 1;
    type Out = T;
    fn draw(&self) -> T {
        self.x
    }
}
extern "C" {
    fn puts(s: *const u8) -> i32;
}
unsafe impl Send for Unit {}
macro_rules! two {
    ( $a:expr ) => {
        $a + $a
    };
}
