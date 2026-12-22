//! Minimal interface for calling arf from a browser. Strings are passed as (address, length).

use arf::config::Options;

#[unsafe(no_mangle)]
pub extern "C" fn alloc(len: usize) -> *mut u8 {
    Box::leak(vec![0u8; len].into_boxed_slice()).as_mut_ptr()
}

/// Frees a region returned by `alloc` or `format`.
///
/// # Safety
/// `ptr` and `len` must be a pair returned by one of those functions.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dealloc(ptr: *mut u8, len: usize) {
    drop(unsafe { Box::from_raw(std::ptr::slice_from_raw_parts_mut(ptr, len)) });
}

/// The input is the config (`key=value` pairs separated by `,`), a newline, then the source.
/// If the first byte of the result is 0, the formatted code follows. If it is 1, an error follows
/// (byte offset, newline, message). Returns the length in the upper 32 bits and the address in the lower 32.
///
/// # Safety
/// `ptr` and `len` must be a region allocated by `alloc`.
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
