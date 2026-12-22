fn f() {
    println!("{} {}", a, b);
    let v = vec![1, 2, 3];
    let w = vec![0; 4];
    assert!(a == b, "message {}", c);
    custom! { keep   this => as-is }
    html!( <a>  { x+1 } </a> );
    thread_local! { static  A:u8=1; }
}
macro_rules! m{ ( $x:ident,$( $y:expr ),* )=>{ let $x=1 ; $( f( $y ) ; )* } ; ( )=>{ } }
