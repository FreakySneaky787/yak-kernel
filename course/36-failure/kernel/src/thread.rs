//! Threads (chapter 29): several threads of control in one program, in one address space.
//!
//! Until now a program *was* one kernel thread: the id of that thread was its pid, and everything the kernel knew about the
//! program - open files, heap, signals, children - hung on that id. A **thread** of a program is another kernel thread
//! that runs on the *same page tables*: it sees the same code, the same heap, the same globals - and has a stack and
//! registers of its own. So the program's first thread, the **main thread**, keeps being the program's pid, and every
//! other thread of the program is *mapped to it*: `pid()` answers, for the running thread, the id of the program it
//! belongs to. The places that used `task::current()` for "this program's table" ask `pid()` now.
//!
//! What the kernel does *not* do: it does not allocate a stack for a thread. The program gives one (`thread_create(entry,
//! stack, arg)`, like `clone(2)` in Linux): a piece of its own memory. That is what keeps the address space owned by one
//! `Program`, as since chapter 21.
//!
//! **The program ends as a whole.** `exit` from any thread, a fault in any thread, a signal for the program: the whole
//! program ends, with that exit. The thread that causes it writes the exit down (`stop`) - the first one wins - and wakes all
//! the others; each of them ends at the next moment at which the kernel can end it (the same moments as for a signal,
//! chapter 28: the end of a system call, a timer tick in ring 3, a blocking call that gives up). The main thread waits for all the
//! others to be gone *and off their CPUs* before it records the exit - only then does `Program::join` free the address space.
//! A thread that ends by itself (`thread_exit`) leaves a number for `thread_join`.
//!
//! The lock of the table is held with interrupts off, and never while the kernel reads the program's memory (a page fault
//! would take the lock again).

use crate::mem::{PAGE_SIZE, PhysAddr};
use crate::paging::{self, Flags};
use crate::pmm;
use crate::user::Exit;
use crate::{interrupts, task};
use alloc::collections::BTreeMap;
use alloc::vec::Vec;
use spin::Mutex;

/// The program a thread belongs to: the id of its main thread.
pub type Pid = task::Id;

/// How many threads a program may have, ended ones that nobody has joined included (like zombies, they wait for `join`).
pub const MAX_THREADS: usize = 16;

const ESRCH: i64 = 3;
const ENOMEM: i64 = 12;
const EINVAL: i64 = 22;
const EINTR: i64 = 4;
const EAGAIN: i64 = 11;
const EDEADLK: i64 = 35;

/// One thread besides the main thread: its id, and the number it ended with (`None`: it runs).
struct Thread {
    id: task::Id,
    result: Option<u64>,
}

/// Where the stacks that the kernel gives to threads lie (chapter 35): below the 128 TiB line, far from the heap (which starts behind the image)
/// and from the stack of the main thread (just below 0x7FFF_FFFF_0000). Each stack has an unmapped *guard page* below it.
pub const STACK_AREA: u64 = 0x7F00_0000_0000;
/// The most pages one stack may have, and how many stacks (in use or given back) a program may have.
pub const MAX_STACK_PAGES: u64 = 64;
const MAX_STACKS: usize = 2 * MAX_THREADS;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum StackState {
    InUse,
    /// Being taken out of the tables; its addresses are not for sale until every CPU has forgotten them.
    Freeing,
    Free,
}

/// A stack the kernel made for a thread: the guard page is the lowest address, the stack's `pages` lie above it.
struct UserStack {
    guard: u64,
    pages: u64,
    state: StackState,
}

impl UserStack {
    fn top(&self) -> u64 {
        self.guard + (self.pages + 1) * PAGE_SIZE
    }
}

struct Process {
    /// The page tables of the program: its threads run on them.
    root: PhysAddr,
    /// The stacks the program asked the kernel for (`stack_alloc`).
    stacks: Vec<UserStack>,
    threads: Vec<Thread>,
    /// How many of `threads` have not ended.
    live: usize,
    /// Set by the first thread that ends the program; from then on every thread ends at its next chance.
    exit: Option<Exit>,
}

