//! `threads MODE` (chapter 29): the programs the tests of threads and futexes run. Without an argument: `count`.
//!
//! - `count`: 4 threads add 1 to a number 100 000 times each, under a `Mutex` - the number must be 400 000
//! - `racy`: the same without the lock - to see what the lock is for (it does *not* print 400 000, usually)
//! - `join`: threads that return numbers, joined in the other order, a second join, a join of oneself
//! - `exit`: a thread calls `exit(7)` while the first thread sleeps - the whole program ends with 7
//! - `fault`: a thread writes to address 0 - the whole program ends with the page fault
//! - `spin`: three threads that never end - something to send a signal to
//! - `futex`: the first thread sleeps on a word, another changes it and wakes it
//! - `many`: more threads than a program may have
//! - `badfutex`: `futex_wait` on addresses that are no good
//! - `badcreate`: `thread_create` with an entry or a stack that is no good

#![no_std]
#![no_main]

use core::cell::UnsafeCell;
use core::sync::atomic::{AtomicU32, Ordering};
use ulib::sync::Mutex;
use ulib::thread::{Stack, Thread, spawn};
use ulib::{entry, exit, futex_wait, futex_wake, gettid, println, sleep, syscall};

entry!(main);

const THREADS: usize = 4;
const ROUNDS: u64 = 100_000;

static STACKS: [Stack<8192>; 16] = [const { Stack::new() }; 16];
/// the seventeenth
static EXTRA: Stack<8192> = Stack::new();

static COUNTER: Mutex<u64> = Mutex::new(0);

/// The threads wait for this before they start counting, so that all of them count at the same time (on different CPUs) -
/// not one after the other, each finished before the next has even begun.
static GO: AtomicU32 = AtomicU32::new(0);

fn wait_for_go() {
    while GO.load(Ordering::SeqCst) == 0 {
        core::hint::spin_loop();
    }
}

/// A number the threads change without a lock - on purpose.
struct Racy(UnsafeCell<u64>);
unsafe impl Sync for Racy {}
static RACY: Racy = Racy(UnsafeCell::new(0));

fn main(args: &str) -> u64 {
    match args {
        "" | "count" => count(),
        "racy" => racy(),
        "join" => join(),
        "exit" => exit_from_a_thread(),
        "fault" => fault_in_a_thread(),
        "spin" => spin(),
        "futex" => futex(),
        "many" => many(),
        "badfutex" => bad_futex(),
        "badcreate" => bad_create(),
        _ => {
            println!("threads: unknown mode");
            2
        }
    }
}

fn add_locked(rounds: u64) -> u64 {
    wait_for_go();
    for _ in 0..rounds {
        *COUNTER.lock() += 1;
    }
    0
}

fn count() -> u64 {
    let mut threads = [Thread(0); THREADS];
    for (n, thread) in threads.iter_mut().enumerate() {
        *thread = spawn(&STACKS[n], add_locked, ROUNDS).expect("a thread");
    }
    GO.store(1, Ordering::SeqCst);
    for thread in threads {
        thread.join().expect("join");
    }
    let total = *COUNTER.lock();
    println!("threads: {} x {} = {}", THREADS, ROUNDS, total);
    if total == THREADS as u64 * ROUNDS { 0 } else { 1 }
}

fn add_racy(rounds: u64) -> u64 {
    wait_for_go();
    for _ in 0..rounds {
        // a read, an addition and a write - three steps, and another thread can come in between
        unsafe {
            let value = RACY.0.get().read_volatile();
            RACY.0.get().write_volatile(value + 1);
        }
    }
    0
}

fn racy() -> u64 {
    let mut threads = [Thread(0); THREADS];
    for (n, thread) in threads.iter_mut().enumerate() {
        *thread = spawn(&STACKS[n], add_racy, ROUNDS).expect("a thread");
    }
    GO.store(1, Ordering::SeqCst);
    for thread in threads {
        thread.join().expect("join");
    }
    let total = unsafe { RACY.0.get().read_volatile() };
    println!("threads: without a lock {} x {} = {}", THREADS, ROUNDS, total);
    0
}

fn answer(number: u64) -> u64 {
    number * 10
}

