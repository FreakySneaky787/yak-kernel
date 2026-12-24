//! Ring 3: code that runs with the CPU's lowest privilege, and the door back into the kernel - a system call.
//!
//! The kernel runs in ring 0 and may do everything. Code in ring 3 may not use privileged instructions (`cli`,
//! `hlt`, writing CR3, port I/O: a general protection fault) and may not touch pages without the USER bit (a page
//! fault). So a broken or hostile program can only hurt itself: its fault ends it, and the kernel goes on.
//!
//! Chapter 20 ran one program at a time, machine code copied into three pages of the kernel's own page tables.
//! Since chapter 21 a program is a file - an ELF file (`elf.rs`) - and gets an address space of its own
//! (`address_space.rs`): `spawn` loads it, `Program::join` waits for it and gives its memory back. Any number of
//! programs run at once, all of them at the same virtual addresses, none of them able to see another's pages.
//! A program asks the kernel for something with `int 0x80`: the number of the call in RAX, its arguments in RDI, RSI
//! and RDX, the result back in RAX (the registers Linux uses, so the code looks familiar). Since chapter 22 the calls
//! on files live in `files.rs`.

use crate::address_space::{AddressSpace, USER_END};
use crate::elf::{self, ElfError};
use crate::fat32::FsError;
use crate::gdt::{USER_CODE_SELECTOR, USER_DATA_SELECTOR};
use crate::mem::{PAGE_SIZE, align_down, align_up};
use crate::paging::{self, Flags, MapError};
use crate::{console, demand, files, fs, futex, interrupts, process, signal, socket, stream, task, thread, uaccess};
use alloc::collections::BTreeMap;
use alloc::string::String;
use core::arch::{asm, global_asm};
use spin::Mutex;

/// The stack of a program: `STACK_PAGES` pages below `STACK_TOP`, mapped when the program starts.
const STACK_TOP: u64 = 0x7FFF_FFFF_0000;
const STACK_PAGES: u64 = 4;

/// The vector of `int 0x80`, and the system calls: their numbers, and the errors they return (as negative numbers,
/// with Linux's values: EFAULT, ENOSYS).
pub const SYSCALL_VECTOR: u8 = 0x80;
const SYS_WRITE: u64 = 1;
const SYS_EXIT: u64 = 2;
const SYS_READ: u64 = 3;
const SYS_OPEN: u64 = 4;
const SYS_CLOSE: u64 = 5;
const SYS_SEEK: u64 = 6;
const SYS_BRK: u64 = 7;
const SYS_SPAWN: u64 = 8;
const SYS_WAIT: u64 = 9;
const SYS_GETPID: u64 = 10;
const SYS_PIPE: u64 = 11;
const SYS_DUP: u64 = 12;
const SYS_DUP2: u64 = 13;
const SYS_KILL: u64 = 14;
const SYS_IGNORE: u64 = 15;
const SYS_SLEEP: u64 = 16;
const SYS_FOREGROUND: u64 = 17;
const SYS_THREAD_CREATE: u64 = 18;
const SYS_THREAD_EXIT: u64 = 19;
const SYS_THREAD_JOIN: u64 = 20;
const SYS_FUTEX_WAIT: u64 = 21;
const SYS_FUTEX_WAKE: u64 = 22;
const SYS_GETTID: u64 = 23;
const SYS_SOCKET: u64 = 24;
const SYS_BIND: u64 = 25;
const SYS_SENDTO: u64 = 26;
const SYS_RECVFROM: u64 = 27;
const SYS_SET_TIMEOUT: u64 = 28;
const SYS_CONNECT: u64 = 29;
const SYS_LISTEN: u64 = 30;
const SYS_ACCEPT: u64 = 31;
const SYS_SHUTDOWN: u64 = 32;
const SYS_NETCONFIG: u64 = 33;
const SYS_STACK_ALLOC: u64 = 34;
const SYS_STACK_FREE: u64 = 35;
const EINVAL: i64 = 22;
const NO_SUCH_CALL: u64 = -38i64 as u64;

/// How a program ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Exit {
    /// It called `exit` with this code.
    Code(u64),
    /// The CPU stopped it: a fault in ring 3.
    Killed(&'static str),
    /// A signal ended it (chapter 28): `kill`, or Ctrl+C.
    Signal(u64),
}

/// Why a program did not start. (The causes are read through `Debug`, which the compiler does not count.)
#[derive(Debug)]
#[allow(dead_code)]
pub enum SpawnError {
    /// No file system is mounted.
    NoDisk,
    /// The file could not be read.
    File(FsError),
    /// The file is no program we can load.
    Elf(ElfError),
    /// Memory ran out (or the file asked for memory it may not have).
    Memory(MapError),
    /// More than `MAX_ARGS` bytes of arguments.
    ArgumentsTooLong,
}

/// The most bytes of arguments a program gets (they are copied onto the top of its stack).
pub const MAX_ARGS: usize = 1024;

impl Exit {
    /// How a program ended as one number, for `wait` (chapter 25): the exit code of a program that called `exit` (its low
    /// 8 bits, 0-255), and for one the CPU stopped 0x100 plus the number of the exception - 0x10E for a page fault,
    /// 0x10D for a general protection fault, 0x106 for an invalid opcode, 0x100 for a division by zero. Since chapter 28 a
    /// program that a signal ended has 0x200 plus the number of the signal: 0x202 for Ctrl+C, 0x209 for `SIGKILL`.
    pub fn status(self) -> u64 {
        match self {
            Exit::Code(code) => code & 0xFF,
            Exit::Signal(signal) => 0x200 | signal,
            Exit::Killed(what) => {
                0x100
                    | match what {
                        "divide error" => 0,
                        "invalid opcode" => 6,
                        "general protection fault" => 13,
                        "page fault" => 14,
                        _ => 0xFF,
                    }
            }
        }
    }
}

