// rustfmt-max_width: 30
const a: B<AAAAABBBBBCCCCCD> =
    0;
const b: B<
    AAAAABBBBBCCCCCDDDDDEE,
> = 0;
const c:
    <A<BBB, CCC>>::C<B>::D<
        CC,
        DD,
        EE,
        FF,
        GGGG,
    > = 0;
const d:
    <A<BBB, CCC, DDD>>::C<
        BBBB,
    >::D<
        CC,
        DD,
        EE,
        FF,
        GGGGG,
    > = 0;
const e: <AAAAAAA<
    BBBBB,
    CCCCCCCCC,
>>::A = 0;
const f: [aaa;
    100000000000000] = 0;