fn join() -> u64 {
    let a = spawn(&STACKS[0], answer, 1).expect("a thread");
    let b = spawn(&STACKS[1], answer, 2).expect("a thread");
    let c = spawn(&STACKS[2], answer, 3).expect("a thread");
    // in the other order than they were started in
    println!("threads: joined {:?} {:?} {:?}", c.join(), b.join(), a.join());
    println!("threads: joined again {:?}", a.join());
    println!("threads: joined myself {:?}", Thread(gettid()).join());
    0
}

fn exit_now(code: u64) -> u64 {
    sleep(30);
    exit(code)
}

fn exit_from_a_thread() -> u64 {
    spawn(&STACKS[0], exit_now, 7).expect("a thread");
    let slept = sleep(60_000); // the thread ends the program long before
    println!("threads: not reached {}", slept);
    0
}

fn write_null(_: u64) -> u64 {
    sleep(30);
    unsafe { (0 as *mut u8).write_volatile(1) };
    0
}

fn fault_in_a_thread() -> u64 {
    spawn(&STACKS[0], write_null, 0).expect("a thread");
    loop {
        core::hint::spin_loop();
    }
}

fn forever(_: u64) -> u64 {
    loop {
        core::hint::spin_loop();
    }
}

fn spin() -> u64 {
    for stack in &STACKS[..3] {
        spawn(stack, forever, 0).expect("a thread");
    }
    println!("threads: spinning");
    forever(0)
}

static FLAG: AtomicU32 = AtomicU32::new(0);

fn set_flag(_: u64) -> u64 {
    sleep(50);
    FLAG.store(1, Ordering::SeqCst);
    futex_wake(&FLAG, 1) as u64
}

fn futex() -> u64 {
    // a word that is not what we expect: no sleep
    println!(
        "threads: wait for 5 on {} -> {}",
        FLAG.load(Ordering::SeqCst),
        futex_wait(&FLAG, 5)
    );
    let thread = spawn(&STACKS[0], set_flag, 0).expect("a thread");
    println!("threads: sleeping on 0");
    let mut rounds = 0;
    while FLAG.load(Ordering::SeqCst) == 0 {
        futex_wait(&FLAG, 0);
        rounds += 1;
    }
    println!(
        "threads: woken, flag is {}, after {} sleep(s)",
        FLAG.load(Ordering::SeqCst),
        rounds
    );
    println!("threads: the other thread woke {:?} sleeper(s)", thread.join());
    0
}

fn nothing(_: u64) -> u64 {
    sleep(200);
    0
}

fn many() -> u64 {
    let mut started = 0;
    let mut last = 0;
    for stack in STACKS.iter() {
        match spawn(stack, nothing, 0) {
            Ok(_) => started += 1,
            Err(error) => {
                last = error;
                break;
            }
        }
    }
    println!("threads: {} started, then {}", started, last);
    println!("threads: the seventeenth: {:?}", spawn(&EXTRA, nothing, 0).err());
    println!("threads: a stack twice: {:?}", spawn(&STACKS[0], nothing, 0).err());
    0
}

fn bad_create() -> u64 {
    let kernel = 0xFFFF_FFFF_8000_0000u64;
    let entry = syscall(ulib::THREAD_CREATE, kernel, 0x7000_0000, 0, 0);
    let stack = syscall(ulib::THREAD_CREATE, main as *const () as u64, kernel, 0, 0);
    let none = syscall(ulib::THREAD_CREATE, main as *const () as u64, 0, 0, 0);
    println!(
        "threads: kernel entry {}, kernel stack {}, no stack {}",
        entry, stack, none
    );
    0
}

fn bad_futex() -> u64 {
    let word = AtomicU32::new(0);
    let wrong = syscall(ulib::FUTEX_WAIT, word.as_ptr() as u64 + 1, 0, 0, 0);
    let kernel = syscall(ulib::FUTEX_WAIT, 0xFFFF_FFFF_8000_0000, 0, 0, 0);
    let null = syscall(ulib::FUTEX_WAIT, 0, 0, 0, 0);
    println!("threads: unaligned {}, kernel address {}, null {}", wrong, kernel, null);
    0
}