struct Table {
    /// Every thread that is not a main thread -> its program.
    pid_of: BTreeMap<task::Id, Pid>,
    processes: BTreeMap<Pid, Process>,
}

static TABLE: Mutex<Table> = Mutex::new(Table {
    pid_of: BTreeMap::new(),
    processes: BTreeMap::new(),
});

/// For the tests: were interrupts ever on while `TABLE` was locked?
#[cfg(test)]
static INTERRUPTS_ON_WITH_LOCK: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);

fn with_table<T>(f: impl FnOnce(&mut Table) -> T) -> T {
    interrupts::without_interrupts(|| {
        let mut table = TABLE.lock();
        #[cfg(test)]
        INTERRUPTS_ON_WITH_LOCK.fetch_or(interrupts::enabled(), core::sync::atomic::Ordering::SeqCst);
        f(&mut table)
    })
}

/// Joins wait for this event (and the main thread, which waits for the others to be gone).
fn event(pid: Pid) -> task::Wait {
    task::Wait::Event((3 << 48) | pid)
}

/// The program the running thread belongs to - a thread that is nobody's thread (a kernel thread) is its own program.
pub fn pid() -> Pid {
    pid_of(task::current())
}

pub fn pid_of(thread: task::Id) -> Pid {
    with_table(|table| table.pid_of.get(&thread).copied().unwrap_or(thread))
}

/// The running thread is the main thread of a new program that runs on the page tables at `root`.
pub fn begin(root: PhysAddr) {
    let me = task::current();
    with_table(|table| {
        table.processes.insert(
            me,
            Process {
                root,
                stacks: Vec::new(),
                threads: Vec::new(),
                live: 0,
                exit: None,
            },
        )
    });
}

/// The program is over: its entry goes.
pub fn forget(pid: Pid) {
    with_table(|table| {
        table.processes.remove(&pid);
        table.pid_of.retain(|_, program| *program != pid);
    });
}

/// Has the program the running thread belongs to been ended by one of its threads? Blocking calls ask this, like they ask
/// for a signal.
pub fn exiting() -> bool {
    let me = task::current();
    with_table(|table| {
        let pid = table.pid_of.get(&me).copied().unwrap_or(me);
        table.processes.get(&pid).is_some_and(|process| process.exit.is_some())
    })
}

/// The program ends with `exit` - unless a thread has said so before - and every thread of it is woken.
pub fn stop(exit: Exit) {
    let me = task::current();
    with_table(|table| {
        let pid = table.pid_of.get(&me).copied().unwrap_or(me);
        if let Some(process) = table.processes.get_mut(&pid) {
            process.exit.get_or_insert(exit);
            task::wake_thread(pid);
            for thread in &process.threads {
                task::wake_thread(thread.id);
            }
        }
    });
}

/// Wakes every thread of the program `pid` that is blocked (a signal came for it).
pub fn wake_all(pid: Pid) {
    with_table(|table| {
        task::wake_thread(pid);
        if let Some(process) = table.processes.get(&pid) {
            for thread in &process.threads {
                task::wake_thread(thread.id);
            }
        }
    });
}

/// How the program ends - once a thread has said so.
pub fn exit_of(pid: Pid) -> Option<Exit> {
    with_table(|table| table.processes.get(&pid)?.exit)
}

/// `thread_create(entry, stack, arg)`: a new thread of the running program, which starts in ring 3 at `entry` with
/// RSP = `stack` and `arg` in RDI. Returns its id. `EAGAIN` if the program has `MAX_THREADS` already or is ending.
pub fn create(entry: u64, stack: u64, arg: u64) -> Result<u64, i64> {
    let pid = pid();
    with_table(|table| {
        let Table { pid_of, processes } = table;
        let process = processes.get_mut(&pid).ok_or(ESRCH)?;
        if process.exit.is_some() || process.threads.len() >= MAX_THREADS {
            return Err(EAGAIN);
        }
        // the lock is held while the thread is made: it cannot ask `pid()` before it is in the table
        let id = task::try_spawn_in("thread", process.root, move || {
            crate::user::enter_thread(entry, stack, arg)
        })
        .map_err(|_| ENOMEM)?;
        process.threads.push(Thread { id, result: None });
        process.live += 1;
        pid_of.insert(id, pid);
        Ok(id)
    })
}

