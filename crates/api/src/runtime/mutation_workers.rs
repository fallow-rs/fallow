//! The default number of mutation runner processes.
//!
//! The dry run and the mutant runs keep each worker busy, so a small machine
//! (a hosted CI runner has 2 or 4 cores) runs one worker for each core. Above
//! [`ALL_CORES_UP_TO`] cores, more workers give little and cost memory, so the
//! default is half the cores. The core count comes from
//! [`std::thread::available_parallelism`], which on Linux applies the CPU set
//! and the CPU quota of the cgroup (v1 and v2). The memory limit caps the
//! count: one worker takes about [`MEMORY_PER_WORKER`].

use std::path::Path;

/// Up to this core count, the default runs one worker for each core.
const ALL_CORES_UP_TO: usize = 4;

/// The memory that one runner process takes. A Vitest monorepo with about
/// 8,000 tests peaked below 5 GB for 4 workers, so 1 GiB each holds there.
const MEMORY_PER_WORKER: u64 = 1 << 30;

/// The memory that the run keeps free for `fallow` itself and the system.
const MEMORY_RESERVE: u64 = 1 << 30;

/// The default worker count on this host.
pub(super) fn default_concurrency() -> usize {
    let cpus = std::thread::available_parallelism().map_or(1, std::num::NonZeroUsize::get);
    workers_for(cpus, memory_limit())
}

/// The worker count for `cpus` usable cores and a memory limit in bytes.
/// `None` means that the memory limit is not known.
fn workers_for(cpus: usize, memory: Option<u64>) -> usize {
    let by_cpu = if cpus <= ALL_CORES_UP_TO {
        cpus
    } else {
        cpus.div_ceil(2).max(ALL_CORES_UP_TO)
    };
    let by_memory = memory.map_or(usize::MAX, |bytes| {
        usize::try_from(bytes.saturating_sub(MEMORY_RESERVE) / MEMORY_PER_WORKER)
            .unwrap_or(usize::MAX)
    });
    by_cpu.min(by_memory).max(1)
}

/// The smaller of the cgroup memory limit and the physical memory.
fn memory_limit() -> Option<u64> {
    let cgroup = std::fs::read_to_string("/proc/self/cgroup")
        .ok()
        .and_then(|own| cgroup_memory_limit(Path::new("/sys/fs/cgroup"), &own));
    [cgroup, physical_memory()].into_iter().flatten().min()
}

/// The lowest memory limit of the cgroup of this process and its parents.
/// `own` is the text of `/proc/self/cgroup`. A line with the cgroup v1
/// `memory` controller reads `memory/<path>/memory.limit_in_bytes`, also on
/// a hybrid host that has a `0::` line too. Else cgroup v2 reads
/// `<path>/memory.max`. Both walk from the own cgroup up to the root.
fn cgroup_memory_limit(root: &Path, own: &str) -> Option<u64> {
    let v1 = own.lines().find_map(|line| {
        let mut fields = line.splitn(3, ':');
        let controllers = fields.nth(1)?;
        controllers
            .split(',')
            .any(|name| name == "memory")
            .then(|| fields.next())
            .flatten()
    });
    match v1 {
        Some(path) => lowest_limit(&root.join("memory"), path, "memory.limit_in_bytes"),
        None => own
            .lines()
            .find_map(|line| line.strip_prefix("0::"))
            .and_then(|path| lowest_limit(root, path, "memory.max")),
    }
}

/// The lowest limit in `file` of the cgroup `path` under `mount` and of
/// its parents. A cgroup namespace shows its own cgroup as `/`, so the walk
/// then reads only the file at `mount`.
fn lowest_limit(mount: &Path, path: &str, file: &str) -> Option<u64> {
    Path::new(path.trim_start_matches('/'))
        .ancestors()
        .filter_map(|dir| read_limit(&mount.join(dir).join(file)))
        .min()
}

/// A limit file value in bytes. `max` and the cgroup v1 value for no limit
/// (close to `i64::MAX`) give `None`.
fn read_limit(file: &Path) -> Option<u64> {
    const NO_LIMIT_V1: u64 = 1 << 62;
    let value = std::fs::read_to_string(file)
        .ok()?
        .trim()
        .parse::<u64>()
        .ok()?;
    (value < NO_LIMIT_V1).then_some(value)
}

#[cfg(unix)]
#[expect(
    unsafe_code,
    reason = "libc::sysconf is the portable unix call for the memory size"
)]
fn physical_memory() -> Option<u64> {
    // SAFETY: `sysconf` reads a system value and has no preconditions.
    let pages = unsafe { libc::sysconf(libc::_SC_PHYS_PAGES) };
    // SAFETY: as above.
    let page_size = unsafe { libc::sysconf(libc::_SC_PAGESIZE) };
    let pages = u64::try_from(pages).ok().filter(|&pages| pages > 0)?;
    let page_size = u64::try_from(page_size).ok().filter(|&size| size > 0)?;
    pages.checked_mul(page_size)
}

