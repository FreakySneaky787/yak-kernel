//! Pipes (chapter 27): a one-way channel between programs. What one writes, the other reads.
//!
//! A pipe is a ring of `CAPACITY` bytes in the kernel, and two *ends*: whoever holds the read end can `read`, whoever
//! holds the write end can `write`. The ring is what makes the two programs independent of each other's speed:
//! - a `read` of an empty pipe **waits** for data - unless nobody holds the write end any more: then there will never be
//!   any, and `read` returns 0, the end of the file;
//! - a `write` to a full pipe **waits** for room - unless nobody holds the read end any more: then nobody will ever
//!   read it, and `write` fails with `EPIPE`. (Unix also sends the signal SIGPIPE; the course has no signals before
//!   chapter 28.)
//!
//! Who holds an end is counted: an `End` is a handle to one end, `clone` makes one more holder (a program that starts
//! another gives it copies of its descriptors, chapter 27), and dropping one - `close`, or the end of the program that
//! held it - makes one fewer. The pipe is freed with its last end. Every change wakes the threads that wait for the
//! pipe: they ask again.
//!
//! The lock of a pipe is taken with interrupts off, like every lock that the end of a program may need (bugs #34 and
//! #35): a program that is stopped by the CPU is ended - and its descriptors closed - in an exception handler.

use crate::{interrupts, signal, task};
use alloc::boxed::Box;
use alloc::sync::Arc;
use core::sync::atomic::{AtomicU64, Ordering};
use spin::Mutex;

/// How much a pipe holds. A writer that is faster than its reader waits when this is full.
pub const CAPACITY: usize = 4096;

/// The `Wait::Event` numbers of pipes start here; every pipe has one of its own (the disk and the tests use small ones).
const EVENTS: u64 = 1 << 48;
static NEXT_EVENT: AtomicU64 = AtomicU64::new(EVENTS);

struct State {
    /// The ring: `len` bytes from `start` on, wrapping around at `CAPACITY`.
    data: Box<[u8]>,
    start: usize,
    len: usize,
    /// How many `End`s of each kind exist.
    readers: usize,
    writers: usize,
}

impl State {
    /// Moves up to `out.len()` bytes out of the ring; how many.
    fn take(&mut self, out: &mut [u8]) -> usize {
        let count = out.len().min(self.len);
        for (i, byte) in out[..count].iter_mut().enumerate() {
            *byte = self.data[(self.start + i) % CAPACITY];
        }
        self.start = (self.start + count) % CAPACITY;
        self.len -= count;
        count
    }

    /// Moves as much of `bytes` into the ring as fits; how many.
    fn put(&mut self, bytes: &[u8]) -> usize {
        let count = bytes.len().min(CAPACITY - self.len);
        for (i, byte) in bytes[..count].iter().enumerate() {
            self.data[(self.start + self.len + i) % CAPACITY] = *byte;
        }
        self.len += count;
        count
    }
}

struct Pipe {
    /// What the threads that wait for this pipe wait for.
    event: task::Wait,
    state: Mutex<State>,
}

impl Pipe {
    fn locked<T>(&self, f: impl FnOnce(&mut State) -> T) -> T {
        interrupts::without_interrupts(|| {
            let mut state = self.state.lock();
            #[cfg(test)]
            INTERRUPTS_ON_WITH_LOCK.fetch_or(interrupts::enabled(), Ordering::SeqCst);
            f(&mut state)
        })
    }
}

/// For the tests: were interrupts ever on while the lock of a pipe was held?
#[cfg(test)]
static INTERRUPTS_ON_WITH_LOCK: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);

/// Why a `read` or `write` did not go on.
#[derive(Debug, PartialEq, Eq)]
pub enum Stop {
    /// A signal came while the call waited (chapter 28): it gives up, the program ends.
    Interrupted,
    /// Nobody holds the read end any more: nobody will read what is written.
    BrokenPipe,
}

/// One end of a pipe: the right to read from it, or the right to write to it.
pub struct End {
    pipe: Arc<Pipe>,
    writing: bool,
}

/// A new pipe: the read end and the write end.
pub fn new() -> (End, End) {
    let pipe = Arc::new(Pipe {
        event: task::Wait::Event(NEXT_EVENT.fetch_add(1, Ordering::Relaxed)),
        state: Mutex::new(State {
            data: alloc::vec![0u8; CAPACITY].into_boxed_slice(),
            start: 0,
            len: 0,
            readers: 1,
            writers: 1,
        }),
    });
    (
        End {
            pipe: pipe.clone(),
            writing: false,
        },
        End { pipe, writing: true },
    )
}

