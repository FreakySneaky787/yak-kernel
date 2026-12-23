//! What every program of the course needs: the system calls of the kernel (chapters 20 to 25) as functions, `print!`,
//! and the start of the program.
//!
//! A system call is `int 0x80` with the number in RAX and the arguments in RDI, RSI, RDX and R10; the result comes
//! back in RAX, and a negative one is an error: minus the number of a Linux error (`ENOENT` is 2 ...).

#![no_std]

pub mod dns;
pub mod http;
pub mod sync;
pub mod thread;

use core::arch::{asm, global_asm};
use core::fmt;

pub const WRITE: u64 = 1;
pub const EXIT: u64 = 2;
pub const READ: u64 = 3;
pub const OPEN: u64 = 4;
pub const CLOSE: u64 = 5;
pub const SPAWN: u64 = 8;
pub const WAIT: u64 = 9;
pub const PIPE: u64 = 11;
pub const DUP: u64 = 12;
pub const DUP2: u64 = 13;
pub const KILL: u64 = 14;
pub const IGNORE: u64 = 15;
pub const SLEEP: u64 = 16;
pub const FOREGROUND: u64 = 17;
pub const THREAD_CREATE: u64 = 18;
pub const THREAD_EXIT: u64 = 19;
pub const THREAD_JOIN: u64 = 20;
pub const FUTEX_WAIT: u64 = 21;
pub const FUTEX_WAKE: u64 = 22;
pub const GETTID: u64 = 23;
pub const SOCKET: u64 = 24;
pub const BIND: u64 = 25;
pub const SENDTO: u64 = 26;
pub const RECVFROM: u64 = 27;
pub const SET_TIMEOUT: u64 = 28;
pub const CONNECT: u64 = 29;
pub const LISTEN: u64 = 30;
pub const ACCEPT: u64 = 31;
pub const SHUTDOWN: u64 = 32;
pub const NETCONFIG: u64 = 33;
pub const STACK_ALLOC: u64 = 34;
pub const STACK_FREE: u64 = 35;

/// The two kinds of socket (the numbers of Linux's `SOCK_STREAM` and `SOCK_DGRAM`).
pub const SOCK_STREAM: u64 = 1;
pub const SOCK_DGRAM: u64 = 2;

/// The signals (the numbers of Linux).
pub const SIGINT: u64 = 2;
pub const SIGKILL: u64 = 9;
pub const SIGUSR1: u64 = 10;
pub const SIGTERM: u64 = 15;

/// The flags of `open` (chapter 22).
pub const OPEN_READ: u64 = 1;
pub const OPEN_WRITE: u64 = 2;
pub const OPEN_CREATE: u64 = 4;
pub const OPEN_TRUNCATE: u64 = 8;
pub const OPEN_APPEND: u64 = 16;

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

/// Writes `bytes` to `fd` (1 and 2: the console, unless they were made something else); how many were taken, or an error.
pub fn write(fd: u64, bytes: &[u8]) -> i64 {
    syscall(WRITE, fd, bytes.as_ptr() as u64, bytes.len() as u64, 0)
}

/// Reads at most `buffer.len()` bytes from `fd` (0: one line from the keyboard, or whatever descriptor 0 was made to be:
/// a file, a pipe). 0 bytes means the end.

pub fn read(fd: u64, buffer: &mut [u8]) -> i64 {
    syscall(READ, fd, buffer.as_mut_ptr() as u64, buffer.len() as u64, 0)
}

/// Opens the file `path` (`OPEN_READ`, `OPEN_WRITE` ...): its descriptor, or an error.
pub fn open(path: &str, flags: u64) -> i64 {
    syscall(OPEN, path.as_ptr() as u64, path.len() as u64, flags, 0)
}

/// An address and a port as the one number the socket calls take: the address in bits 16 to 47, the port in bits 0 to 15.
pub fn address(ip: [u8; 4], port: u16) -> u64 {
    u64::from(u32::from_be_bytes(ip)) << 16 | u64::from(port)
}