/// Windows has no memory cap: the CPU rule alone sets the count.
#[cfg(not(unix))]
const fn physical_memory() -> Option<u64> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    const GIB: u64 = 1 << 30;

    #[test]
    fn small_machines_use_every_core() {
        assert_eq!(workers_for(1, None), 1);
        assert_eq!(workers_for(2, None), 2);
        assert_eq!(workers_for(4, None), 4);
    }

    #[test]
    fn large_machines_use_half_the_cores_and_at_least_four() {
        assert_eq!(workers_for(6, None), 4);
        assert_eq!(workers_for(8, None), 4);
        assert_eq!(workers_for(10, None), 5);
        assert_eq!(workers_for(16, None), 8);
        assert_eq!(workers_for(64, None), 32);
    }

    #[test]
    fn a_container_quota_of_four_cpus_gives_four_workers() {
        assert_eq!(workers_for(4, Some(16 * GIB)), 4);
    }

    #[test]
    fn memory_caps_the_worker_count() {
        assert_eq!(workers_for(4, Some(16 * GIB)), 4);
        assert_eq!(workers_for(2, Some(8 * GIB)), 2);
        assert_eq!(workers_for(4, Some(3 * GIB)), 2);
        assert_eq!(workers_for(16, Some(4 * GIB)), 3);
        assert_eq!(workers_for(4, Some(GIB)), 1);
        assert_eq!(workers_for(4, Some(0)), 1);
    }

    #[test]
    fn cgroup_v2_takes_the_lowest_limit_up_to_the_root() {
        let root = tempfile::tempdir().expect("temp dir");
        let own = root.path().join("ci/job");
        std::fs::create_dir_all(&own).expect("cgroup fixture");
        std::fs::write(root.path().join("memory.max"), "max\n").expect("cgroup fixture");
        std::fs::write(root.path().join("ci/memory.max"), "4294967296\n").expect("cgroup fixture");
        std::fs::write(own.join("memory.max"), "max\n").expect("cgroup fixture");
        assert_eq!(
            cgroup_memory_limit(root.path(), "0::/ci/job\n"),
            Some(4 * GIB)
        );
    }

    #[test]
    fn cgroup_v2_in_a_container_namespace_reads_the_root_file() {
        let root = tempfile::tempdir().expect("temp dir");
        std::fs::write(root.path().join("memory.max"), "8589934592\n").expect("cgroup fixture");
        assert_eq!(cgroup_memory_limit(root.path(), "0::/\n"), Some(8 * GIB));
    }

    #[test]
    fn cgroup_v1_reads_the_memory_controller_and_ignores_no_limit() {
        let root = tempfile::tempdir().expect("temp dir");
        let memory = root.path().join("memory");
        std::fs::create_dir_all(&memory).expect("cgroup fixture");
        let own = "4:memory:/\n1:cpu,cpuacct:/\n";
        std::fs::write(memory.join("memory.limit_in_bytes"), "2147483648\n")
            .expect("cgroup fixture");
        assert_eq!(cgroup_memory_limit(root.path(), own), Some(2 * GIB));
        std::fs::write(
            memory.join("memory.limit_in_bytes"),
            "9223372036854771712\n",
        )
        .expect("cgroup fixture");
        assert_eq!(cgroup_memory_limit(root.path(), own), None);
    }

    #[test]
    fn cgroup_v1_walks_the_path_of_the_memory_controller() {
        let root = tempfile::tempdir().expect("temp dir");
        let job = root.path().join("memory/docker/abc");
        std::fs::create_dir_all(&job).expect("cgroup fixture");
        let no_limit = "9223372036854771712\n";
        std::fs::write(root.path().join("memory/memory.limit_in_bytes"), no_limit)
            .expect("cgroup fixture");
        std::fs::write(
            root.path().join("memory/docker/memory.limit_in_bytes"),
            no_limit,
        )
        .expect("cgroup fixture");
        std::fs::write(job.join("memory.limit_in_bytes"), "3221225472\n").expect("cgroup fixture");
        let own = "11:memory:/docker/abc\n2:cpu,cpuacct:/docker/abc\n";
        assert_eq!(cgroup_memory_limit(root.path(), own), Some(3 * GIB));
    }

    #[test]
    fn a_hybrid_host_reads_the_v1_memory_controller() {
        let root = tempfile::tempdir().expect("temp dir");
        let slice = root.path().join("memory/user.slice");
        std::fs::create_dir_all(&slice).expect("cgroup fixture");
        std::fs::write(slice.join("memory.limit_in_bytes"), "2147483648\n")
            .expect("cgroup fixture");
        std::fs::write(root.path().join("memory.max"), "1073741824\n").expect("cgroup fixture");
        let own = "5:memory:/user.slice\n0::/user.slice\n";
        assert_eq!(cgroup_memory_limit(root.path(), own), Some(2 * GIB));
    }

    #[test]
    fn the_physical_memory_is_known_on_unix() {
        if cfg!(unix) {
            assert!(physical_memory().is_some_and(|bytes| bytes >= GIB));
        }
    }

    #[test]
    fn no_cgroup_gives_no_limit() {
        let root = tempfile::tempdir().expect("temp dir");
        assert_eq!(cgroup_memory_limit(root.path(), "0::/\n"), None);
    }
}