impl From<ElfError> for SpawnError {
    fn from(error: ElfError) -> SpawnError {
        SpawnError::Elf(error)
    }
}

impl From<MapError> for SpawnError {
    fn from(error: MapError) -> SpawnError {
        SpawnError::Memory(error)
    }
}

/// How the programs that ended ended, by the id of their thread. A program is a thread that happens to run in ring 3;
/// `end` puts its exit here, `Program::join` takes it out.
static EXITS: Mutex<BTreeMap<task::Id, Exit>> = Mutex::new(BTreeMap::new());
/// What programs wrote - the tests read it.
pub(crate) static OUTPUT: Mutex<String> = Mutex::new(String::new());

/// A program that was started: its thread, and the address space the thread runs in.
///
/// The address space must stay alive as long as the thread runs - its frames are the program's code and stack. So
/// the only way to get rid of a `Program` is `join`, which waits for the thread to end first.
#[must_use = "a program must be joined: its memory is freed only then"]
pub struct Program {
    thread: task::Id,
    space: AddressSpace,
}

/// Starts the program in the ELF file `image`: a new address space, the file's segments and a stack in it, and a
/// thread that goes to ring 3 at the file's entry point. Returns at once; the program runs concurrently.
#[cfg(test)]
pub fn spawn(image: &[u8]) -> Result<Program, SpawnError> {
    spawn_with_args(image, &[])
}

/// The same, with arguments (chapter 25): the bytes are copied onto the top of the program's stack, and it starts with
/// their address in RDI and their number in RSI - the registers of its first argument and its second, as the program
/// `_start` would see a function call `_start(arguments, length)`.
pub fn spawn_with_args(image: &[u8], args: &[u8]) -> Result<Program, SpawnError> {
    spawn_with(image, args, None)
}

/// The same - with the descriptors 0, 1 and 2 that the program starts with (chapter 27), or `None` for the console.
pub fn spawn_with(image: &[u8], args: &[u8], standard: Option<files::Standard>) -> Result<Program, SpawnError> {
    if args.len() > MAX_ARGS {
        return Err(SpawnError::ArgumentsTooLong);
    }
    let elf = elf::parse(image)?;
    let mut space = AddressSpace::new().ok_or(MapError::OutOfFrames)?;
    // an error from here on drops `space`, which gives back what was mapped so far
    elf::load(&mut space, image, &elf)?;
    for page in 1..=STACK_PAGES {
        space.map_fresh(STACK_TOP - page * PAGE_SIZE, Flags::USER_DATA)?;
    }
    // the arguments sit at the very top of the stack, and the stack pointer is below them, still a multiple of 16
    let args_at = STACK_TOP - align_up(args.len() as u64, 16);
    space.write(args_at, args)?;
    let entry = elf.entry;
    let length = args.len() as u64;
    // the heap starts at the first page behind the last segment
    let heap = elf
        .segments
        .iter()
        .map(|s| align_up(s.vaddr + s.memsz, PAGE_SIZE))
        .max()
        .unwrap_or(PAGE_SIZE);
    let root = space.root();
    let thread = task::try_spawn_in("user", root, move || {
        demand::begin(heap); // by the program's own thread: before it is in ring 3, its heap exists
        thread::begin(root); // ... it can have threads
        signal::begin(task::current()); // ... and it can be signalled
        if let Some(standard) = standard {
            files::install(task::current(), standard); // ... and so do its descriptors
        }
        enter(entry, args_at, args_at, length)
    })
    .map_err(SpawnError::Memory)?;
    Ok(Program { thread, space })
}

impl Program {
    /// Waits until the program has ended, frees its memory and says how it ended.
    pub fn join(self) -> Exit {
        self.join_with(|_| ()).0
    }

    /// The program's number: the id of its thread (chapter 25).
    pub fn pid(&self) -> task::Id {
        self.thread
    }

    /// If the program has ended: frees its memory and says how it ended. If not: the program, to try again later.
    pub fn try_join(self) -> Result<Exit, Program> {
        if interrupts::without_interrupts(|| EXITS.lock().contains_key(&self.thread)) {
            Ok(self.join())
        } else {
            Err(self)
        }
    }

    /// The same - but when the thread is gone and nothing changes any more, there is a last look into the program's
    /// memory first (the tests read what a program left there).
    pub fn join_with<T>(self, look: impl FnOnce(&AddressSpace) -> T) -> (Exit, T) {
        task::join(self.thread);
        files::forget(self.thread); // what it left open is closed
        demand::forget(self.thread);
        process::orphan_children(self.thread); // what it started and did not wait for goes on without it
        let seen = look(&self.space);
        // the thread is off its CPU, and that CPU has loaded other tables: the address space is nobody's now
        drop(self.space);
        let exit = interrupts::without_interrupts(|| EXITS.lock().remove(&self.thread));
        (exit.expect("a program ends by exit or by a fault"), seen)
    }
}

/// Starts the program in `image` and waits until it ends.
#[cfg(test)]
pub fn run(image: &[u8]) -> Result<Exit, SpawnError> {
    Ok(spawn(image)?.join())
}

/// Reads the file at `path` from the disk and runs it.
pub fn run_file(path: &str) -> Result<Exit, SpawnError> {
    run_file_with_args(path, &[])
}

/// The same, with arguments.
pub fn run_file_with_args(path: &str, args: &[u8]) -> Result<Exit, SpawnError> {
    let image = fs::FS
        .lock()
        .as_mut()
        .ok_or(SpawnError::NoDisk)?
        .read_file(path)
        .map_err(SpawnError::File)?;
    Ok(spawn_with_args(&image, args)?.join())
}

