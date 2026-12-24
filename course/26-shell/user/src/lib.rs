//! What every program of the course needs: the system calls of the kernel (chapters 20 to 25) as functions, `print!`,
//! and the start of the program.
//!
//! A system call is `int 0x80` with the number in RAX and the arguments in RDI, RSI, RDX and R10; the result comes
//! back in RAX, and a negative one is an error: minus the number of a Linux error (`ENOENT` is 2 ...).

#![no_std]

use core::arch::{asm, global_asm};
use core::fmt;

pub const WRITE: u64 = 1;
pub const EXIT: u64 = 2;
pub const READ: u64 = 3;
pub const SPAWN: u64 = 8;
pub const WAIT: u64 = 9;

// The kernel starts a program with RDI = the address and RSI = the length of its arguments (one string), with
// the stack of the program just below its top - but not necessarily aligned the way Rust's code expects.
global_asm!(
    ".section .text._start, \"ax\"",
    ".global _start",
    "_start:",
    "and rsp, -16",
    "call ulib_start",
    "ud2",
);

unsafe extern "Rust" {
    /// Every program says what its `main` is with `entry!`.
    fn ulib_main(args: &str) -> u64;
}

#[unsafe(no_mangle)]
extern "C" fn ulib_start(args: *const u8, length: usize) -> ! {
    let bytes = unsafe { core::slice::from_raw_parts(args, length) };
    let args = core::str::from_utf8(bytes).unwrap_or("");
    exit(unsafe { ulib_main(args) })
}

/// `entry!(main)` makes `fn main(args: &str) -> u64` the start of the program: it gets its arguments as one string
/// and the number it returns is how the program ends (the exit code).
#[macro_export]
macro_rules! entry {
    ($main:ident) => {
        #[unsafe(no_mangle)]
        pub fn ulib_main(args: &str) -> u64 {
            $main(args)
        }
    };
}

#[inline(always)]
pub fn syscall(number: u64, a: u64, b: u64, c: u64, d: u64) -> i64 {
    let result: i64;
    unsafe {
        asm!("int 0x80", inlateout("rax") number as i64 => result, in("rdi") a, in("rsi") b, in("rdx") c, in("r10") d,
             options(nostack));
    }
    result
}

pub fn exit(code: u64) -> ! {
    syscall(EXIT, code, 0, 0, 0);
    loop {} // the kernel does not return from `exit`
}

/// Writes `bytes` to `fd` (1 and 2: the console); how many were taken, or an error.
pub fn write(fd: u64, bytes: &[u8]) -> i64 {
    syscall(WRITE, fd, bytes.as_ptr() as u64, bytes.len() as u64, 0)
}

/// Reads at most `buffer.len()` bytes from `fd` (0: one line from the keyboard).
pub fn read(fd: u64, buffer: &mut [u8]) -> i64 {
    syscall(READ, fd, buffer.as_mut_ptr() as u64, buffer.len() as u64, 0)
}

/// Starts the program in the file `path` with `args` as its arguments; its process number, or an error.
pub fn spawn(path: &str, args: &str) -> i64 {
    syscall(
        SPAWN,
        path.as_ptr() as u64,
        path.len() as u64,
        args.as_ptr() as u64,
        args.len() as u64,
    )
}

/// Waits for the child `pid`: how it ended (its exit code, or 0x100 + the number of the CPU exception that ended it).
pub fn wait(pid: u64) -> i64 {
    syscall(WAIT, pid, 0, 0, 0)
}

/// Where `print!` goes: the console.
pub struct Console;

impl fmt::Write for Console {
    fn write_str(&mut self, text: &str) -> fmt::Result {
        let mut rest = text.as_bytes();
        while !rest.is_empty() {
            let taken = write(1, rest);
            if taken <= 0 {
                return Err(fmt::Error);
            }
            rest = &rest[taken as usize..];
        }
        Ok(())
    }
}

#[macro_export]
macro_rules! print {
    ($($arg:tt)*) => {{
        use ::core::fmt::Write;
        let _ = ::core::write!($crate::Console, $($arg)*);
    }};
}

#[macro_export]
macro_rules! println {
    () => { $crate::print!("\n") };
    ($($arg:tt)*) => {{
        use ::core::fmt::Write;
        let _ = ::core::writeln!($crate::Console, $($arg)*);
    }};
}

#[panic_handler]
fn panic(info: &core::panic::PanicInfo) -> ! {
    println!("panic: {}", info);
    exit(101)
}