/// `stack_alloc(pages)`: a stack of `pages` pages for a thread of the running program, with an unmapped guard page below it - the address *above*
/// the stack, what `thread_create` takes. A stack that was given back, with the same size, is used first. The memory is zeroed (new frames).
pub fn stack_alloc(pages: u64) -> Result<u64, i64> {
    if pages == 0 || pages > MAX_STACK_PAGES {
        return Err(EINVAL);
    }
    let pid = pid();
    let guard = with_table(|table| -> Result<u64, i64> {
        let process = table.processes.get_mut(&pid).ok_or(ESRCH)?;
        if process.exit.is_some() {
            return Err(EAGAIN);
        }
        if let Some(stack) = process
            .stacks
            .iter_mut()
            .find(|stack| stack.state == StackState::Free && stack.pages == pages)
        {
            stack.state = StackState::InUse;
            return Ok(stack.guard);
        }
        if process.stacks.len() >= MAX_STACKS {
            return Err(ENOMEM);
        }
        let guard = process
            .stacks
            .iter()
            .map(|stack| stack.top())
            .max()
            .unwrap_or(STACK_AREA);
        process.stacks.push(UserStack {
            guard,
            pages,
            state: StackState::InUse,
        });
        Ok(guard)
    })?;
    // the pages are mapped outside the lock (this thread runs on the program's tables): a page that was not there needs no shootdown
    for page in 1..=pages {
        let address = guard + page * PAGE_SIZE;
        let mapped = pmm::alloc_frame_zeroed().and_then(|frame| match paging::map(address, frame, Flags::USER_DATA) {
            Ok(()) => Some(()),
            Err(_) => {
                pmm::free_frame(frame);
                None
            }
        });
        if mapped.is_none() {
            // nobody has seen these pages: back they go, with nothing to forget
            for done in 1..page {
                if let Some(frame) = paging::unmap(guard + done * PAGE_SIZE) {
                    pmm::free_frame(frame);
                }
            }
            set_stack_state(pid, guard, StackState::Free);
            return Err(ENOMEM);
        }
    }
    Ok(guard + (pages + 1) * PAGE_SIZE)
}

/// `stack_free(top)`: takes the stack whose top is `top` out of the program: the pages, and the page tables they leave empty, are given back after
/// every CPU has forgotten them (`paging::release`); the addresses can then be handed out again. `EINVAL` for an address that is no stack of this
/// program or one that is not in use. The kernel does not know whether a thread still runs on it: that thread's next push is a page fault,
/// and the program ends - its own doing.
pub fn stack_free(top: u64) -> Result<u64, i64> {
    let pid = pid();
    let (guard, pages) = with_table(|table| {
        let process = table.processes.get_mut(&pid).ok_or(ESRCH)?;
        let stack = process
            .stacks
            .iter_mut()
            .find(|stack| stack.top() == top && stack.state == StackState::InUse)
            .ok_or(EINVAL)?;
        stack.state = StackState::Freeing;
        Ok::<(u64, u64), i64>((stack.guard, stack.pages))
    })?;
    paging::release(guard + PAGE_SIZE, top);
    let _ = pages;
    set_stack_state(pid, guard, StackState::Free);
    Ok(0)
}

fn set_stack_state(pid: Pid, guard: u64, state: StackState) {
    with_table(|table| {
        if let Some(stack) = table
            .processes
            .get_mut(&pid)
            .and_then(|process| process.stacks.iter_mut().find(|stack| stack.guard == guard))
        {
            stack.state = state;
        }
    });
}

/// The running thread has ended, with `value`: joiners and the main thread are woken. (It is off its CPU a little later; whoever
/// needs that - the main thread, before the address space goes - calls `task::join`.)
pub fn finish(value: u64) {
    let me = task::current();
    let pid = pid();
    with_table(|table| {
        if let Some(thread) = table
            .processes
            .get_mut(&pid)
            .and_then(|process| process.threads.iter_mut().find(|thread| thread.id == me))
        {
            thread.result = Some(value);
            if let Some(process) = table.processes.get_mut(&pid) {
                process.live -= 1;
            }
        }
    });
    task::wake(event(pid));
}

