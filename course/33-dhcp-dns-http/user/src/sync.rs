//! A lock for threads (chapter 29), on top of the futex.
//!
//! The word has three values: 0 free, 1 locked, 2 locked *and somebody sleeps on it*. A thread that finds the lock free takes
//! it with one atomic instruction and never calls the kernel. One that does not sets the word to 2 and sleeps. The thread that
//! unlocks wakes a sleeper only if the word was 2: with nobody asleep, unlocking is one atomic instruction as well. (This is the
//! second mutex of Ulrich Drepper's "Futexes Are Tricky" - from my memory of that paper; I did not read it again for this chapter.)

use crate::{futex_wait, futex_wake};
use core::cell::UnsafeCell;
use core::ops::{Deref, DerefMut};
use core::sync::atomic::{AtomicU32, Ordering};

pub struct Mutex<T> {
    state: AtomicU32,
    value: UnsafeCell<T>,
}

unsafe impl<T: Send> Sync for Mutex<T> {}

pub struct Guard<'a, T> {
    mutex: &'a Mutex<T>,
}

impl<T> Mutex<T> {
    pub const fn new(value: T) -> Mutex<T> {
        Mutex {
            state: AtomicU32::new(0),
            value: UnsafeCell::new(value),
        }
    }

    pub fn lock(&self) -> Guard<'_, T> {
        if self
            .state
            .compare_exchange(0, 1, Ordering::Acquire, Ordering::Relaxed)
            .is_err()
        {
            // somebody has it: say that there is a sleeper (2), and sleep while it is 2. The one that gets 0 back owns the lock -
            // and leaves the 2 behind: it cannot know that nobody else sleeps
            while self.state.swap(2, Ordering::Acquire) != 0 {
                futex_wait(&self.state, 2);
            }
        }
        Guard { mutex: self }
    }
}

impl<T> Deref for Guard<'_, T> {
    type Target = T;
    fn deref(&self) -> &T {
        unsafe { &*self.mutex.value.get() }
    }
}

impl<T> DerefMut for Guard<'_, T> {
    fn deref_mut(&mut self) -> &mut T {
        unsafe { &mut *self.mutex.value.get() }
    }
}

impl<T> Drop for Guard<'_, T> {
    fn drop(&mut self) {
        if self.mutex.state.swap(0, Ordering::Release) == 2 {
            futex_wake(&self.mutex.state, 1);
        }
    }
}
