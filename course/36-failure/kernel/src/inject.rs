//! Fault injection (chapter 36): making a call fail that never fails by itself.
//!
//! A kernel is mostly written for the case in which things work. The code that handles "there was no frame left" is run
//! almost never - so when it runs for the first time, in a machine that is short of memory, it is the first time it runs at all, and a
//! frame that it forgets to give back is found by nobody. The cure that Linux uses (read in `Documentation/fault-injection/fault-injection.rst` of v6.12: its "fault injection
//! capabilities", `failslab` and `fail_page_alloc`, and `fail-nth` for "systematic testing of faults in a single system call") is to make the calls fail *on purpose*, in a test.
//!
//! This module has one switch: **the n-th call of `pmm::alloc_frame_zeroed` after `fail_nth_frame(n)` returns `None`** - once. The frames of
//! the heap (`pmm::alloc_frame`) are not touched: the heap of the kernel cannot say "no" (a failed `Box::new` is a panic in Rust), so
//! to fail it would test the panic, not the code. Everything that maps pages for a program or a stack - page tables, `map_fresh`,
//! the stacks, demand paging, `stack_alloc` - asks for zeroed frames, and *that* code has an error path.
//!
//! `for_each_failure_point` is the method: run an operation, failing its first zeroed frame; run it again, failing its second; and
//! so on, until the operation is run without a failure having happened (it needs fewer frames than n). Each run must leave the free
//! frames as it found them - whether the operation worked or not.

use core::sync::atomic::{AtomicU64, Ordering};

/// 0 = off; n > 0 = the n-th call from now fails (the counter counts down; the call that finds 1 fails and sets it to 0).
static COUNTDOWN: AtomicU64 = AtomicU64::new(0);
/// How many calls of `pmm::alloc_frame_zeroed` were counted since the switch was armed (for the tests).
static SEEN: AtomicU64 = AtomicU64::new(0);
/// Set by the call that failed; cleared by `arm`.
static FIRED: AtomicU64 = AtomicU64::new(0);

/// Asked by `pmm::alloc_frame_zeroed` at every call: must this one fail?
pub fn frame_fails() -> bool {
    let countdown = COUNTDOWN.load(Ordering::Relaxed);
    if countdown == 0 {
        return false;
    }
    SEEN.fetch_add(1, Ordering::Relaxed);
    if COUNTDOWN
        .compare_exchange(countdown, countdown - 1, Ordering::SeqCst, Ordering::Relaxed)
        .is_err()
    {
        return false; // another CPU got there first: it counted this one
    }
    if countdown == 1 {
        FIRED.store(1, Ordering::SeqCst);
        return true;
    }
    false
}

/// The `n`-th (1 = the very next) call of `pmm::alloc_frame_zeroed` from now on fails, once.
pub fn fail_nth_frame(n: u64) {
    assert!(n >= 1);
    FIRED.store(0, Ordering::SeqCst);
    SEEN.store(0, Ordering::SeqCst);
    COUNTDOWN.store(n, Ordering::SeqCst);
}

/// Switches it off; says whether the failure happened.
pub fn disarm() -> bool {
    COUNTDOWN.store(0, Ordering::SeqCst);
    FIRED.load(Ordering::SeqCst) == 1
}

/// Runs `operation` once with the first zeroed frame failing, once with the second, ... until a run in which no frame had to fail.
/// Before and after every run the number of free frames is compared: a run that loses a frame stops the test with a message that
/// says *which* failure point it was. Returns how many failure points the operation has.
#[cfg(test)]
pub fn for_each_failure_point(name: &str, mut operation: impl FnMut()) -> u64 {
    use crate::pmm;
    for n in 1..=10_000u64 {
        let before = pmm::free_frames();
        fail_nth_frame(n);
        operation();
        let fired = disarm();
        let after = pmm::free_frames();
        assert_eq!(
            after,
            before,
            "{}: with the zeroed frame number {} failing, {} frames were lost (negative: given back twice)",
            name,
            n,
            before as i64 - after as i64
        );
        if !fired {
            return n - 1;
        }
    }
    panic!("{}: more than 10 000 failure points - an endless operation?", name);
}
