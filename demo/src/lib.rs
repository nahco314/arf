//! ブラウザから呼ぶための最小の口。文字列は (アドレス, 長さ) で受け渡す。

use arf::config::Options;

#[unsafe(no_mangle)]
pub extern "C" fn alloc(len: usize) -> *mut u8 {
    Box::leak(vec![0u8; len].into_boxed_slice()).as_mut_ptr()
}

/// `alloc` か `format` が返した領域を解放する。
///
/// # Safety
/// `ptr` と `len` は、上の関数が返した組であること。
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dealloc(ptr: *mut u8, len: usize) {
    drop(unsafe { Box::from_raw(std::ptr::slice_from_raw_parts_mut(ptr, len)) });
}

/// 入力は「設定（`キー=値` を `,` 区切り）、改行、ソース」。
/// 結果は先頭 1 バイトが 0 なら整形結果、1 ならエラー（`バイト位置` と改行と説明）。
/// 上位 32 ビットに長さ、下位 32 ビットにアドレスを入れて返す。
///
/// # Safety
/// `ptr` と `len` は、`alloc` で確保した領域であること。
#[unsafe(no_mangle)]
pub unsafe extern "C" fn format(ptr: *const u8, len: usize) -> u64 {
    let input = unsafe { std::slice::from_raw_parts(ptr, len) };
    let out = match run(input) {
        Ok(s) => format!("\0{s}"),
        Err(e) => format!("\x01{e}"),
    };
    let out = Box::leak(out.into_bytes().into_boxed_slice());
    (out.len() as u64) << 32 | out.as_ptr() as u64
}

fn run(input: &[u8]) -> Result<String, String> {
    let input = std::str::from_utf8(input).map_err(|e| format!("0\n{e}"))?;
    let (config, src) = input.split_once('\n').unwrap_or(("", input));
    let mut o = Options::default();
    for (k, v) in config.split(',').filter_map(|kv| kv.split_once('=')) {
        o.set(k, v).map_err(|e| format!("0\n{e}"))?;
    }
    arf::format(src, &o.resolve()).map_err(|e| format!("{}\n{}", e.offset, e.msg))
}
