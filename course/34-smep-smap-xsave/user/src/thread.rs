//! Threads (chapter 29): `spawn` starts a function on a new thread of the program, `join` waits for it and gets its number.
//!
//! The kernel gives a thread no stack - the program does, a piece of its own memory: a `Stack` in a `static`. (Where there is
//! no allocator, that is the simple way; Linux's `clone` does the same.) A stack belongs to one thread at a time: `spawn` takes
//! it for the rest of the program's life - a `Stack` is used for one thread only.

use crate::{THREAD_CREATE, THREAD_EXIT, THREAD_JOIN, syscall};
use core::cell::UnsafeCell;
use core::sync::atomic::{AtomicBool, Ordering};

/// Memory for the stack of one thread: `N` bytes in the program's data.
pub struct Stack<const N: usize> {
    memory: UnsafeCell<[u8; N]>,
    used: AtomicBool,
}

unsafe impl<const N: usize> Sync for Stack<N> {}

impl<const N: usize> Stack<N> {
    pub const fn new() -> Stack<N> {
        Stack {
            memory: UnsafeCell::new([0; N]),
            used: AtomicBool::new(false),
        }
    }
}

impl<const N: usize> Default for Stack<N> {
    fn default() -> Self {
        Self::new()
    }
}

/// What the new thread finds at the top of its stack: the function and its argument.
#[repr(C)]
struct Start {
    function: fn(u64) -> u64,
    argument: u64,
}

/// Where every thread starts: the kernel jumps here with RDI = the address of the `Start`.
extern "C" fn thread_main(start: *const Start) -> ! {
    let Start { function, argument } = unsafe { start.read() };
    let value = function(argument);
    thread_exit(value)
}

/// The running thread ends with `value`, which `join` returns. (From the first thread it ends the program.)
pub fn thread_exit(value: u64) -> ! {
    syscall(THREAD_EXIT, value, 0, 0, 0);
    loop {}
}

/// A thread that was started.
#[derive(Clone, Copy, Debug)]
pub struct Thread(pub u64);

/// Starts `function(argument)` on a new thread, with `stack` as its stack. The thread, or the error of the kernel (`-EAGAIN`:
/// the program has all the threads it may have). A `Stack` can be used once: `Err(-16)` (`EBUSY`) the second time.
pub fn spawn<const N: usize>(stack: &'static Stack<N>, function: fn(u64) -> u64, argument: u64) -> Result<Thread, i64> {
    if stack.used.swap(true, Ordering::SeqCst) {
        return Err(-16);
    }
    let base = stack.memory.get() as u64;
    // the `Start` at the top, 16-aligned; the thread starts as if it had been *called*: the stack pointer is 8 below a multiple of 16
    let start_at = (base + N as u64 - core::mem::size_of::<Start>() as u64) & !15;
    unsafe { (start_at as *mut Start).write(Start { function, argument }) };
    let id = syscall(
        THREAD_CREATE,
        thread_main as *const () as u64,
        start_at - 8,
        start_at,
        0,
    );
    if id < 0 {
        stack.used.store(false, Ordering::SeqCst);
        return Err(id);
    }
    Ok(Thread(id as u64))
}

impl Thread {
    /// Waits for the thread to end and returns its number (what the function returned). A thread is joined once.
    pub fn join(self) -> Result<u64, i64> {
        let result = syscall(THREAD_JOIN, self.0, 0, 0, 0);
        if result < 0 { Err(result) } else { Ok(result as u64) }
    }
}