/// Goes to ring 3: `iretq` takes RIP, CS, RFLAGS, RSP and SS from the stack, as if returning from an interrupt that
/// came from there. CS and SS with privilege level 3 make it ring 3; RFLAGS 0x202 has interrupts on, so the timer
/// can take the CPU away from the program. The registers are cleared first: they hold kernel values - except RDI and
/// RSI, which carry the program's two arguments (chapter 25).
fn enter(rip: u64, stack_top: u64, arg0: u64, arg1: u64) -> ! {
    unsafe {
        asm!(
            "push {ss}",
            "push {sp}",
            "push {flags}",
            "push {cs}",
            "push {ip}",
            "xor eax, eax", "xor ebx, ebx", "xor ecx, ecx", "xor edx, edx",
            "xor ebp, ebp",
            "xor r8d, r8d", "xor r9d, r9d", "xor r10d, r10d", "xor r11d, r11d",
            "xor r12d, r12d", "xor r13d, r13d", "xor r14d, r14d", "xor r15d, r15d",
            "iretq",
            ss = in(reg) USER_DATA_SELECTOR as u64,
            sp = in(reg) stack_top,
            flags = in(reg) 0x202u64,
            cs = in(reg) USER_CODE_SELECTOR as u64,
            ip = in(reg) rip,
            in("rdi") arg0,
            in("rsi") arg1,
            options(noreturn)
        )
    }
}

/// A new thread of a program goes to ring 3 (chapter 29): at `entry`, on the stack the program gave, with `arg` in RDI.
pub fn enter_thread(entry: u64, stack: u64, arg: u64) -> ! {
    enter(entry, stack, arg, 0)
}

/// Ends the running program: from its `exit` call, from a fault handler, from a signal. Since chapter 29 *all* its threads
/// end: this one writes down how (the first to do so wins), and each of them calls `leave`.
pub fn end(exit: Exit) -> ! {
    thread::stop(exit);
    leave()
}

/// The running thread goes, because its program ends. A thread that is not the main one just ends; the main thread waits
/// for all the others - they are off their CPUs then - and records how the program ended.
fn leave() -> ! {
    let me = task::current();
    if thread::pid() != me {
        thread::finish(0);
        task::exit()
    }
    // from the timer handler this is called with interrupts off, and the others need to run (and to be woken by them)
    unsafe { asm!("sti", options(nomem, nostack)) };
    thread::wait_until_alone(me);
    let exit = thread::exit_of(me).expect("a program ends by `stop`");
    interrupts::without_interrupts(|| EXITS.lock().insert(me, exit));
    signal::forget(me);
    // closed *now*, not when somebody waits for the program: a pipe it held would keep its reader waiting for an end
    // that has come already
    files::forget(me);
    thread::forget(me);
    task::exit()
}

/// `thread_exit(value)`: the running thread ends and leaves `value` for `thread_join`. In the main thread it is the end of the
/// program (the thread that started it has nobody to join it) with `value` as exit code.
fn thread_exit(value: u64) -> ! {
    if thread::pid() == task::current() {
        end(Exit::Code(value))
    }
    thread::finish(value);
    task::exit()
}

/// `futex_wait(address, expected)`: sleeps if the word at `address` is `expected` (chapter 29).
fn futex_wait_call(address: u64, expected: u64) -> Result<u64, i64> {
    if address % 4 != 0 {
        return Err(EINVAL);
    }
    // checked first: the page is there (or mapped now) before the futex lock is taken - a fault under the lock would take it again.
    // The word itself is read under the lock, with the door to user memory opened for that one load (chapter 34)
    if !uaccess::readable(address, 4) {
        return Err(files::EFAULT);
    }
    futex::wait(thread::pid(), address, expected as u32, || {
        uaccess::load_user_u32(address)
    })
    .map(|()| 0)
}

/// The registers as `syscall_entry` saved them, lowest address first - and above them what the CPU pushed.
#[repr(C)]
struct Registers {
    r11: u64,
    r10: u64,
    r9: u64,
    r8: u64,
    rdi: u64,
    rsi: u64,
    rdx: u64,
    rcx: u64,
    rax: u64,
    // pushed by the CPU: where the program was, and its stack
    rip: u64,
    cs: u64,
    rflags: u64,
    rsp: u64,
    ss: u64,
}

// The entry of `int 0x80`. The CPU has switched to the thread's kernel stack (RSP0 of the TSS) and pushed SS, RSP,
// RFLAGS, CS and RIP of the program. We save the registers a Rust function may change (the others it keeps itself),
// hand their address to `syscall`, which writes the result into the saved RAX, and go back with `iretq`.
// 5 + 9 values of 8 bytes: the stack is 16-byte aligned again at the `call`, as the ABI wants.
global_asm!(
    ".global syscall_entry",
    "syscall_entry:",
    "push rax", "push rcx", "push rdx", "push rsi", "push rdi", "push r8", "push r9", "push r10", "push r11",
    "mov rdi, rsp",
    "call {dispatch}",
    "pop r11", "pop r10", "pop r9", "pop r8", "pop rdi", "pop rsi", "pop rdx", "pop rcx", "pop rax",
    "iretq",
    dispatch = sym syscall,
);

unsafe extern "C" {
    pub fn syscall_entry();
}

