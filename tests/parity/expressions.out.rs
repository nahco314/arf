fn main() {
    let x = 1 + 2 * -3;
    let mut y: u8;
    let (a, b) = (1, (2));
    y = x as u8;
    y += 1;
    let z = &mut y;
    *z = !0;
    let r = 0..10;
    let s = ..=5;
    let t = [0u8; 4];
    let u = t[0];
    let v = foo(a)?.bar;
    let w = Point { x: 1, y: 2 };
    let w2 = Point { x, ..w };
    if a == 1 && b == 2 || !c {
        d();
    } else if let Some(q) = w {
        e()
    } else {
        g()
    }
    'outer: loop {
        break 'outer;
    }
    while let Some(i) = it.next() {
        continue;
    }
    for i in 0..10 {
        println!("{}", i);
    }
    let k = |a, b: u8| a + b;
    let l = move || 1;
    let Some(m) = opt else {
        return;
    };
    let big = some_function_with_a_long_name(
        first_long_argument,
        second_long_argument,
        third_long_argument,
    );
    let cond = first_long_condition_name() && second_long_condition_name()
        || third_long_condition_name() && fourth;
    unsafe { danger() }
    return;
}
