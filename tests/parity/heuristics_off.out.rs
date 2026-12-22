// rustfmt-use_small_heuristics: Off

#[derive(Debug, Clone)]
struct Point {
    x: u8,
}

enum Shape {
    Circle {
        radius: f64,
        center: Point,
    },
    Empty,
}

fn main() {
    let point = Point {
        x: first_value,
        y: second_value,
        z: third_value,
    };
    let side = if is_left(point) {
        Side::Left
    } else {
        Side::Right
    };
    let side = if let Some(p) = maybe {
        Side::Left(p)
    } else {
        Side::Right
    };
    let Some(value) = maybe else {
        return;
    };
    let total = values.iter().map(|v| v.weight).filter(|w| *w > threshold).sum::<f64>();
    draw(first_argument_value, second_argument_value, third_argument_value);
    let names = [first_argument_value, second_argument_value, third_argument_value];
}