/// One system call.
extern "C" fn syscall(registers: &mut Registers) {
    debug_assert_eq!(registers.cs & 3, 3, "only ring 3 calls int 0x80");
    // The gate is an interrupt gate: interrupts are off. A call may take long - a disk read waits for the disk's
    // interrupt - so it runs with them on, like the kernel code of any thread; the thread may even be taken off the
    // CPU in the middle of a call, and goes on later with its own kernel stack (RSP0 follows it, chapter 20).
    unsafe { asm!("sti", options(nomem, nostack)) };
    let (a, b, c, d) = (registers.rdi, registers.rsi, registers.rdx, registers.r10);
    registers.rax = match registers.rax {
        SYS_WRITE => files::to_register(files::write(a, b, c)),
        SYS_EXIT => end(Exit::Code(a)),
        SYS_READ => files::to_register(files::read(a, b, c)),
        SYS_OPEN => files::to_register(files::open(a, b, c)),
        SYS_CLOSE => files::to_register(files::close(a)),
        SYS_SEEK => files::to_register(files::seek(a, b, c)),
        SYS_BRK => files::to_register(demand::brk(a)),
        SYS_SPAWN => files::to_register(process::spawn_call(a, b, c, d)),
        SYS_WAIT => files::to_register(process::wait_call(a)),
        SYS_GETPID => thread::pid(),
        SYS_PIPE => files::to_register(files::pipe(a)),
        SYS_DUP => files::to_register(files::dup(a)),
        SYS_DUP2 => files::to_register(files::dup2(a, b)),
        SYS_KILL => files::to_register(signal::kill_call(a, b)),
        SYS_IGNORE => files::to_register(signal::ignore_call(a, b)),
        SYS_SLEEP => files::to_register(sleep_call(a)),
        SYS_FOREGROUND => files::to_register(signal::foreground_call(a)),
        SYS_THREAD_CREATE if a >= USER_END || b >= USER_END || b == 0 => files::to_register(Err(files::EFAULT)),
        SYS_THREAD_CREATE => files::to_register(thread::create(a, b, c)),
        SYS_THREAD_EXIT => thread_exit(a),
        SYS_THREAD_JOIN => files::to_register(thread::join(a)),
        SYS_FUTEX_WAIT => files::to_register(futex_wait_call(a, b)),
        SYS_FUTEX_WAKE => futex::wake(thread::pid(), a, b),
        SYS_GETTID => task::current(),
        SYS_SOCKET => files::to_register(socket::socket_call(a)),
        SYS_BIND => files::to_register(socket::bind_call(a, b)),
        SYS_SENDTO => files::to_register(socket::sendto_call(a, b, c, d)),
        SYS_RECVFROM => files::to_register(socket::recvfrom_call(a, b, c, d)),
        SYS_SET_TIMEOUT => files::to_register(socket::timeout_call(a, b)),
        SYS_CONNECT => files::to_register(files::tcp_of(a).and_then(|s| stream::connect_call(&s, b))),
        SYS_LISTEN => files::to_register(files::tcp_of(a).and_then(|s| stream::listen_call(&s, b))),
        SYS_ACCEPT => files::to_register(files::tcp_of(a).and_then(|s| stream::accept_call(&s, b))),
        SYS_SHUTDOWN => files::to_register(files::tcp_of(a).and_then(|s| stream::shutdown_call(&s, b))),
        SYS_NETCONFIG => files::to_register(socket::netconfig_call(a, b)),
        SYS_STACK_ALLOC => files::to_register(thread::stack_alloc(a)),
        SYS_STACK_FREE => files::to_register(thread::stack_free(a)),
        _ => NO_SUCH_CALL,
    };
    // the way back to ring 3: a signal that came meanwhile ends the program here, not later
    end_if_signalled();
}

/// The longest `sleep` takes: a minute (a program that asks for more gets a short sleep and asks again).
const MAX_SLEEP_MS: u64 = 60_000;

/// `sleep(milliseconds)`: waits - and gives up at once, with `EINTR`, when a signal comes. 0 when the time is over.
fn sleep_call(milliseconds: u64) -> Result<u64, i64> {
    if crate::time::sleep_ms_unless(milliseconds.min(MAX_SLEEP_MS), signal::interrupted) {
        Ok(0)
    } else {
        Err(files::EINTR)
    }
}

/// A signal is waiting for the running program: it ends - now, in its own thread. Called when a system call returns
/// and when the timer interrupts ring 3 (a program in a loop makes no system call).
pub fn end_if_signalled() {
    if thread::exiting() {
        leave(); // another thread of the program has ended it (chapter 29)
    }
    if let Some(signal) = signal::take(thread::pid()) {
        end(Exit::Signal(signal));
    }
}

/// Has the program with this pid ended? (It may not have been waited for yet.)
pub fn has_ended(pid: task::Id) -> bool {
    interrupts::without_interrupts(|| EXITS.lock().contains_key(&pid))
}

/// What programs write to the console (file descriptors 1 and 2).
pub fn console_write(bytes: &[u8]) {
    let text = String::from_utf8_lossy(bytes);
    console::_print(format_args!("{}", text));
    OUTPUT.lock().push_str(&text);
}

