// Callgrind client requests and one measured region per call.
#[cfg(target_arch = "aarch64")]
fn request(code: u64, a: u64) -> u64 {
    let args: [u64; 6] = [code, a, 0, 0, 0, 0];
    let mut out: u64 = 0;
    unsafe {
        core::arch::asm!(
            "ror x12, x12, #3", "ror x12, x12, #13", "ror x12, x12, #51", "ror x12, x12, #61",
            "orr x10, x10, x10",
            inout("x3") out, in("x4") args.as_ptr(), options(nostack));
    }
    out
}
#[cfg(target_arch = "x86_64")]
fn request(code: u64, a: u64) -> u64 {
    let args: [u64; 6] = [code, a, 0, 0, 0, 0];
    let mut out: u64 = 0;
    unsafe {
        core::arch::asm!(
            "rol rdi, 3", "rol rdi, 13", "rol rdi, 61", "rol rdi, 51",
            "xchg rbx, rbx",
            inout("rdx") out, in("rax") args.as_ptr(), options(nostack));
    }
    out
}
const BASE: u64 = ((b'C' as u64) << 24) | ((b'T' as u64) << 16);
pub fn measured<R>(name: &str, run: impl FnOnce() -> R) -> R {
    let label = std::ffi::CString::new(name).unwrap();
    request(BASE + 1, 0);
    let out = std::hint::black_box(run());
    request(BASE + 3, label.as_ptr() as u64);
    out
}
