//! Runs the three checked-in builds of the Fibonacci program on the emulator, and beside the
//! processor where that is x86-64 Linux.

use x86emu::{run, Exit};

/// The builds by the baseline generator, by the dev generator and with every pass.
const BUILDS: [(&str, &[u8]); 3] = [
    ("baseline", include_bytes!("../../rattle/fib/fib")),
    ("dev", include_bytes!("../../rattle/fib/fib-dev")),
    ("o3", include_bytes!("../../rattle/fib/fib-o3")),
];

fn fib(n: u32) -> u64 {
    let (mut a, mut b) = (0u64, 1u64);
    for _ in 0..n {
        (a, b) = (b, a.wrapping_add(b));
    }
    a
}

#[test]
fn emulated_output_is_the_fibonacci_number() {
    for (build, program) in BUILDS {
        for n in [0u32, 1, 2, 3, 10, 93, 94, 1000, 50_001] {
            let out = run(program, format!("{n}\n").as_bytes(), u64::MAX);
            assert_eq!(out.exit, Exit::Code(0), "{build}, n = {n}");
            assert_eq!(out.stdout, format!("{}\n", fib(n)).into_bytes(), "{build}, n = {n}");
        }
    }
}

#[test]
fn bad_input_exits_with_two() {
    for (build, program) in BUILDS {
        for input in ["", "x\n", "12a", "4294967296\n"] {
            let out = run(program, input.as_bytes(), u64::MAX);
            assert_eq!(out.exit, Exit::Code(2), "{build}, input = {input:?}");
            assert!(out.stdout.is_empty());
        }
    }
}

#[test]
fn the_limit_stops_a_run() {
    for (build, program) in BUILDS {
        for limit in [1u64, 2, 3, 99_999, 100_000] {
            let out = run(program, b"1000000\n", limit);
            assert_eq!(out.exit, Exit::Limit, "{build}");
            assert_eq!(out.insns, limit, "{build}");
        }
    }
}

#[cfg(all(target_arch = "x86_64", target_os = "linux"))]
#[test]
fn emulated_run_agrees_with_the_processor() {
    let _one_at_a_time = PROCESSOR.lock().unwrap();
    use std::io::Write;
    use std::os::unix::fs::PermissionsExt;
    use std::process::{Command, Stdio};

    for (build, program) in BUILDS {
        let path = std::env::temp_dir().join(format!("prove-rattle-fib-{build}-{}", std::process::id()));
        std::fs::write(&path, program).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        for input in ["0\n", "7", "93\n", "123456\n", "nope\n", ""] {
            let mut child =
                Command::new(&path).stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
            child.stdin.take().unwrap().write_all(input.as_bytes()).unwrap();
            let native = child.wait_with_output().unwrap();
            let emulated = run(program, input.as_bytes(), u64::MAX);
            assert_eq!(emulated.stdout, native.stdout, "{build}, input = {input:?}");
            assert_eq!(
                emulated.exit,
                Exit::Code(native.status.code().unwrap() as u8),
                "{build}, input = {input:?}"
            );
        }
        std::fs::remove_file(&path).unwrap();
    }
}

/// A fork while another test has its executable open for writing makes that test's run fail with
/// "text file busy", so the tests that run a program take this in turn.
#[cfg(all(target_arch = "x86_64", target_os = "linux"))]
static PROCESSOR: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Runs `path` on the processor one instruction at a time, and returns how many it executed.
#[cfg(all(target_arch = "x86_64", target_os = "linux"))]
fn single_stepped(path: &std::path::Path, input: &[u8]) -> u64 {
    use std::os::unix::ffi::OsStrExt;

    let name = std::ffi::CString::new(path.as_os_str().as_bytes()).unwrap();
    let args = [name.as_ptr(), std::ptr::null()];
    let mut pipe = [0i32; 2];
    // SAFETY: plain system calls. The child calls only async-signal-safe functions before execv.
    unsafe {
        assert_eq!(libc::pipe(pipe.as_mut_ptr()), 0);
        assert_eq!(libc::write(pipe[1], input.as_ptr().cast(), input.len()), input.len() as isize);
        libc::close(pipe[1]);
        let child = libc::fork();
        assert!(child >= 0);
        if child == 0 {
            libc::dup2(pipe[0], 0);
            libc::dup2(libc::open(c"/dev/null".as_ptr(), libc::O_WRONLY), 1);
            libc::personality(libc::ADDR_NO_RANDOMIZE as libc::c_ulong);
            libc::ptrace(libc::PTRACE_TRACEME, 0, 0, 0);
            libc::execve(name.as_ptr(), args.as_ptr(), [std::ptr::null::<libc::c_char>()].as_ptr());
            libc::_exit(127);
        }
        libc::close(pipe[0]);
        let mut status = 0i32;
        assert_eq!(libc::waitpid(child, &mut status, 0), child);
        assert!(libc::WIFSTOPPED(status));
        let mut count = 0u64;
        loop {
            assert_eq!(libc::ptrace(libc::PTRACE_SINGLESTEP, child, 0, 0), 0);
            assert_eq!(libc::waitpid(child, &mut status, 0), child);
            count += 1;
            if libc::WIFEXITED(status) {
                return count;
            }
            assert!(libc::WIFSTOPPED(status) && libc::WSTOPSIG(status) == libc::SIGTRAP);
        }
    }
}

/// The kernel starts a program with a longer path and auxiliary vector than the emulator does, and
/// the start-up code walks them, so the processor runs more instructions. That number must not
/// depend on the input. Address randomization is off in the traced program, since the start-up
/// code's work depends on the addresses.
#[cfg(all(target_arch = "x86_64", target_os = "linux"))]
#[test]
fn instruction_count_agrees_with_the_processor() {
    let _one_at_a_time = PROCESSOR.lock().unwrap();
    use std::os::unix::fs::PermissionsExt;

    for (build, program) in BUILDS {
        let path = std::env::temp_dir().join(format!("prove-rattle-step-{build}-{}", std::process::id()));
        std::fs::write(&path, program).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        let extra: Vec<u64> = ["0\n", "7", "2000\n", "20001", "nope\n", ""]
            .iter()
            .map(|input| single_stepped(&path, input.as_bytes()) - run(program, input.as_bytes(), u64::MAX).insns)
            .collect();
        println!("{build}: the processor runs {} more instructions", extra[0]);
        assert!(extra.iter().all(|&e| e == extra[0]), "{build}: {extra:?}");
        std::fs::remove_file(&path).unwrap();
    }
}

/// `run` skips the observer in its inner loop, and `run_observed` takes every instruction
/// through the outer one. Both must do the same, and the observer must see each instruction.
#[test]
fn an_observed_run_is_the_same_run() {
    for (build, program) in BUILDS {
        for input in ["3000\n", "nope\n"] {
            let plain = run(program, input.as_bytes(), u64::MAX);
            let mut seen = 0u64;
            let observed = x86emu::run_observed(program, input.as_bytes(), u64::MAX, |_, _, _| seen += 1);
            assert_eq!(observed.exit, plain.exit, "{build}, input = {input:?}");
            assert_eq!(observed.stdout, plain.stdout, "{build}, input = {input:?}");
            assert_eq!(observed.insns, plain.insns, "{build}, input = {input:?}");
            assert_eq!(seen, plain.insns, "{build}, input = {input:?}");
        }
    }
}