impl End {
    pub fn is_write_end(&self) -> bool {
        self.writing
    }

    /// Reads what there is, at most `out.len()` bytes - and waits if there is nothing yet. 0 means the end: the pipe
    /// is empty and no write end exists any more. A signal for the running program ends the wait: `Interrupted`.
    pub fn read(&self, out: &mut [u8]) -> Result<usize, Stop> {
        if out.is_empty() {
            return Ok(0);
        }
        let count = task::wait_for(self.pipe.event, || {
            self.pipe.locked(|state| {
                if state.len > 0 {
                    Some(Ok(state.take(out)))
                } else if state.writers == 0 {
                    Some(Ok(0))
                } else if signal::interrupted() {
                    Some(Err(Stop::Interrupted))
                } else {
                    None
                }
            })
        });
        if count.as_ref().is_ok_and(|&count| count > 0) {
            task::wake(self.pipe.event); // there is room now
        }
        count
    }

    /// Writes all of `bytes`, waiting for room when the pipe is full. If nobody holds the read end any more it stops:
    /// `BrokenPipe` if nothing was written, else how many bytes went in before. A signal ends the wait the same way.
    pub fn write(&self, bytes: &[u8]) -> Result<usize, Stop> {
        let mut done = 0;
        while done < bytes.len() {
            let step = task::wait_for(self.pipe.event, || {
                self.pipe.locked(|state| {
                    if state.readers == 0 {
                        Some(Err(Stop::BrokenPipe))
                    } else if state.len < CAPACITY {
                        Some(Ok(state.put(&bytes[done..])))
                    } else if signal::interrupted() {
                        Some(Err(Stop::Interrupted))
                    } else {
                        None
                    }
                })
            });
            match step {
                Err(stop) if done == 0 => return Err(stop),
                Err(_) => return Ok(done),
                Ok(count) => {
                    done += count;
                    task::wake(self.pipe.event); // there is something to read now
                }
            }
        }
        Ok(done)
    }

    /// How many bytes wait in the ring - for the tests.
    #[cfg(test)]
    fn buffered(&self) -> usize {
        self.pipe.locked(|state| state.len)
    }

    /// How many ends of each kind exist (readers, writers) - for the tests.
    #[cfg(test)]
    pub fn holders(&self) -> (usize, usize) {
        self.pipe.locked(|state| (state.readers, state.writers))
    }
}

impl Clone for End {
    /// One more holder of the same end (a program started with a copy of a descriptor).
    fn clone(&self) -> End {
        self.pipe.locked(|state| {
            if self.writing {
                state.writers += 1;
            } else {
                state.readers += 1;
            }
        });
        End {
            pipe: self.pipe.clone(),
            writing: self.writing,
        }
    }
}