/// And back.
pub fn split(address: u64) -> ([u8; 4], u16) {
    (((address >> 16) as u32).to_be_bytes(), address as u16)
}

/// A new datagram socket (UDP): its descriptor, or an error.
pub fn socket() -> i64 {
    syscall(SOCKET, SOCK_DGRAM, 0, 0, 0)
}

/// Gives the socket a port (0: any free one); the port, or an error.
pub fn bind(fd: u64, port: u16) -> i64 {
    syscall(BIND, fd, u64::from(port), 0, 0)
}

/// Sends `data` as one datagram to `address` (see `address`); how many bytes, or an error.
pub fn sendto(fd: u64, data: &[u8], address: u64) -> i64 {
    syscall(SENDTO, fd, data.as_ptr() as u64, data.len() as u64, address)
}

/// Waits for a datagram: how many bytes it put into `buffer` (a longer datagram is cut), and who sent it.
pub fn recvfrom(fd: u64, buffer: &mut [u8]) -> Result<(usize, u64), i64> {
    let mut from = 0u64;
    let result = syscall(
        RECVFROM,
        fd,
        buffer.as_mut_ptr() as u64,
        buffer.len() as u64,
        &mut from as *mut u64 as u64,
    );
    if result < 0 {
        Err(result)
    } else {
        Ok((result as usize, from))
    }
}

/// How long `recvfrom` waits at most, in milliseconds; 0 for ever.
pub fn set_timeout(fd: u64, milliseconds: u64) -> i64 {
    syscall(SET_TIMEOUT, fd, milliseconds, 0, 0)
}

/// A new stream socket (TCP): its descriptor, or an error. `bind`, `set_timeout`, `read`, `write` and `close` work on it as they do on a
/// datagram socket or a file.
pub fn stream_socket() -> i64 {
    syscall(SOCKET, SOCK_STREAM, 0, 0, 0)
}

/// The socket takes connections: `backlog` of them may wait for `accept`.
pub fn listen(fd: u64, backlog: u64) -> i64 {
    syscall(LISTEN, fd, backlog, 0, 0)
}

/// Waits for a connection: its descriptor, and who is at the other end (see `address`).
pub fn accept(fd: u64) -> Result<(u64, u64), i64> {
    let mut from = 0u64;
    let result = syscall(ACCEPT, fd, &mut from as *mut u64 as u64, 0, 0);
    if result < 0 {
        Err(result)
    } else {
        Ok((result as u64, from))
    }
}

/// Makes a connection to `address` (see `address`) and waits until it is there: 0, or an error.
pub fn connect(fd: u64, address: u64) -> i64 {
    syscall(CONNECT, fd, address, 0, 0)
}

/// Writing is over: the other side reads what was sent, then sees the end; reading goes on.
pub fn shutdown(fd: u64) -> i64 {
    syscall(SHUTDOWN, fd, 1, 0, 0)
}

/// What the stack knows about this machine's place in the network (chapter 33).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NetConfig {
    pub ip: [u8; 4],
    pub netmask: [u8; 4],
    pub gateway: [u8; 4],
    /// The name server that DHCP named (0.0.0.0: none).
    pub dns: [u8; 4],
}

/// The address, the mask, the gateway and the name server of this machine.
pub fn netconfig() -> Result<NetConfig, i64> {
    let mut buffer = [0u8; 16];
    let result = syscall(NETCONFIG, buffer.as_mut_ptr() as u64, buffer.len() as u64, 0, 0);
    if result < 0 {
        return Err(result);
    }
    let part = |i: usize| [buffer[4 * i], buffer[4 * i + 1], buffer[4 * i + 2], buffer[4 * i + 3]];
    Ok(NetConfig {
        ip: part(0),
        netmask: part(1),
        gateway: part(2),
        dns: part(3),
    })
}

pub fn close(fd: u64) -> i64 {
    syscall(CLOSE, fd, 0, 0, 0)
}

