//! macOS process state from `proc_pidinfo`.
//!
//! `kill(pid, 0)` succeeds for a zombie. Cleanup waits must count a zombie as
//! exited, because nothing reaps a killed child while its owner is not in
//! `wait`.

/// Whether `pid` is running. A zombie is not running. `None` when the kernel
/// gives no answer, for example for a process of another user.
#[expect(
    unsafe_code,
    reason = "the BSD process status is only available through libproc"
)]
pub fn process_is_running(pid: libc::pid_t) -> Option<bool> {
    /// Without this argument the kernel does not find a zombie.
    const INCLUDE_ZOMBIES: u64 = 1;

    let mut info = std::mem::MaybeUninit::<libc::proc_bsdinfo>::zeroed();
    let size = libc::c_int::try_from(size_of::<libc::proc_bsdinfo>()).ok()?;
    // SAFETY: `info` is a writable buffer of `size` bytes.
    let written = unsafe {
        libc::proc_pidinfo(
            pid,
            libc::PROC_PIDTBSDINFO,
            INCLUDE_ZOMBIES,
            info.as_mut_ptr().cast(),
            size,
        )
    };
    if written != size {
        return None;
    }
    // SAFETY: `proc_pidinfo` wrote the complete struct.
    let info = unsafe { info.assume_init() };
    Some(info.pbi_status != libc::SZOMB)
}
