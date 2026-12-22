# 29 – Threads and futexes

**Goal:** several threads of control in one program – they see the same memory, count together, and wait for each other without
burning a CPU.
**You end up with:** `thread_create`, `thread_exit`, `thread_join` and `gettid`, a program that is a table of threads on one set of
page tables, the whole program ending when any of its threads ends it (`exit`, a fault, a signal), a **futex** (`futex_wait`,
`futex_wake`: sleep on the address of a word), and in the program library a `Mutex` built on it – shown by four threads that count
to 400 000 together. Part VI continues.
**Code:** [`course/29-threads/`](https://github.com/FreakySneaky787/yak-kernel/tree/main/course/29-threads)
(chapter 28 plus `thread.rs` and `futex.rs`; `user.rs`, `signal.rs`, `files.rs`, `demand.rs` and `process.rs` get a few lines each;
`user/src/` gets `thread.rs`, `sync.rs` and the program `bin/threads.rs`)
**What changed:** `diff -ru course/28-signals course/29-threads` (in the repository) shows every line this chapter adds.

## Background: one memory, several threads
Chapter 21 gave every program an address space of its own, and until now one program was **one** kernel thread: the id of that
thread was the program's pid, and everything the kernel knew about a program – its open files, its heap, its signals, its children –
hung on that id. A **thread** of a program is another kernel thread that runs on *the same page tables*: the same code, the same
heap, the same globals; only the stack and the registers are its own. (This course's kernel threads already existed since chapter 15;
what is new is that a *program* can have more than one.)

That is useful – the threads can work on the same data at the same time on different CPUs – and it is the first place in the
course where a program can go wrong in a way that has nothing to do with the kernel. Two threads that do `counter += 1` on the
same number each do three things: read it, add 1, write it. If both read before either writes, one of the additions is lost. The
program `threads racy` does exactly this, four threads with 100 000 additions each, started together. The real results of the
runs of this chapter (4 CPUs, `qemu64`): 160 622, 189 198, 126 356, 192 513 of 400 000; with 2 CPUs 284 990; with 1 CPU, where
the three steps can only be torn by a timer interrupt in the middle of them, 400 000 in the one run I made. So the bug exists, and
the number is different every time.

The cure is a **lock**: only the thread that holds it touches the number. A lock needs a way to *wait*. Spinning – reading the lock
until it is free – works and burns a CPU as long as it takes. The thing that the kernel can give the program is *sleep until it
changes*: the **futex** (from Linux: "fast userspace mutex"). Two calls, on a 32-bit word of the program's memory:

- `futex_wait(address, expected)`: if the word at `address` still holds `expected`, sleep until somebody wakes this address; if it
  holds something else, return at once with `EAGAIN` – what was waited for has happened already;
- `futex_wake(address, n)`: wake up to `n` threads that sleep on this address; returns how many.

The kernel does not know what the word *means*; the lock is the program's business. What the kernel promises is the one thing a
program cannot do alone: **the check of the word and the going to sleep are one step as seen from a wake.** The Linux manual says
it like this (futex(2), source of the page in the `man-pages` repository, read on 2026-12-22): "This load, the comparison with the
expected value, and starting to sleep are performed atomically and totally ordered with respect to other futex operations on the same
futex word" and "The purpose of the comparison with the expected value is to prevent lost wake-ups." – and futexes "are four-byte
integers that must be aligned on a four-byte boundary", which is why `futex_wait` here answers `EINVAL` for another address.
A program changes the word *first* and wakes *afterwards*; then either the wake comes before the check – the sleeper sees the new
value and does not sleep – or after the entry into the queue – the sleeper is woken. There is no third case.

Where the thread's stack comes from: **the program gives it.** The kernel does not allocate it. Linux's `clone(2)` does the same – "the
calling process must therefore set up memory space for the child stack and pass a pointer to this space" (clone(2), same source) –
and it keeps the address space owned by one `Program`, as since chapter 21. In this course the library has a `Stack` type: so many
bytes in the program's data.

(What I did **not** read for this chapter: Ulrich Drepper's paper "Futexes Are Tricky", on which the mutex below is modelled. The
description in `sync.rs` is from my memory of it and the code is checked by its tests, not by the paper.)

## Step 1: a program is a table of threads (`thread.rs`)
The id of the first thread stays the program's number. Every other thread is **mapped to it**; `pid()` answers, for the running
thread, the program it belongs to – and the places that used `task::current()` for "this program's table" (open files, heap, signals,
`spawn`, `wait`, `kill`) ask `pid()` now. A kernel thread that is nobody's thread is its own program, so everything of the earlier
chapters works as before.

```rust,file=kernel/src/thread.rs
struct Process {
    /// The page tables of the program: its threads run on them.
    root: PhysAddr,
    threads: Vec<Thread>,
    /// How many of `threads` have not ended.
    live: usize,
    /// Set by the first thread that ends the program; from then on every thread ends at its next chance.
    exit: Option<Exit>,
}
```

```rust,file=kernel/src/thread.rs
pub fn pid_of(thread: task::Id) -> Pid {
    with_table(|table| table.pid_of.get(&thread).copied().unwrap_or(thread))
}
```

## Step 2: `thread_create`
The new thread starts in ring 3 at `entry`, on the stack the program names, with `arg` in RDI. A program may have 16 threads, ended
ones that nobody has joined included – like zombies, they wait for `thread_join`; the seventeenth is `EAGAIN`.

```rust,file=kernel/src/thread.rs
pub fn create(entry: u64, stack: u64, arg: u64) -> Result<u64, i64> {
    let pid = pid();
    with_table(|table| {
        let Table { pid_of, processes } = table;
        let process = processes.get_mut(&pid).ok_or(ESRCH)?;
        if process.exit.is_some() || process.threads.len() >= MAX_THREADS {
            return Err(EAGAIN);
        }
        // the lock is held while the thread is made: it cannot ask `pid()` before it is in the table
        let id = task::spawn_in("thread", process.root, move || {
            crate::user::enter_thread(entry, stack, arg)
        });
        process.threads.push(Thread { id, result: None });
        process.live += 1;
        pid_of.insert(id, pid);
        Ok(id)
    })
}
```

The lock of the table is held while the thread is made: it cannot ask `pid()` before it is in the table. The system call checks that
`entry` and the stack lie in the lower half and that the stack is not 0 (`EFAULT`); whether they are *mapped* it does not ask – a
thread that starts on a page that is not there faults like any other code would.

On the program's side, `ulib::thread::spawn` puts the function and its argument at the top of the stack, and the thread starts in a
small function that calls it and then `thread_exit`s with what it returned:

```rust,file=user/src/thread.rs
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
```

## Step 3: the program ends as a whole
`exit` in any thread, a fault in any thread, a signal for the program: the **whole program** ends. The thread that causes it writes
down how – the first one wins – and wakes the others; each of them ends at the next moment at which the kernel can end it, the
moments of chapter 28 (the end of a system call, a timer tick in ring 3) plus the blocking calls, which ask `signal::interrupted()` –
and that answers yes now when a thread has ended the program:

```rust,file=kernel/src/thread.rs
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
```

```rust,file=kernel/src/user.rs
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
```

The main thread **waits until every other thread has ended and is off its CPU** before it records the exit. Only then can
`Program::join` free the address space – a thread that still runs on those page tables would walk into freed memory:

```rust,file=kernel/src/thread.rs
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
```

`thread_exit` in a thread leaves a number behind for `thread_join`. In the main thread there is nobody to join it, so it is the end of
the program with that number as exit code (the thread's number is the exit code).

```rust,file=kernel/src/thread.rs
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
```

## Step 4: the futex (`futex.rs`)
A queue per (program, address) – the same address in two programs is two words. Each sleeper waits on an event of its own, so waking one
thread does not wake the others. The check and the entry into the queue are one step under the lock of the queues:

```rust,file=kernel/src/futex.rs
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
```

`wake` takes the oldest sleepers off the queue first and wakes them:

```rust,file=kernel/src/futex.rs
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
```

The system call reads the word through the checked slice of chapter 21 – so the page is there (or is mapped now, chapter 23) *before*
the lock is taken; a page fault under the lock would take it again:

```rust,file=kernel/src/user.rs
fn futex_wait_call(address: u64, expected: u64) -> Result<u64, i64> {
    if address % 4 != 0 {
        return Err(EINVAL);
    }
    // read through the checked slice: the page is there (or mapped now) before the futex lock is taken - a fault under the lock
    // would take it again
    let word = user_bytes(address, 4).ok_or(files::EFAULT)?.as_ptr() as *mut u32;
    let current =
        || unsafe { core::sync::atomic::AtomicU32::from_ptr(word).load(core::sync::atomic::Ordering::SeqCst) };
    futex::wait(thread::pid(), address, expected as u32, current).map(|()| 0)
}
```

## Step 5: a mutex in the program library (`user/src/sync.rs`)
The word has three values: 0 free, 1 locked, 2 locked *and somebody sleeps on it*. A thread that finds the lock free takes it with one
atomic instruction and never calls the kernel. One that does not sets the word to 2 and sleeps; the thread that unlocks wakes a
sleeper only if the word was 2.

```rust,file=user/src/sync.rs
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
```

```rust,file=user/src/sync.rs
    fn drop(&mut self) {
        if self.mutex.state.swap(0, Ordering::Release) == 2 {
            futex_wake(&self.mutex.state, 1);
        }
    }
```

The program `threads count` is four threads that each add 1 to a number 100 000 times under this mutex:

```rust,file=user/src/bin/threads.rs
fn add_locked(rounds: u64) -> u64 {
    wait_for_go();
    for _ in 0..rounds {
        *COUNTER.lock() += 1;
    }
    0
}
```

## The tests
`make test` runs 265 tests in the kernel (chapter 28: 248). New:

In `futex.rs`, with kernel threads as sleepers (the key is a made-up program number):
- a word that is not what was expected does not sleep (`EAGAIN`);
- a wake with nobody asleep wakes nobody (0);
- `wake` takes the oldest first and no more than asked – three sleepers started one after the other, woken one at a time, come in
  the order 1, 2, 3, and nobody stays;
- the same address in two programs is two words.

In `thread.rs`: a kernel thread is its own program; the lock of the table is held with interrupts off;
a thread that is nobody's cannot be joined (`EDEADLK` for oneself, `ESRCH` for an unknown one) – and with the program `/bin/threads`,
each ending with a check that nothing is left (all frames back, no entry in the tables of threads, futexes, files and signals, no
thread of the program still running):
- **`count`**: 4 threads × 100 000 additions under the mutex – exactly **400 000**, status 0;
- `racy`: the same without the mutex – the program ends, and the number is at most 400 000 (it is not fixed; it is printed in the log);
- `join`: three threads that return 10, 20 and 30 joined in the other order – `Ok(30) Ok(20) Ok(10)`; a second join `ESRCH`; joining
  oneself `EDEADLK`;
- `exit`: a thread calls `exit(7)` while the first thread sleeps for a minute – the program ends at once with 7, nothing is printed
  after the sleep;
- `fault`: a thread writes to address 0 while the first thread is in a loop – status 0x10E, and the loop is gone;
- `spin`: four threads that never end, `SIGKILL` from the parent – status 0x209, all threads gone, all frames back;
- `futex`: `futex_wait` on a changed word answers −11 at once; the first thread sleeps on 0, the other sets 1 and wakes – exactly one
  sleeper woken, the first thread went to sleep once;
- `many`: 16 threads are started, the 17th is `EAGAIN` (−11), a stack used twice is −16 – and the program ends (the first thread
  returns) while the 16 others still sleep;
- `badfutex`: an address that is not 4-aligned is −22, the kernel's and the null address −14;
- `badcreate`: `thread_create` with an entry in the kernel's half, a stack in it, or no stack: −14 each.

All of them pass with `KERNEL_SMP=1`, `2` and `4`.

The **boot check** of `make test` types `threads` and `threads futex` into `/bin/sh` of the real kernel:

```text
sh> threads
threads: 4 x 100000 = 400000
sh> threads futex
threads: wait for 5 on 0 -> -11
threads: sleeping on 0
threads: woken, flag is 1, after 1 sleep(s)
threads: the other thread woke Ok(1) sleeper(s)
sh> exit
```

This is the real serial output of the boot check (QEMU, 4 CPUs, lines 138–145 of `build/serial.log`).

Counter-checks, one run each; the failures are the real ones:

| | What was broken | The first red | Result |
|---|---|---|---|
| A | `Mutex::lock` does not lock (the compare-and-swap never runs) | `four_threads_count_to_four_hundred_thousand_under_a_mutex` | `threads: 4 x 100000 = 325747` instead of 400000 – a different number every run |
| B | `Guard::drop` never wakes a sleeper | the same test | a thread that slept on the word sleeps for ever: **timeout after 30 s – a test hangs?** |
| C | `futex_wait` does not compare the word with `expected` | `a_word_that_is_not_what_was_expected_does_not_sleep` | it sleeps on a word that has changed already: **timeout after 30 s** |
| D | `futex_wake` wakes all sleepers, not `count` | `wake_takes_the_oldest_first_and_no_more_than_asked` | `left: 3, right: 1` |
| E | the main thread does not wait for the other threads before it records the exit | `a_program_has_sixteen_threads_and_a_stack_serves_once` | a thread that still runs finds its program gone and panics: "a program ends by `stop`". **With the first version of the tests nothing went red** – see "What can go wrong"; the check "no thread of the program still runs" came out of this |
| F | the futex key without the program | `the_same_address_in_two_programs_is_two_words` | `left: 0, right: 1` |
| G | `stop` does not wake the other threads | `exit_in_a_thread_ends_the_whole_program` | the first thread sleeps its minute: **timeout after 30 s** |

Each mutation was undone afterwards and the sources touched, so that no stale build is reused. The lock of the table of threads
with interrupts on I did not try to break – `the_lock_is_held_with_interrupts_off` is its test.

## What can go wrong
- **Two threads, one number.** The cure is the lock, and the lock needs the futex: the counter-checks A (a lock that does not lock) and B
  (an unlock that never wakes) show the two ways: a wrong number, and a hang.
- **The test must make the threads collide.** A test of locks finds nothing if the threads never overlap – which is why the program has a
  start gate: all four threads wait for one flag and start together. Without the gate the first thread finished before the second one began, and the racy
  program printed 400 000 – the first version of this chapter's test passed for the wrong reason.
- **A test that depends on the order of equal things.** My first version of the wake-order test woke two sleepers together and asserted the
  order in which *they* pushed their numbers – and failed once (`[1, 3, 2]`) because woken threads run in any order. A wake is ordered, what
  happens after it is not. It wakes one at a time now.
- **Every thread must be gone before the address space is.** Counter-check E: the main thread that does not wait lets a thread run on freed
  page tables. In the first version of the test nothing went red – a thread that has been told to end usually is gone in a few
  microseconds. The check "no thread of the program still runs" in every test is what makes it red.
- **A futex word in memory that has not been touched.** The word may lie in the heap that no page backs yet (chapter 23).
  `futex_wait_call` goes through `user_bytes`, which maps it before the lock is taken.
- **The thread's number is 63 bits.** `thread_join` returns it in the register that holds errors as negative numbers: a number from 2⁶³ up looks
  like an error.
- **Signals go to the program, not to a thread.** Any thread may take the signal and end the program with it.

## The limits of this chapter
No stacks from the kernel; no detached threads; no thread-local storage; no timeouts in `futex_wait` (a program that wants one sleeps
in another thread and wakes the word); no `FUTEX_PRIVATE`, requeue or priority inheritance of Linux's futex; threads can be joined
only by the program's own threads, once; the thread table is a vector of at most 16; the mutex is not fair and not recursive, and a
thread that ends while it holds it is a program that waits for ever – nothing detects a deadlock.

## Run it
```sh
cd course/29-threads
make run
```
After the disk lines, in the kernel's shell: `run /bin/sh`; then `threads`, `threads futex`, or – to see the race – `threads racy`
(the number is different every time).

## Experiments
1. `threads racy` several times. Which numbers do you get? Then change `ROUNDS` in `threads.rs` to 1000: what changes, and why?
2. Remove the start gate (`wait_for_go`) in `add_racy` and run again. What does the program print on 4 CPUs? (The answer is in "What can
   go wrong".)
3. In `Guard::drop` wake *two* sleepers instead of one. Is the program still right? What does it cost?
4. In `threads join`, let the first thread end with `thread_exit(5)` instead of returning: what does `thread_join` give back? And what does the
   program's status become if the *main* thread calls `thread_exit(5)`?
5. `futex_wait` has no timeout. Build one out of a second thread that sleeps and wakes the word – and think about what happens to the
   woken thread when the first wake was real.

## Next
Chapter 30 is the last of this stretch and leaves the machine: the **network**. A driver for the e1000 network card, Ethernet frames,
ARP, IPv4 with its checksum, and `ping`.
