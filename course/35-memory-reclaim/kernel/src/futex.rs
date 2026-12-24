//! The futex (chapter 29): a wait on an address.
//!
//! Threads that share memory need a way to wait for each other: for a lock to be free, for a number to change. Spinning (reading
//! the memory until it is right) works, and burns a CPU. A **futex** ("fast userspace mutex", from Linux) lets a thread
//! sleep instead, on the address of a 32-bit word of its own program's memory:
//!
//! - `futex_wait(address, expected)`: *if the word at `address` still holds `expected`*, sleep until somebody wakes this address;
//!   if it holds something else, return at once (`EAGAIN`) - the thing waited for has happened already;
//! - `futex_wake(address, n)`: wake up to `n` threads that sleep on this address; says how many it woke.
//!
//! The kernel does not know what the word *means* - the lock or the counter is the program's business (`ulib::sync::Mutex`). What
//! the kernel promises is the one thing the program cannot do alone: **checking the word and going to sleep is one step with
//! respect to a wake.** The check and the entry into the queue happen under one lock, and `wake` takes the same lock. A program
//! changes the word *first* and wakes *afterwards*: then either the wake comes before the check (the thread sees the new value
//! and does not sleep) or after the entry (the thread is in the queue and is woken). No third case - no "lost wake-up".
//!
//! The queues are by (program, address): the same address in two programs is two different words.

use crate::thread::Pid;
use crate::{interrupts, signal, task};
use alloc::collections::{BTreeMap, VecDeque};
use alloc::vec::Vec;
use spin::Mutex;

const EINTR: i64 = 4;
const EAGAIN: i64 = 11;

/// The threads that sleep on an address, the one that has waited longest first.
static QUEUES: Mutex<BTreeMap<(Pid, u64), VecDeque<task::Id>>> = Mutex::new(BTreeMap::new());

fn with_queues<T>(f: impl FnOnce(&mut BTreeMap<(Pid, u64), VecDeque<task::Id>>) -> T) -> T {
    interrupts::without_interrupts(|| f(&mut QUEUES.lock()))
}

/// Each sleeper has an event of its own: waking one thread does not wake the others.
fn event(thread: task::Id) -> task::Wait {
    task::Wait::Event((2 << 48) | thread)
}

/// `futex_wait`: `current` reads the word - it runs under the lock, so it must not touch memory that can fault - and `expected`
/// is what the caller thinks is there. `Ok(())` after a wake, `EAGAIN` if the word was something else, `EINTR` if a signal or the
/// end of the program interrupted the sleep.
pub fn wait(pid: Pid, address: u64, expected: u32, current: impl FnOnce() -> u32) -> Result<(), i64> {
    let me = task::current();
    let key = (pid, address);
    let queued = with_queues(|queues| {
        if current() != expected {
            return false;
        }
        queues.entry(key).or_default().push_back(me);
        true
    });
    if !queued {
        return Err(EAGAIN);
    }
    let woken = task::wait_for(event(me), || {
        let interrupted = signal::interrupted();
        with_queues(|queues| {
            let sleeping = queues.get(&key).is_some_and(|queue| queue.contains(&me));
            if !sleeping {
                Some(true) // `wake` took us out of the queue
            } else if interrupted {
                remove(queues, key, me);
                Some(false)
            } else {
                None
            }
        })
    });
    if woken { Ok(()) } else { Err(EINTR) }
}

fn remove(queues: &mut BTreeMap<(Pid, u64), VecDeque<task::Id>>, key: (Pid, u64), thread: task::Id) {
    if let Some(queue) = queues.get_mut(&key) {
        queue.retain(|&sleeper| sleeper != thread);
        if queue.is_empty() {
            queues.remove(&key);
        }
    }
}

/// `futex_wake`: takes up to `count` sleepers off the queue of the address, oldest first, and wakes them. Returns how many.
pub fn wake(pid: Pid, address: u64, count: u64) -> u64 {
    let key = (pid, address);
    let woken: Vec<task::Id> = with_queues(|queues| {
        let Some(queue) = queues.get_mut(&key) else {
            return Vec::new();
        };
        let take = (count as usize).min(queue.len());
        let woken = queue.drain(..take).collect();
        if queue.is_empty() {
            queues.remove(&key);
        }
        woken
    });
    for &thread in &woken {
        task::wake(event(thread));
    }
    woken.len() as u64
}

/// The queue of the address has no sleepers left - for the tests that look for leftovers.
#[cfg(test)]
pub fn sleepers() -> usize {
    with_queues(|queues| queues.values().map(|queue| queue.len()).sum())
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::sync::atomic::{AtomicU32, AtomicU64, Ordering};

    const FAKE: Pid = 1 << 42;

    #[test_case]
    fn a_word_that_is_not_what_was_expected_does_not_sleep() {
        assert_eq!(wait(FAKE, 0x1000, 5, || 6), Err(EAGAIN));
        assert_eq!(sleepers(), 0);
    }

    #[test_case]
    fn a_wake_with_nobody_asleep_wakes_nobody() {
        assert_eq!(wake(FAKE, 0x1000, 10), 0);
    }

    /// `n` threads sleep on a word; the test wakes them in portions.
    #[test_case]
    fn wake_takes_the_oldest_first_and_no_more_than_asked() {
        static WORD: AtomicU32 = AtomicU32::new(0);
        static ORDER: Mutex<Vec<u64>> = Mutex::new(Vec::new());
        static AWAKE: AtomicU64 = AtomicU64::new(0);
        ORDER.lock().clear();
        AWAKE.store(0, Ordering::SeqCst);
        let mut threads = Vec::new();
        for number in 1..=3u64 {
            threads.push(task::spawn("sleeper", move || {
                assert_eq!(wait(FAKE, 0x2000, 0, || WORD.load(Ordering::SeqCst)), Ok(()));
                ORDER.lock().push(number);
                AWAKE.fetch_add(1, Ordering::SeqCst);
            }));
            // one after the other, so that "oldest" is known
            while sleepers() < number as usize {
                crate::time::sleep_ms(1);
            }
        }
        // one at a time: threads that are woken together run in any order, so only one wake at a time tells who came first
        for number in 1..=3u64 {
            assert_eq!(wake(FAKE, 0x2000, 1), 1);
            while AWAKE.load(Ordering::SeqCst) < number {
                crate::time::sleep_ms(1);
            }
            crate::time::sleep_ms(20);
            assert_eq!(AWAKE.load(Ordering::SeqCst), number, "only one was asked for");
        }
        assert_eq!(wake(FAKE, 0x2000, 100), 0, "nobody is left");
        for thread in threads {
            task::join(thread);
        }
        assert_eq!(*ORDER.lock(), [1, 2, 3], "the oldest sleeper came first");
        assert_eq!(sleepers(), 0);
    }

    #[test_case]
    fn the_same_address_in_two_programs_is_two_words() {
        static WORD: AtomicU32 = AtomicU32::new(0);
        let sleeper = task::spawn("sleeper", || {
            assert_eq!(wait(FAKE, 0x3000, 0, || WORD.load(Ordering::SeqCst)), Ok(()));
        });
        while sleepers() < 1 {
            crate::time::sleep_ms(1);
        }
        assert_eq!(wake(FAKE + 1, 0x3000, 10), 0, "another program's address");
        assert_eq!(wake(FAKE, 0x3008, 10), 0, "another address");
        assert_eq!(wake(FAKE, 0x3000, 10), 1);
        task::join(sleeper);
    }
}