/// Whether the whole range lies in the lower half and on pages that allow at least `needed` - the page tables of the
/// running program decide, not the program.
pub(crate) fn range_allows(address: u64, length: u64, needed: Flags) -> bool {
    let Some(end) = address.checked_add(length) else {
        return false;
    };
    if end > USER_END {
        return false;
    }
    // the pages of the heap the program has not touched yet are no mistake: they are mapped now (chapter 23)
    demand::populate(address, length);
    let mut page = align_down(address, PAGE_SIZE);
    while page < end {
        if !paging::flags(page).is_some_and(|flags| flags.contains(needed)) {
            return false;
        }
        page += PAGE_SIZE;
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::elf::{TestSegment, build_test_elf};
    use crate::pmm;
    use alloc::vec::Vec;
    use core::sync::atomic::{AtomicU64, Ordering};

    const BAD_ADDRESS: u64 = (-files::EFAULT) as u64;

    // Machine code for the tests, assembled into the kernel. Each program expects what `image` makes of it: its
    // code at CODE, a page of data at DATA - fixed addresses, since a program has an address space of its own now.
    const CODE: u64 = 0x40_0000;
    const DATA: u64 = 0x40_1000;

    global_asm!(
        ".section .rodata.user_programs, \"a\"",
        // write "Hello from ring 3!\n", then exit(42)
        ".global user_hello, user_hello_end",
        "user_hello:",
        "mov eax, 1",
        "mov edi, 1",
        "lea rsi, [rip + 2f]",
        "mov edx, 19",
        "int 0x80",
        "mov eax, 2",
        "mov edi, 42",
        "int 0x80",
        "ud2",
        "2: .ascii \"Hello from ring 3!\\n\"",
        "user_hello_end:",
        // a privileged instruction
        ".global user_cli, user_cli_end",
        "user_cli:",
        "cli",
        "mov eax, 2",
        "xor edi, edi",
        "int 0x80",
        "user_cli_end:",
        // read a byte of the kernel
        ".global user_peek, user_peek_end",
        "user_peek:",
        "movabs rax, 0xffffffff80000000",
        "mov al, [rax]",
        "user_peek_end:",
        // write into its own code page, which is read-only
        ".global user_patch, user_patch_end",
        "user_patch:",
        "mov byte ptr [rip], 0x90",
        "user_patch_end:",
        // ask the kernel to print the kernel's memory; exit with what the call returned
        ".global user_bad_pointer, user_bad_pointer_end",
        "user_bad_pointer:",
        "mov eax, 1",
        "mov edi, 1",
        "movabs rsi, 0xffffffff80000000",
        "mov edx, 8",
        "int 0x80",
        "mov rdi, rax",
        "mov eax, 2",
        "int 0x80",
        "user_bad_pointer_end:",
        // a system call that does not exist; exit with what it returned
        ".global user_unknown, user_unknown_end",
        "user_unknown:",
        "mov eax, 99",
        "int 0x80",
        "mov rdi, rax",
        "mov eax, 2",
        "int 0x80",
        "user_unknown_end:",
        // the stack works: push 5, pop it, exit with it
        ".global user_stack, user_stack_end",
        "user_stack:",
        "push 5",
        "pop rdi",
        "mov eax, 2",
        "int 0x80",
        "user_stack_end:",
        // spin until the first byte of the data page (0x401000) is not 0, then exit(7)
        ".global user_spin, user_spin_end",
        "user_spin:",
        "2: cmp byte ptr [0x401000], 0",
        "je 2b",
        "mov eax, 2",
        "mov edi, 7",
        "int 0x80",
        "user_spin_end:",
        // write(address 0, length 0) - nothing, from nowhere; exit with what the call returned
        ".global user_null, user_null_end",
        "user_null:",
        "mov eax, 1",
        "mov edi, 1",
        "xor esi, esi",
        "xor edx, edx",
        "int 0x80",
        "mov rdi, rax",
        "mov eax, 2",
        "int 0x80",
        "user_null_end:",
        // put 1 into the first byte of the data page, spin while it is still 1, exit with what is there then
        ".global user_stamp_1, user_stamp_1_end",
        "user_stamp_1:",
        "mov byte ptr [0x401000], 1",
        "2: cmp byte ptr [0x401000], 1",
        "je 2b",
        "movzx edi, byte ptr [0x401000]",
        "mov eax, 2",
        "int 0x80",
        "user_stamp_1_end:",
        // the same with 2: the same addresses, the same code - in another address space
        ".global user_stamp_2, user_stamp_2_end",
        "user_stamp_2:",
        "mov byte ptr [0x401000], 2",
        "2: cmp byte ptr [0x401000], 2",
        "je 2b",
        "movzx edi, byte ptr [0x401000]",
        "mov eax, 2",
        "int 0x80",
        "user_stamp_2_end:",
        ".text",
    );

    /// The bytes between two labels of the `global_asm!` above.
    macro_rules! program {
        ($start:ident, $end:ident) => {{
            unsafe extern "C" {
                static $start: u8;
                static $end: u8;
            }
            let start = &raw const $start as usize;
            let end = &raw const $end as usize;
            unsafe { core::slice::from_raw_parts(start as *const u8, end - start) }
        }};
    }

    /// An ELF file around `code`: the code (readable, executable) at CODE, a page of zeros (readable, writable) at
    /// DATA.
    fn image(code: &[u8]) -> Vec<u8> {
        build_test_elf(
            CODE,
            &[
                TestSegment {
                    vaddr: CODE,
                    flags: 5,
                    bytes: code,
                    memsz: code.len() as u64,
                },
                TestSegment {
                    vaddr: DATA,
                    flags: 6,
                    bytes: &[],
                    memsz: PAGE_SIZE,
                },
            ],
        )
    }

    fn run_code(code: &[u8]) -> Exit {
        run(&image(code)).expect("a program that starts")
    }

    #[test_case]
    fn a_program_writes_and_exits() {
        OUTPUT.lock().clear();
        assert_eq!(run_code(program!(user_hello, user_hello_end)), Exit::Code(42));
        assert_eq!(*OUTPUT.lock(), "Hello from ring 3!\n");
    }

    #[test_case]
    fn writing_nothing_is_fine_whatever_the_address() {
        // an empty range is nobody's memory: the address is never looked at (bug #12 of the reference kernel - a
        // slice of length 0 from a null pointer is already undefined behaviour, and the debug build panics)
        assert_eq!(run_code(program!(user_null, user_null_end)), Exit::Code(0));
        assert!(uaccess::readable(0, 0));
        assert!(uaccess::readable(u64::MAX, 0));
    }

    #[test_case]
    fn a_program_has_a_stack() {
        assert_eq!(run_code(program!(user_stack, user_stack_end)), Exit::Code(5));
    }

    #[test_case]
    fn privileged_instructions_end_the_program() {
        assert_eq!(
            run_code(program!(user_cli, user_cli_end)),
            Exit::Killed("general protection fault")
        );
    }

    #[test_case]
    fn kernel_memory_is_out_of_reach() {
        assert_eq!(run_code(program!(user_peek, user_peek_end)), Exit::Killed("page fault"));
        assert_eq!(
            run_code(program!(user_patch, user_patch_end)),
            Exit::Killed("page fault")
        );
    }

    #[test_case]
    fn system_calls_check_what_they_get() {
        assert_eq!(
            run_code(program!(user_bad_pointer, user_bad_pointer_end)),
            Exit::Code(BAD_ADDRESS)
        );
        assert_eq!(
            run_code(program!(user_unknown, user_unknown_end)),
            Exit::Code(NO_SUCH_CALL)
        );
    }

    #[test_case]
    fn the_checks_of_uaccess_look_at_the_tables_of_the_running_thread() {
        // the checks of `uaccess::readable` read the page tables in use: so look from a thread that runs on those of a
        // program (a kernel thread - it only borrows the program's address space)
        let mut space = AddressSpace::new().unwrap();
        space.map_fresh(CODE, Flags::USER_CODE).unwrap();
        space.map_fresh(DATA, Flags::DATA).unwrap(); // a page the kernel may use, but the program may not
        let probe = task::spawn_in("probe", space.root(), || {
            assert!(uaccess::readable(CODE, 16));
            assert!(
                !uaccess::readable(CODE, PAGE_SIZE + 1),
                "runs into a page without the USER bit"
            );
            assert!(!uaccess::readable(DATA, 1), "no USER bit");
            assert!(!uaccess::readable(USER_END - 8, 16), "past the lower half");
            assert!(!uaccess::readable(u64::MAX - 4, 8), "wraps around");
            assert!(!uaccess::readable(0x1000, 8), "not mapped");
            assert!(!uaccess::readable(0xFFFF_FFFF_8000_0000, 8), "the kernel");
        });
        task::join(probe);
        drop(space);
    }

    #[test_case]
    fn the_timer_takes_the_cpu_away_from_ring_3() {
        // a program that never gives up the CPU - with KERNEL_SMP=1 this thread still runs because the timer
        // interrupts ring 3
        let mut program = spawn(&image(program!(user_spin, user_spin_end))).unwrap();
        crate::time::sleep_ms(50);
        let ended = interrupts::without_interrupts(|| EXITS.lock().contains_key(&program.thread));
        assert!(!ended, "the program spins");
        program.space.write(DATA, &[1]).unwrap(); // let it end
        assert_eq!(program.join(), Exit::Code(7));
    }

    #[test_case]
    fn each_cpu_switches_to_the_thread_s_own_kernel_stack() {
        // RSP0 is the stack of the thread that runs - this one, the test thread is main, which has no stack of its
        // own; so look from a new thread
        let thread = task::spawn("rsp0", || {
            let rsp0 = interrupts::without_interrupts(crate::gdt::kernel_stack);
            let here: u64;
            unsafe { asm!("mov {}, rsp", out(reg) here, options(nomem, nostack, preserves_flags)) };
            assert!(
                rsp0 > here && rsp0 - here < 8 * PAGE_SIZE,
                "rsp0 {:#x}, rsp {:#x}",
                rsp0,
                here
            );
        });
        task::join(thread);
    }

    /// Waits until the byte at `DATA` of the program's address space is `value` - the program has started.
    fn wait_for_byte(program: &Program, value: u8) {
        let mut byte = [0];
        loop {
            program.space.read(DATA, &mut byte).unwrap();
            if byte[0] == value {
                return;
            }
            crate::time::sleep_ms(1);
        }
    }

    #[test_case]
    fn two_programs_use_the_same_addresses_without_meeting() {
        // both programs have their code at 0x400000 and their data at 0x401000 and write their own number into the
        // first byte of it. If they shared the page, the one that wrote last would be what both of them find.
        let mut one = spawn(&image(program!(user_stamp_1, user_stamp_1_end))).unwrap();
        let mut two = spawn(&image(program!(user_stamp_2, user_stamp_2_end))).unwrap();
        wait_for_byte(&one, 1);
        wait_for_byte(&two, 2);
        assert_ne!(
            paging::translate_in(one.space.root(), DATA),
            paging::translate_in(two.space.root(), DATA)
        );
        // each program leaves its loop when its own byte changes - and exits with what is there
        one.space.write(DATA, &[10]).unwrap();
        two.space.write(DATA, &[20]).unwrap();
        assert_eq!((one.join(), two.join()), (Exit::Code(10), Exit::Code(20)));
    }

    #[test_case]
    fn a_program_comes_from_a_file() {
        // /bin/hello is made by `as` and `ld` from programs/hello.S, and copied to the disk by mkdisk.sh
        OUTPUT.lock().clear();
        assert_eq!(run_file("/bin/hello").unwrap(), Exit::Code(42));
        assert_eq!(*OUTPUT.lock(), "Hello from ring 3!\n");
        assert_eq!(run_file("/bin/cli").unwrap(), Exit::Killed("general protection fault"));
        // not every file is a program
        assert!(matches!(
            run_file("/hello.txt"),
            Err(SpawnError::Elf(ElfError::TooShort))
        ));
        assert!(matches!(run_file("/big.bin"), Err(SpawnError::Elf(ElfError::BadMagic))));
        assert!(matches!(run_file("/nothing"), Err(SpawnError::File(_))));
        assert!(matches!(run_file("/bin"), Err(SpawnError::File(_))));
    }

    #[test_case]
    fn the_shell_starts_programs_and_says_how_they_ended() {
        // chapter 26: /bin/sh is a Rust program (user/src/bin/sh.rs); the "user" types, it reads the lines with read(0)
        OUTPUT.lock().clear();
        let free = pmm::free_frames();
        crate::keyboard::type_text("echo hi there\ncli\nnope\n/bin/hello\nexit 7\n");
        assert_eq!(
            run_file("/bin/sh").unwrap(),
            Exit::Code(7),
            "exit 7 ends the shell with 7"
        );
        let shown = OUTPUT.lock().clone();
        let expected = "sh> echo hi there\nhi there[exit 8]\n\
                        sh> cli\n[ended by the CPU: general protection fault (13)]\n\
                        sh> nope\nsh: nope: no such program\n\
                        sh> /bin/hello\nHello from ring 3!\n[exit 42]\n\
                        sh> exit 7\n";
        assert_eq!(shown, expected);
        assert_eq!(
            pmm::free_frames(),
            free,
            "the shell and its four children gave all their memory back"
        );
    }

    #[test_case]
    fn the_shell_ends_with_exit_and_keeps_quotes_together() {
        OUTPUT.lock().clear();
        // "a  b" is one word, with the two spaces; an open quote is an error, not a command; `exit` alone ends with 0
        crate::keyboard::type_text("echo \"a  b\" c\necho \"x\nexit\n");
        assert_eq!(run_file("/bin/sh").unwrap(), Exit::Code(0));
        let expected = "sh> echo \"a  b\" c\na  b c[exit 6]\n\
                        sh> echo \"x\nsh: a quote is not closed\n\
                        sh> exit\n";
        assert_eq!(*OUTPUT.lock(), expected);
    }

    #[test_case]
    fn the_shell_connects_programs_with_pipes_and_files() {
        // chapter 27: `|`, `<`, `>`; the shell's own descriptors are back after every line, or the prompt would not work
        OUTPUT.lock().clear();
        let free = pmm::free_frames();
        // the lines are longer than the keyboard's buffer: the shell is started first and reads while they are typed
        let image = fs::FS.lock().as_mut().unwrap().read_file("/bin/sh").unwrap();
        let shell = spawn(&image).unwrap();
        crate::keyboard::type_text(
            "count 3 | upper | wc\nwc < /hello.txt\ncount 2 > /two.txt\nwc < /two.txt\ncount 2 >> /two.txt\nwc < /two.txt\n\
             echo a | nope\n| wc\necho \"|\" x\nwc < /nothing\nwc <\ncount 3000 | wc\nexit\n",
        );
        assert_eq!(shell.join(), Exit::Code(0));
        let expected = "sh> count 3 | upper | wc\n3 3 6\n\
                        sh> wc < /hello.txt\n1 4 21\n\
                        sh> count 2 > /two.txt\n\
                        sh> wc < /two.txt\n2 2 4\n\
                        sh> count 2 >> /two.txt\n\
                        sh> wc < /two.txt\n4 4 8\n\
                        sh> echo a | nope\nsh: nope: no such program\n[exit 1]\n\
                        sh> | wc\nsh: nothing to the left of |\n\
                        sh> echo \"|\" x\n| x[exit 3]\n\
                        sh> wc < /nothing\nsh: /nothing: no such file\n\
                        sh> wc <\nsh: a file name is missing\n\
                        sh> count 3000 | wc\n3000 3000 13893\n\
                        sh> exit\n";
        assert_eq!(*OUTPUT.lock(), expected);
        assert_eq!(
            pmm::free_frames(),
            free,
            "the shell and all its children gave their memory back"
        );
        assert_eq!(crate::files::tables(), 0);
    }

    /// Waits until `condition` holds (or a few seconds are over).
    fn wait_until(what: &str, condition: impl Fn() -> bool) {
        for _ in 0..400 {
            if condition() {
                return;
            }
            crate::time::sleep_ms(10);
        }
        panic!(
            "waited for: {} (children, orphans: {:?}, foreground: {})",
            what,
            process::counts(),
            crate::signal::foreground()
        );
    }

    #[test_case]
    fn ctrl_c_ends_the_programs_of_the_line_and_not_the_shell() {
        // chapter 28: `count` writes for ever into a pipe that `wc` empties; the shell waits for both
        OUTPUT.lock().clear();
        let free = pmm::free_frames();
        let image = fs::FS.lock().as_mut().unwrap().read_file("/bin/sh").unwrap();
        let shell = spawn(&image).unwrap();
        let shell_pid = shell.pid();
        crate::keyboard::type_text("count 1000000000 | wc\n");
        // both programs are children of the shell, and the shell has said that it waits for them
        wait_until("two children and a foreground", || {
            process::counts().0 == 2 && crate::signal::foreground() == shell_pid
        });
        crate::time::sleep_ms(100); // let them run for a while: the pipe is full, `count` waits for `wc`
        crate::keyboard::press_ctrl_c();
        wait_until("the shell to say how they ended", || {
            OUTPUT.lock().matches("interrupt").count() == 2
        });
        crate::keyboard::type_text("echo alive\nexit\n");
        assert_eq!(shell.join(), Exit::Code(0), "the shell was not hit");
        let expected = "sh> count 1000000000 | wc\n\
                        [ended by a signal: interrupt (2)]\n[ended by a signal: interrupt (2)]\n\
                        sh> echo alive\nalive[exit 5]\n\
                        sh> exit\n";
        assert_eq!(*OUTPUT.lock(), expected);
        assert_eq!(pmm::free_frames(), free, "everything was given back");
        assert_eq!(
            (crate::files::tables(), crate::signal::states(), process::counts()),
            (0, 0, (0, 0))
        );
    }

    #[test_case]
    fn ctrl_c_at_the_prompt_does_nothing() {
        OUTPUT.lock().clear();
        let image = fs::FS.lock().as_mut().unwrap().read_file("/bin/sh").unwrap();
        let shell = spawn(&image).unwrap();
        wait_until("the prompt", || OUTPUT.lock().ends_with("sh> "));
        crate::keyboard::press_ctrl_c(); // nobody is the foreground: the shell would have to be the one hit
        crate::keyboard::type_text("echo ok\nexit\n");
        assert_eq!(shell.join(), Exit::Code(0));
        assert_eq!(*OUTPUT.lock(), "sh> echo ok\nok[exit 2]\nsh> exit\n");
    }

    #[test_case]
    fn a_program_that_a_signal_ended_is_reported_by_the_shell() {
        // `killer` starts `spin`, signals it and waits - and `stubborn` that ignores SIGTERM and has to get SIGKILL
        OUTPUT.lock().clear();
        let image = fs::FS.lock().as_mut().unwrap().read_file("/bin/sh").unwrap();
        let shell = spawn(&image).unwrap();
        crate::keyboard::type_text("killer\nkiller stubborn\nexit\n");
        assert_eq!(shell.join(), Exit::Code(0));
        let expected = "sh> killer\n\
                        spin: running - Ctrl+C ends it\n\
                        killer: signal 15 to spin\n\
                        killer: and, to be sure, signal 9 to spin\n\
                        killer: spin ended by signal 15\n\
                        sh> killer stubborn\n\
                        killer: signal 15 to stubborn\n\
                        killer: and, to be sure, signal 9 to stubborn\n\
                        killer: stubborn ended by signal 9\n\
                        sh> exit\n";
        assert_eq!(*OUTPUT.lock(), expected);
    }

    #[test_case]
    fn a_program_that_a_signal_ended_is_reported_with_its_number() {
        assert_eq!(Exit::Signal(2).status(), 0x202);
        assert_eq!(Exit::Signal(9).status(), 0x209);
    }

    #[test_case]
    fn a_program_that_cannot_start_leaves_nothing_behind() {
        let free = pmm::free_frames();
        assert!(matches!(
            spawn(b"not an ELF file, but long enough to be looked at ..."),
            Err(SpawnError::Elf(_))
        ));
        // two segments on one page: parsed fine, then the second cannot be mapped
        let two_on_a_page = build_test_elf(
            CODE,
            &[
                TestSegment {
                    vaddr: CODE,
                    flags: 5,
                    bytes: b"\xC3",
                    memsz: 1,
                },
                TestSegment {
                    vaddr: CODE + 0x100,
                    flags: 6,
                    bytes: b"x",
                    memsz: 1,
                },
            ],
        );
        assert!(matches!(
            spawn(&two_on_a_page),
            Err(SpawnError::Memory(MapError::AlreadyMapped))
        ));
        assert_eq!(pmm::free_frames(), free);
    }

    #[test_case]
    fn programs_give_their_memory_back() {
        let hello = image(program!(user_hello, user_hello_end));
        for _ in 0..2 {
            run(&hello).unwrap(); // warm up: the heap grows once, the first thread stacks are made
        }
        let free = pmm::free_frames();
        for _ in 0..10 {
            run(&hello).unwrap();
        }
        // a program takes about 13 frames (code, data, 4 stack pages, 7 tables) - ten of them would be 130. What may
        // be missing is the stack of the last thread, which is freed when the next one starts
        let lost = free.saturating_sub(pmm::free_frames());
        assert!(lost <= 16, "{} frames lost", lost);
    }

    #[test_case]
    fn the_tables_in_use_are_the_kernels_again_after_a_program() {
        let before = paging::read_cr3();
        run_code(program!(user_stack, user_stack_end));
        assert_eq!(paging::read_cr3(), before);
        assert_eq!(before, paging::kernel_root());
    }

    #[test_case]
    fn threads_of_programs_and_of_the_kernel_interleave() {
        // programs and kernel threads in one run queue: the switch between tables does not lose anyone
        static COUNT: AtomicU64 = AtomicU64::new(0);
        let programs: Vec<Program> = (0..4)
            .map(|_| spawn(&image(program!(user_stack, user_stack_end))).unwrap())
            .collect();
        let threads: Vec<task::Id> = (0..4)
            .map(|_| {
                task::spawn("counter", || {
                    COUNT.fetch_add(1, Ordering::SeqCst);
                })
            })
            .collect();
        for program in programs {
            assert_eq!(program.join(), Exit::Code(5));
        }
        for thread in threads {
            task::join(thread);
        }
        assert_eq!(COUNT.load(Ordering::SeqCst), 4);
    }

    // ---- chapter 35: stacks with a guard page, and the break that moves down while another thread reads

    #[test_case]
    fn a_thread_that_runs_off_its_stack_hits_the_guard_page_and_the_program_ends() {
        let free = pmm::free_frames();
        assert_eq!(run_file("/bin/stackguard").unwrap(), Exit::Killed("page fault"));
        assert_eq!(
            pmm::free_frames(),
            free,
            "the stack, the program, its tables: everything is back"
        );
    }

    #[test_case]
    fn stacks_asked_for_and_given_back_come_back_at_the_same_address_zeroed() {
        let free = pmm::free_frames();
        assert_eq!(run_file("/bin/stackcycle").unwrap(), Exit::Code(0));
        assert_eq!(pmm::free_frames(), free);
    }

    #[test_case]
    fn a_page_the_break_took_away_is_gone_for_a_thread_on_another_cpu_too() {
        // the reader thread spins on a heap page; the main thread moves the break below it. The reader must get the page fault -
        // if its CPU still held the old translation, it would read the given-back frame for ever and this test would time out
        let free = pmm::free_frames();
        for _ in 0..20 {
            assert_eq!(run_file("/bin/brkrace").unwrap(), Exit::Killed("page fault"));
        }
        assert_eq!(pmm::free_frames(), free);
    }
}