/// `thread_join(thread)`: waits until the thread has ended and returns its number. A thread can be joined once; `ESRCH` for
/// one that is none of this program's (or has been joined), `EDEADLK` for the caller itself, `EINTR` if the program ends.
pub fn join(thread: u64) -> Result<u64, i64> {
    let me = task::current();
    if thread == me {
        return Err(EDEADLK);
    }
    let pid = pid();
    let value = task::wait_for(event(pid), || {
        with_table(|table| {
            let Some(process) = table.processes.get_mut(&pid) else {
                return Some(Err(ESRCH));
            };
            let Some(at) = process.threads.iter().position(|t| t.id == thread) else {
                return Some(Err(ESRCH));
            };
            if let Some(value) = process.threads[at].result {
                process.threads.remove(at);
                Some(Ok(value))
            } else if process.exit.is_some() {
                Some(Err(EINTR))
            } else {
                None
            }
        })
    });
    if value.is_ok() {
        task::join(thread); // off its CPU: its stack can go
    }
    value
}

/// The main thread of `pid` waits until every other thread of the program has ended and is off its CPU.
pub fn wait_until_alone(pid: Pid) {
    task::wait_for(event(pid), || {
        with_table(|table| {
            table
                .processes
                .get(&pid)
                .is_none_or(|process| process.live == 0)
                .then_some(())
        })
    });
    let ids: Vec<task::Id> = with_table(|table| {
        table
            .processes
            .get(&pid)
            .map(|process| process.threads.iter().map(|thread| thread.id).collect())
            .unwrap_or_default()
    });
    for id in ids {
        task::join(id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::sync::atomic::Ordering;

    // ---- the programs: `/bin/threads MODE` (user/src/bin/threads.rs)

    use crate::user::OUTPUT;
    use crate::{files, futex, pmm, process, signal};
    use alloc::string::String;

    /// Starts `/bin/threads mode`, waits for it, and says what it wrote and how it ended.
    fn run(mode: &str) -> (String, u64) {
        OUTPUT.lock().clear();
        let pid = process::spawn(task::current(), "/bin/threads", mode.as_bytes()).unwrap();
        let status = process::wait(task::current(), pid).unwrap();
        (OUTPUT.lock().clone(), status)
    }

    /// Nothing of a program is left: not a thread, not a sleeper, not a table.
    fn assert_clean(frames: usize) {
        assert_eq!(pmm::free_frames(), frames, "the program gave its memory back");
        assert_eq!(
            with_table(|t| (t.processes.len(), t.pid_of.len())),
            (0, 0),
            "no program, no thread"
        );
        assert_eq!(futex::sleepers(), 0);
        // no thread of the program runs any more: `wait` returns when all of them are off their CPUs, not before
        let running: alloc::vec::Vec<_> = task::list()
            .into_iter()
            .filter(|t| (t.1 == "thread" || t.1 == "user") && !(t.2 == task::State::Dead && t.3.is_none()))
            .collect();
        assert!(
            running.is_empty(),
            "threads of the program are still there: {:?}",
            running
        );
        assert_eq!((files::tables(), signal::states(), process::counts()), (0, 0, (0, 0)));
    }

    #[test_case]
    fn four_threads_count_to_four_hundred_thousand_under_a_mutex() {
        let frames = pmm::free_frames();
        let (output, status) = run("count");
        assert_eq!(output, "threads: 4 x 100000 = 400000\n");
        assert_eq!(status, 0);
        assert_clean(frames);
    }

    #[test_case]
    fn without_the_mutex_the_threads_do_not_count_right_but_the_program_ends() {
        let frames = pmm::free_frames();
        let (output, status) = run("racy");
        // the number is not fixed - that is the point; it is at most the right one
        let total: u64 = output.trim().rsplit(' ').next().unwrap().parse().unwrap();
        crate::println!("[racy: {} of 400000] ", total);
        assert!(output.starts_with("threads: without a lock 4 x 100000 = ") && total <= 400_000);
        assert_eq!(status, 0);
        assert_clean(frames);
    }

    #[test_case]
    fn join_gives_the_number_of_the_thread_once() {
        let frames = pmm::free_frames();
        let (output, status) = run("join");
        assert_eq!(
            output,
            "threads: joined Ok(30) Ok(20) Ok(10)\n\
             threads: joined again Err(-3)\n\
             threads: joined myself Err(-35)\n"
        );
        assert_eq!(status, 0);
        assert_clean(frames);
    }

    #[test_case]
    fn exit_in_a_thread_ends_the_whole_program() {
        let frames = pmm::free_frames();
        let (output, status) = run("exit");
        assert_eq!(
            output, "",
            "the first thread was woken from its sleep and ended, not told to go on"
        );
        assert_eq!(status, 7);
        assert_clean(frames);
    }

    #[test_case]
    fn a_fault_in_a_thread_ends_the_whole_program() {
        let frames = pmm::free_frames();
        let (_, status) = run("fault");
        assert_eq!(
            status, 0x10E,
            "a page fault, and the first thread - a loop - is gone too"
        );
        assert_clean(frames);
    }

    #[test_case]
    fn a_signal_ends_a_program_whose_threads_all_spin() {
        let frames = pmm::free_frames();
        OUTPUT.lock().clear();
        let pid = process::spawn(task::current(), "/bin/threads", b"spin").unwrap();
        while !OUTPUT.lock().contains("spinning") {
            crate::time::sleep_ms(2);
        }
        crate::time::sleep_ms(50); // let all four run
        assert_eq!(signal::kill_call(pid, signal::SIGKILL), Ok(0));
        assert_eq!(process::wait(task::current(), pid), Ok(0x209));
        assert_clean(frames);
    }

    #[test_case]
    fn a_thread_wakes_another_through_the_futex() {
        let frames = pmm::free_frames();
        let (output, status) = run("futex");
        assert_eq!(
            output,
            "threads: wait for 5 on 0 -> -11\n\
             threads: sleeping on 0\n\
             threads: woken, flag is 1, after 1 sleep(s)\n\
             threads: the other thread woke Ok(1) sleeper(s)\n"
        );
        assert_eq!(status, 0);
        assert_clean(frames);
    }

    #[test_case]
    fn a_program_has_sixteen_threads_and_a_stack_serves_once() {
        let frames = pmm::free_frames();
        let (output, status) = run("many");
        assert_eq!(
            output,
            "threads: 16 started, then 0\n\
             threads: the seventeenth: Some(-11)\n\
             threads: a stack twice: Some(-16)\n"
        );
        assert_eq!(status, 0, "the first thread ended the program while the others slept");
        assert_clean(frames);
    }

    #[test_case]
    fn thread_create_refuses_an_entry_or_a_stack_in_the_kernel() {
        let frames = pmm::free_frames();
        let (output, status) = run("badcreate");
        assert_eq!(output, "threads: kernel entry -14, kernel stack -14, no stack -14\n");
        assert_eq!(status, 0);
        assert_clean(frames);
    }

    #[test_case]
    fn futex_wait_refuses_addresses_that_are_no_good() {
        let (output, status) = run("badfutex");
        assert_eq!(output, "threads: unaligned -22, kernel address -14, null -14\n");
        assert_eq!(status, 0);
    }

    #[test_case]
    fn a_kernel_thread_is_its_own_program() {
        assert_eq!(pid(), task::current());
        assert!(!exiting());
        assert_eq!(exit_of(task::current()), None);
    }

    #[test_case]
    fn the_lock_is_held_with_interrupts_off() {
        INTERRUPTS_ON_WITH_LOCK.store(false, Ordering::SeqCst);
        let _ = pid();
        let _ = exiting();
        wake_all(task::current());
        assert!(
            !INTERRUPTS_ON_WITH_LOCK.load(Ordering::SeqCst),
            "interrupts were on while the lock was held"
        );
        assert!(interrupts::enabled());
    }

    #[test_case]
    fn a_thread_that_is_nobodys_cannot_be_joined() {
        assert_eq!(join(task::current()), Err(EDEADLK));
        assert_eq!(join(987_654_321), Err(ESRCH));
    }
}
