//! Signals (chapter 28): a message from outside to a running program - `kill`, and Ctrl+C on the keyboard.
//!
//! Until now the only ways for a program to end were its own `exit` and a CPU fault. A program that does not end - a
//! loop, a read nobody answers - could be stopped by nothing short of switching the machine off. A **signal** is a small
//! number (2 is "interrupt", 9 is "kill") that a process, or the kernel for it, sends to another process. What happens
//! then is the signal's *action*; here there is only one: **the program ends**, with the status `0x200 + the signal`.
//! (Unix lets a program choose another action, a *handler*: a function that is called with the program's registers
//! saved, and `sigreturn` to go back. That is a large chapter of its own; this course stops before it. What a program
//! can do is *ignore* a signal - except `SIGKILL`, which nobody can.)
//!
//! A signal is not delivered at the moment it is sent - the receiver may be on another CPU, in the middle of anything.
//! `send` only records it and wakes the receiver if it is blocked. The receiver takes it at the next moment at which it
//! is in a state the kernel can end it from, **in its own thread**:
//! - when a system call returns (`user::syscall`);
//! - when the timer interrupts it in ring 3 (`interrupts::timer`) - without this a program in a loop would never end;
//! - a blocked system call - `read` of the keyboard or of a pipe, `write` to a full pipe, `sleep` - gives up at once,
//!   with `EINTR`, and the delivery after it ends the program.
//!
//! Who may signal whom: a process may signal itself and its own children, as it may `wait` only for those (chapter 25).
//! The keyboard has its own rule: **Ctrl+C sends `SIGINT` to the children of the process that is the *foreground*** -
//! the one that has said so with `foreground`, which the shell does while it waits for a line's programs. The shell
//! itself is not hit, and at its prompt Ctrl+C does nothing.
//!
//! The locks here are taken with interrupts off: the keyboard's interrupt handler sends the signal (bugs #34, #35).

use crate::{interrupts, process, task, thread};
use alloc::collections::BTreeMap;
use core::sync::atomic::{AtomicU64, Ordering};
use spin::Mutex;

pub const SIGINT: u64 = 2;
pub const SIGKILL: u64 = 9;
pub const SIGUSR1: u64 = 10;
pub const SIGTERM: u64 = 15;
/// Signals 1 to 31 exist (the numbers of Linux on x86).
const LAST: u64 = 31;

const EPERM: i64 = 1;
const ESRCH: i64 = 3;
const EINVAL: i64 = 22;

/// What is known about the signals of one process: which have been sent and not yet taken, which it ignores.
#[derive(Default)]
struct State {
    pending: u32,
    ignored: u32,
}

static STATES: Mutex<BTreeMap<task::Id, State>> = Mutex::new(BTreeMap::new());

/// The process whose children get Ctrl+C (0: nobody) - set by `foreground`.
static FOREGROUND: AtomicU64 = AtomicU64::new(0);

/// For the tests: were interrupts ever on while `STATES` was locked?
#[cfg(test)]
static INTERRUPTS_ON_WITH_LOCK: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);

fn with_states<T>(f: impl FnOnce(&mut BTreeMap<task::Id, State>) -> T) -> T {
    interrupts::without_interrupts(|| {
        let mut states = STATES.lock();
        #[cfg(test)]
        INTERRUPTS_ON_WITH_LOCK.fetch_or(interrupts::enabled(), Ordering::SeqCst);
        f(&mut states)
    })
}

fn bit(signal: u64) -> u32 {
    1 << signal
}

/// Records `signal` for the process `pid` and wakes it if it is blocked. A signal the process ignores is thrown away
/// (`SIGKILL` cannot be ignored). Nothing happens for a process that has no state - one that has ended.
pub fn send(pid: task::Id, signal: u64) {
    let delivered = with_states(|states| match states.get_mut(&pid) {
        Some(state) if signal == SIGKILL || state.ignored & bit(signal) == 0 => {
            state.pending |= bit(signal);
            true
        }
        _ => false,
    });
    if delivered {
        thread::wake_all(pid); // blocked in a system call that can be interrupted? It looks again, and gives up.
    }
}