/// Sends `signal` to the process `pid` - a child of the caller, or 0 for the caller itself. A signal ends the process (with
/// the status `0x200 + signal`) unless it ignores it; `SIGKILL` cannot be ignored.
pub fn kill(pid: u64, signal: u64) -> i64 {
    syscall(KILL, pid, signal, 0, 0)
}

/// The caller no longer ends by `signal` (`on` ≠ 0), or does again (0). Not for `SIGKILL`.
pub fn ignore(signal: u64, on: bool) -> i64 {
    syscall(IGNORE, signal, on as u64, 0, 0)
}

/// Waits `milliseconds` (at most a minute); an error if a signal came.
pub fn sleep(milliseconds: u64) -> i64 {
    syscall(SLEEP, milliseconds, 0, 0, 0)
}

/// Ctrl+C goes to the children of the caller (`on`) - while it waits for them - or to nobody.
pub fn foreground(on: bool) -> i64 {
    syscall(FOREGROUND, on as u64, 0, 0, 0)
}

/// Makes a pipe: the descriptors of its read end and its write end, or an error.
pub fn pipe() -> Result<(u64, u64), i64> {
    let mut fds = [0u64; 2];
    let result = syscall(PIPE, fds.as_mut_ptr() as u64, 0, 0, 0);
    if result < 0 { Err(result) } else { Ok((fds[0], fds[1])) }
}

/// A second descriptor for the same thing as `fd`: the lowest free one from 3 on.
pub fn dup(fd: u64) -> i64 {
    syscall(DUP, fd, 0, 0, 0)
}

/// Makes `new` a copy of `old` (what `new` was is closed first). With this a shell puts a pipe or a file where a program
/// expects its input (0) or output (1).
pub fn dup2(old: u64, new: u64) -> i64 {
    syscall(DUP2, old, new, 0, 0)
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

/// `stack_alloc(pages)`: the kernel maps a stack of `pages` pages (1 to 64) for a thread - zeroed, with a page *below* it that is left
/// unmapped, so that a thread that runs off the end of its stack is ended by a page fault instead of writing into whatever lies there.
/// Returns the address *above* the stack - what `thread_create` wants as its stack - or `-ENOMEM`/`-EINVAL`/`-EAGAIN`.
pub fn stack_alloc(pages: u64) -> Result<u64, i64> {
    let result = syscall(STACK_ALLOC, pages, 0, 0, 0);
    if result < 0 { Err(result) } else { Ok(result as u64) }
}

/// Gives a stack from `stack_alloc` back (`top` is what `stack_alloc` returned): its pages go, and its addresses can be handed out again.
/// Only for a stack no thread runs on any more - join the thread first. `-EINVAL` for an address that is no stack of this program or was freed.
pub fn stack_free(top: u64) -> i64 {
    syscall(STACK_FREE, top, 0, 0, 0)
}

/// The number of the calling thread (the number of the program, for its first thread).
pub fn gettid() -> u64 {
    syscall(GETTID, 0, 0, 0, 0) as u64
}

/// `futex_wait(word, expected)`: if `*word` is `expected`, sleeps until somebody calls `futex_wake` for it - returns 0. If it is
/// something else already: `-EAGAIN` (-11), at once. `-EINTR` (-4) if the program is being ended.
pub fn futex_wait(word: &core::sync::atomic::AtomicU32, expected: u32) -> i64 {
    syscall(FUTEX_WAIT, word.as_ptr() as u64, expected as u64, 0, 0)
}

/// Wakes up to `count` threads that sleep in `futex_wait` on `word`; how many it woke.
pub fn futex_wake(word: &core::sync::atomic::AtomicU32, count: u64) -> i64 {
    syscall(FUTEX_WAKE, word.as_ptr() as u64, count, 0, 0)
}

/// Where `print!` goes: descriptor 1 - the console, unless a shell made it a file or a pipe.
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