impl Drop for End {
    fn drop(&mut self) {
        self.pipe.locked(|state| {
            if self.writing {
                state.writers -= 1;
            } else {
                state.readers -= 1;
            }
        });
        // a reader waits for data or for the last writer to go; a writer waits for room or for the last reader to go
        task::wake(self.pipe.event);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec::Vec;

    #[test_case]
    fn what_is_written_is_read_in_order() {
        let (read, write) = new();
        assert_eq!(write.write(b"hello, "), Ok(7));
        assert_eq!(write.write(b"pipe"), Ok(4));
        assert_eq!(read.buffered(), 11);
        let mut out = [0u8; 5];
        assert_eq!(read.read(&mut out).unwrap(), 5);
        assert_eq!(&out, b"hello");
        let mut rest = [0u8; 100];
        assert_eq!(
            read.read(&mut rest).unwrap(),
            6,
            "a read gives what there is, not what was asked for"
        );
        assert_eq!(&rest[..6], b", pipe");
        assert_eq!(read.buffered(), 0);
    }

    #[test_case]
    fn the_lock_is_held_with_interrupts_off() {
        // the end of a program - also one that the CPU stopped, in an exception handler - closes its descriptors (bugs #34, #35)
        let (read, write) = new();
        INTERRUPTS_ON_WITH_LOCK.store(false, Ordering::SeqCst);
        write.write(b"x").unwrap();
        let mut out = [0u8; 1];
        read.read(&mut out).unwrap();
        drop(write.clone());
        drop((read, write));
        assert!(
            !INTERRUPTS_ON_WITH_LOCK.load(Ordering::SeqCst),
            "interrupts were on while a pipe's lock was held"
        );
    }

    #[test_case]
    fn the_ring_wraps_around() {
        // fill it, empty most of it, fill again: the data now runs over the end of the ring
        let (read, write) = new();
        let first: Vec<u8> = (0..CAPACITY).map(|i| i as u8).collect();
        assert_eq!(write.write(&first), Ok(CAPACITY));
        let mut out = alloc::vec![0u8; CAPACITY - 10];
        assert_eq!(read.read(&mut out).unwrap(), CAPACITY - 10);
        assert_eq!(&out[..], &first[..CAPACITY - 10]);
        let second: Vec<u8> = (0..100).map(|i| 200 - i as u8).collect();
        assert_eq!(write.write(&second), Ok(100));
        let mut all = alloc::vec![0u8; 110];
        assert_eq!(read.read(&mut all).unwrap(), 110);
        assert_eq!(&all[..10], &first[CAPACITY - 10..]);
        assert_eq!(&all[10..], &second[..]);
    }

    #[test_case]
    fn the_end_of_the_file_comes_when_the_last_writer_is_gone() {
        let (read, write) = new();
        let other = write.clone();
        assert_eq!(write.write(b"abc"), Ok(3));
        drop(write);
        let mut out = [0u8; 10];
        // one write end is still there: the data comes - and then a read would wait, so look at the numbers instead
        assert_eq!(read.read(&mut out).unwrap(), 3);
        assert_eq!(read.holders(), (1, 1));
        drop(other);
        assert_eq!(read.holders(), (1, 0));
        assert_eq!(read.read(&mut out).unwrap(), 0, "no data and no writer: the end");
        assert_eq!(read.read(&mut out).unwrap(), 0, "and it stays the end");
    }

    #[test_case]
    fn data_that_was_written_is_still_read_after_the_writer_is_gone() {
        let (read, write) = new();
        write.write(b"last words").unwrap();
        drop(write);
        let mut out = [0u8; 100];
        assert_eq!(read.read(&mut out).unwrap(), 10);
        assert_eq!(read.read(&mut out).unwrap(), 0);
    }

    #[test_case]
    fn a_write_without_readers_is_an_error() {
        let (read, write) = new();
        drop(read);
        assert_eq!(write.write(b"nobody listens"), Err(Stop::BrokenPipe));
        assert_eq!(write.write(b""), Ok(0), "nothing to say is never an error");
    }

    #[test_case]
    fn a_reader_waits_for_a_writer() {
        let (read, write) = new();
        let start = crate::time::uptime_ms();
        task::spawn("late writer", move || {
            crate::time::sleep_ms(100);
            write.write(b"finally").unwrap();
        });
        let mut out = [0u8; 20];
        assert_eq!(read.read(&mut out).unwrap(), 7);
        assert!(crate::time::uptime_ms() - start >= 90, "the read did not wait");
        assert_eq!(&out[..7], b"finally");
        // the writer thread has dropped its end when it ends: the next read is the end of the file
        assert_eq!(read.read(&mut out).unwrap(), 0);
    }

    #[test_case]
    fn a_full_pipe_makes_the_writer_wait_for_the_reader() {
        let (read, write) = new();
        let amount = 10 * CAPACITY + 123;
        let sender = task::spawn("sender", move || {
            let data: Vec<u8> = (0..amount).map(|i| (i % 251) as u8).collect();
            assert_eq!(write.write(&data), Ok(amount));
        });
        // 10 times more than fits: the sender can only get through by waiting for this reader
        let mut got = Vec::new();
        let mut chunk = [0u8; 1000];
        loop {
            let count = read.read(&mut chunk).unwrap();
            if count == 0 {
                break;
            }
            got.extend_from_slice(&chunk[..count]);
        }
        task::join(sender);
        assert_eq!(got.len(), amount);
        assert!(
            got.iter().enumerate().all(|(i, &b)| b == (i % 251) as u8),
            "bytes were lost or came in the wrong order"
        );
    }

    #[test_case]
    fn a_waiting_writer_fails_when_the_last_reader_goes() {
        let (read, write) = new();
        let sender = task::spawn("blocked writer", move || {
            // more than fits, and nobody reads: this waits ... until the read end is dropped
            let result = write.write(&alloc::vec![7u8; 3 * CAPACITY]);
            assert_eq!(result, Ok(CAPACITY), "what fitted went in, then the error showed");
        });
        crate::time::sleep_ms(80);
        drop(read);
        task::join(sender);
    }

    #[test_case]
    fn a_hundred_pipes_leave_nothing_behind() {
        let _warm_up = new(); // the heap may grow once for the first pipe: that is no leak
        drop(_warm_up);
        let free = crate::pmm::free_frames();
        for _ in 0..100 {
            let (read, write) = new();
            write.write(b"x").unwrap();
            let _more = (read.clone(), write.clone());
        }
        assert_eq!(crate::pmm::free_frames(), free, "frames of the heap were lost");
    }
}