/// A program is starting (called by its own thread): from now on it can be signalled.
pub fn begin(pid: task::Id) {
    with_states(|states| states.insert(pid, State::default()));
}

/// A program has ended: its signals go with it.
pub fn forget(pid: task::Id) {
    with_states(|states| states.remove(&pid));
    // if the terminal was waiting for its children, nobody is in front of it any more
    let _ = FOREGROUND.compare_exchange(pid, 0, Ordering::SeqCst, Ordering::SeqCst);
}

/// Is a signal waiting for the running program? Blocking calls ask this to know that they must give up.
pub fn interrupted() -> bool {
    let me = thread::pid();
    // a program that one of its threads has ended is "interrupted" as well (chapter 29)
    with_states(|states| states.get(&me).is_some_and(|state| state.pending != 0)) || thread::exiting()
}

/// Takes the lowest pending signal of the running program - the program must end with it. `None` if there is none.
pub fn take(pid: task::Id) -> Option<u64> {
    with_states(|states| {
        let state = states.get_mut(&pid)?;
        if state.pending == 0 {
            return None;
        }
        let signal = state.pending.trailing_zeros() as u64;
        state.pending &= !bit(signal);
        Some(signal)
    })
}

/// `kill(pid, signal)`: sends `signal` to `pid` - 0 means the caller itself. Signal 0 sends nothing and only says whether
/// the process could be signalled. `ESRCH` for a process that does not exist, `EPERM` for one that is not the caller's
/// child, `EINVAL` for a number that is no signal.
pub fn kill_call(pid: u64, signal: u64) -> Result<u64, i64> {
    if signal > LAST {
        return Err(EINVAL);
    }
    let me = thread::pid();
    let target = if pid == 0 { me } else { pid };
    if target != me && !process::is_child_of(me, target) {
        return Err(if exists(target) { EPERM } else { ESRCH });
    }
    if signal != 0 {
        send(target, signal);
    }
    Ok(0)
}

/// Is `pid` a process that exists (a thread of the kernel counts: it is somebody's, but not the caller's)?
fn exists(pid: task::Id) -> bool {
    task::exists(pid)
}

/// `ignore(signal, on)`: a program that ignores a signal does not end by it; `ignore(signal, 0)` takes it back. Signals
/// that were pending are thrown away. `SIGKILL` (and a number that is no signal) is `EINVAL`.
pub fn ignore_call(signal: u64, on: u64) -> Result<u64, i64> {
    if signal == 0 || signal > LAST || signal == SIGKILL {
        return Err(EINVAL);
    }
    let me = thread::pid();
    with_states(|states| {
        let state = states.entry(me).or_default();
        if on != 0 {
            state.ignored |= bit(signal);
            state.pending &= !bit(signal);
        } else {
            state.ignored &= !bit(signal);
        }
    });
    Ok(0)
}

/// `foreground(on)`: Ctrl+C goes to the children of the caller (`on` ≠ 0) - or to nobody (0).
pub fn foreground_call(on: u64) -> Result<u64, i64> {
    let me = thread::pid();
    if on != 0 {
        FOREGROUND.store(me, Ordering::SeqCst);
    } else {
        let _ = FOREGROUND.compare_exchange(me, 0, Ordering::SeqCst, Ordering::SeqCst);
    }
    Ok(0)
}

/// Ctrl+C was pressed: `SIGINT` to every child of the foreground process. Called by the keyboard's interrupt handler.
pub fn interrupt_foreground() {
    let foreground = FOREGROUND.load(Ordering::SeqCst);
    if foreground != 0 {
        process::for_each_child(foreground, |child| send(child, SIGINT));
    }
}

