// Callgrind client requests: zero the counters before a call, dump after it.
fn callgrind_request(code: u64, argument: u64) {
    let args: [u64; 6] = [
        ((u64::from(b'C') << 24) | (u64::from(b'T') << 16)) + code,
        argument,
        0,
        0,
        0,
        0,
    ];
    unsafe {
        core::arch::asm!(
            "rol rdi, 3", "rol rdi, 13", "rol rdi, 61", "rol rdi, 51", "xchg rbx, rbx",
            in("rax") args.as_ptr(), inout("rdx") 0u64 => _);
    }
}
#[derive(Default)]
struct Criterion;
struct Bencher;
#[allow(dead_code)]
enum BatchSize {
    SmallInput,
    LargeInput,
    PerIteration,
}
impl Criterion {
    fn bench_function(&mut self, name: &str, mut run: impl FnMut(&mut Bencher)) {
        if std::env::var("CALL_ONLY").unwrap() == name {
            run(&mut Bencher);
        }
    }
}
fn call_runs() -> usize {
    std::env::var("CALL_RUNS").unwrap().parse().unwrap()
}
#[allow(dead_code)]
impl Bencher {
    fn iter_batched<I, R>(
        &mut self,
        mut setup: impl FnMut() -> I,
        mut run: impl FnMut(I) -> R,
        _: BatchSize,
    ) {
        for _ in 0..call_runs() {
            let input = setup();
            callgrind_request(1, 0);
            let out = std::hint::black_box(run(input));
            callgrind_request(3, c"call".as_ptr() as u64);
            drop(out);
        }
    }
    fn iter<R>(&mut self, mut run: impl FnMut() -> R) {
        for _ in 0..call_runs() {
            callgrind_request(1, 0);
            let out = std::hint::black_box(run());
            callgrind_request(3, c"call".as_ptr() as u64);
            drop(out);
        }
    }
    fn iter_batched_ref<I, R>(
        &mut self,
        mut setup: impl FnMut() -> I,
        mut run: impl FnMut(&mut I) -> R,
        _: BatchSize,
    ) {
        for _ in 0..call_runs() {
            let mut input = setup();
            callgrind_request(1, 0);
            let out = std::hint::black_box(run(&mut input));
            callgrind_request(3, c"call".as_ptr() as u64);
            drop(out);
        }
    }
}
macro_rules! criterion_group {
    ($group:ident, $($name:ident),+ $(,)?) => {
        fn $group(c: &mut Criterion) {
            let only = std::env::var("CALL_FN").unwrap();
            $(if stringify!($name) == only { $name(c); })+
        }
    };
}
macro_rules! criterion_main {
    ($group:ident) => {
        fn main() {
            $group(&mut Criterion);
        }
    };
}
