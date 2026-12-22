fn f(x: Option<u8>) -> u8 {
    match x {
        Some(0) => 1,
        Some(n) if n > 3 => n,
        Some(1..=2) | Some(9) => {
            g();
            2
        }
        None => return 0,
        _ => unreachable!(),
    }
}
fn g(v: &V) -> bool {
    match v {
        V::A { x, .. } => x,
        V::B(.., y) => y,
        V::C
        | V::D
        | V::E
        | V::Fffffffffffffffffff
        | V::Ggggggggggggggggggggggg
        | V::Hhhhhhhhhhhhhhhh => false,
        ref z @ V::Z => some_long_function_name(
            z,
            another_long_argument_name,
            one_more_long_argument_name,
            1,
        ),
        &V::Y => (),
    }
}