/// The process whose children get Ctrl+C - for the tests.
#[cfg(test)]
pub fn foreground() -> u64 {
    FOREGROUND.load(Ordering::SeqCst)
}

/// The tables of the signal system are empty - for the tests that look for leftovers.
#[cfg(test)]
pub fn states() -> usize {
    with_states(|states| states.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The "process" of the tests below: an id that no thread has.
    const FAKE: task::Id = 1 << 41;

    #[test_case]
    fn a_signal_is_recorded_and_taken_once_lowest_first() {
        begin(FAKE);
        send(FAKE, SIGTERM);
        send(FAKE, SIGINT);
        send(FAKE, SIGINT); // twice is once: there is a bit for a signal, not a count
        assert_eq!(take(FAKE), Some(SIGINT));
        assert_eq!(take(FAKE), Some(SIGTERM));
        assert_eq!(take(FAKE), None);
        forget(FAKE);
        assert_eq!(take(FAKE), None, "a process that has ended has no signals");
    }

    #[test_case]
    fn an_ignored_signal_is_thrown_away_but_not_sigkill() {
        begin(FAKE);
        with_states(|states| states.get_mut(&FAKE).unwrap().ignored = bit(SIGINT) | bit(SIGKILL));
        send(FAKE, SIGINT);
        assert_eq!(take(FAKE), None, "ignored");
        send(FAKE, SIGKILL);
        assert_eq!(
            take(FAKE),
            Some(SIGKILL),
            "SIGKILL goes through, whatever the process says"
        );
        forget(FAKE);
    }

    #[test_case]
    fn a_signal_to_nobody_changes_nothing() {
        let before = states();
        send(FAKE + 7, SIGKILL); // no such process: nothing is made for it
        assert_eq!(states(), before);
    }

    #[test_case]
    fn the_lock_is_held_with_interrupts_off() {
        // the keyboard's interrupt handler sends the signal for Ctrl+C: nobody may hold this lock with interrupts on
        INTERRUPTS_ON_WITH_LOCK.store(false, Ordering::SeqCst);
        begin(FAKE);
        send(FAKE, SIGTERM);
        let _ = take(FAKE);
        let _ = interrupted();
        forget(FAKE);
        assert!(
            !INTERRUPTS_ON_WITH_LOCK.load(Ordering::SeqCst),
            "interrupts were on while the lock was held"
        );
        assert!(interrupts::enabled(), "and they are on again afterwards");
    }

    // ---- the programs: a loop, a program that ignores, a read that waits

    use crate::script::*;
    use crate::user::{self, Exit};

    /// The parent of the programs below is the thread of the test: it may signal them and wait for them.
    fn start(program: &str) -> task::Id {
        process::spawn(task::current(), program, b"").unwrap()
    }

    #[test_case]
    fn a_signal_to_oneself_ends_the_program_with_the_signal() {
        let sleeper = task::spawn("not a child", || crate::time::sleep_ms(300));
        let mut s = Script::new();
        s.call(SYS_SIGNAL, 0, 0, 0) // 0: signal 0 sends nothing, it asks: yes, I exist
            .call(SYS_SIGNAL, 0, 32, 0) // 1: there is no signal 32
            .call(SYS_SIGNAL, 987_654_321, SIGTERM, 0) // 2: nobody has this number
            .call(SYS_SIGNAL, sleeper, SIGTERM, 0) // 3: a thread that is nobody's child of this program
            .call(SYS_IGNORE, SIGKILL, 1, 0) // 4: nobody can ignore this one
            .call(SYS_IGNORE, 0, 1, 0) // 5
            .call(SYS_IGNORE, SIGUSR1, 1, 0) // 6
            .call(SYS_SIGNAL, 0, SIGUSR1, 0) // 7: sent, and thrown away: the program goes on
            .call(SYS_IGNORE, SIGUSR1, 0, 0) // 8
            .call(SYS_SIGNAL, 0, SIGUSR1, 0) // 9: now it counts: the program ends here
            .call(SYS_SIGNAL, 0, 0, 0); // never made
        let done = s.run();
        assert_eq!(done.exit, Exit::Signal(SIGUSR1));
        assert_eq!(done.exit.status(), 0x200 + 10);
        assert_eq!(done.results[..9], [0, -22, -3, -1, -22, -22, 0, 0, 0]);
        // a record that the program never got to still holds its call number: the call that sent the signal was its last
        assert_eq!(
            done.results[9..],
            [SYS_SIGNAL as i64; 2],
            "the program went on after the signal"
        );
        task::join(sleeper);
    }

    #[test_case]
    fn sigkill_goes_through_where_sigterm_does_not() {
        let mut s = Script::new();
        s.call(SYS_IGNORE, SIGTERM, 1, 0)
            .call(SYS_SIGNAL, 0, SIGTERM, 0) // ignored
            .call(SYS_SIGNAL, 0, SIGKILL, 0) // not ignorable
            .call(SYS_SIGNAL, 0, 0, 0);
        let done = s.run();
        assert_eq!(done.exit, Exit::Signal(SIGKILL));
        assert_eq!(done.results[..2], [0, 0]);
    }

    #[test_case]
    fn sleep_waits_for_the_time_it_was_given() {
        let start = crate::time::uptime_ms();
        let mut s = Script::new();
        s.call(SYS_SLEEP, 60, 0, 0);
        let done = s.run();
        assert_eq!(done.results, [0]);
        assert!(
            crate::time::uptime_ms() - start >= 55,
            "the sleep was shorter than asked"
        );
    }

    #[test_case]
    fn a_loop_without_system_calls_is_ended_by_a_signal() {
        let free = crate::pmm::free_frames();
        let pid = start("/bin/spin");
        crate::time::sleep_ms(80);
        assert!(!user::has_ended(pid), "spin does not end by itself");
        assert_eq!(kill_call(pid, SIGTERM), Ok(0));
        // nobody makes a system call in the loop: the timer interrupt must find the signal
        assert_eq!(process::wait(task::current(), pid), Ok(0x200 + SIGTERM));
        assert_eq!(crate::pmm::free_frames(), free, "the program gave its memory back");
        assert_eq!(states(), 0);
    }

    #[test_case]
    fn a_program_that_ignores_sigterm_ends_by_sigkill() {
        let pid = start("/bin/stubborn");
        crate::time::sleep_ms(150); // time to say what it ignores
        assert_eq!(kill_call(pid, SIGTERM), Ok(0));
        crate::time::sleep_ms(100);
        assert!(!user::has_ended(pid), "it ignores SIGTERM");
        assert_eq!(kill_call(pid, SIGINT), Ok(0));
        crate::time::sleep_ms(50);
        assert!(!user::has_ended(pid), "and SIGINT");
        assert_eq!(kill_call(pid, SIGKILL), Ok(0));
        assert_eq!(process::wait(task::current(), pid), Ok(0x200 + SIGKILL));
    }

    #[test_case]
    fn a_read_that_waits_for_a_key_gives_up_when_a_signal_comes() {
        // `wc` reads descriptor 0 - the keyboard - and nobody types
        let pid = start("/bin/wc");
        crate::time::sleep_ms(100);
        assert!(!user::has_ended(pid));
        assert_eq!(kill_call(pid, SIGINT), Ok(0));
        assert_eq!(process::wait(task::current(), pid), Ok(0x200 + SIGINT));
    }

    #[test_case]
    fn only_the_parent_may_signal_a_child() {
        let pid = start("/bin/spin");
        let other = task::spawn("stranger", move || {
            assert_eq!(kill_call(pid, SIGKILL), Err(EPERM), "this thread did not start it");
        });
        task::join(other);
        assert!(!user::has_ended(pid));
        assert_eq!(kill_call(pid, SIGKILL), Ok(0));
        assert_eq!(process::wait(task::current(), pid), Ok(0x200 + SIGKILL));
    }
}
