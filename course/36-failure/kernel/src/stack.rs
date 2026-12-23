//! Kernel stacks with a guard page - and the addresses of stacks that are given back are used again (chapter 35).
//!
//! A stack grows down. When it outgrows its memory, it silently overwrites whatever lies below it - unless nothing
//! lies below it. So every stack gets one page under it that is deliberately left unmapped, the *guard page*: the
//! first push past the end touches it and the CPU raises a page fault on the spot.
//!
//! The stacks live in an area of their own (entry 510 of the PML4, 512 GiB), one after the other, each with its
//! guard page. Their pages are frames from the frame allocator, mapped with `paging::map`.
//!
//! **Giving a stack back (chapter 35).** Until chapter 34 the addresses of a stack that was given back were never used again: the CPUs
//! have cached what they mapped to, and nobody told them (chapter 35's `tlb.rs`). That cost a page table for every 2 MiB of addresses
//! ever used - about one frame per 50 programs - and made every test that counts frames across a few programs depend on where in the
//! area the next stack happened to lie (bug #36); `prepare` papered over it for the first 64 MiB, about 1800 stacks of a thread.
//! Now `free` takes the pages out of the tables and puts the stack on a list of *pending* ones; `settle` makes every CPU forget
//! the translations (`tlb::shootdown`), gives the frames back, and only then lets the addresses be used again. A stack comes back with
//! the same addresses, with fresh zeroed frames behind them: the number of page tables stays what the *largest number of stacks alive at
//! once* needed, however many threads have come and gone.

use crate::interrupts::{self, without_interrupts};
use crate::mem::{PAGE_SIZE, PhysAddr};
use crate::paging::{self, Flags, MapError};
use crate::{pmm, tlb};
use alloc::vec::Vec;
use core::sync::atomic::{AtomicU64, Ordering};
use spin::Mutex;

/// The stack addresses whose page tables `prepare` makes: 64 MiB, about 1800 stacks of a thread. (With the addresses used again, the
/// kernel stays far inside them; `prepare` keeps the frame count of the first few tests from moving when a table is made.)
const PREPARED: u64 = 64 * 1024 * 1024;

const AREA_START: u64 = 0xFFFF_FF00_0000_0000;
const AREA_END: u64 = 0xFFFF_FF80_0000_0000;

/// Where the next *new* stack's guard page goes - used only when no stack that was given back has the size that is asked for.
static NEXT: AtomicU64 = AtomicU64::new(AREA_START);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Stack {
    /// The lowest address of the guard page; the stack's memory starts one page above.
    pub guard: u64,
    /// The first stack pointer: one past the highest byte (16-byte aligned, as the ABI wants).
    pub top: u64,
    /// How many pages the stack has (the guard page not counted).
    pub pages: u64,
}

/// A stack that is out of the tables, but whose old translations other CPUs may still hold; its frames are not given back yet.
struct Pending {
    stack: Stack,
    frames: Vec<PhysAddr>,
}

struct Pool {
    /// Given back and settled: the addresses can be used again.
    free: Vec<Stack>,
    /// Given back, not settled.
    pending: Vec<Pending>,
}

static POOL: Mutex<Pool> = Mutex::new(Pool {
    free: Vec::new(),
    pending: Vec::new(),
});

/// Makes the page tables for the first `PREPARED` bytes of the stack area: a page is mapped at the start of each 2 MiB and unmapped
/// again - the tables stay (`paging::unmap` does not give them back). Called once, after `paging::init`.
pub fn prepare() {
    let mut address = AREA_START;
    while address < AREA_START + PREPARED {
        let frame = pmm::alloc_frame_zeroed().expect("a frame for a page table of the stack area");
        paging::map(address, frame, Flags::DATA).expect("a page table of the stack area");
        if let Some(frame) = paging::unmap(address) {
            pmm::free_frame(frame);
        }
        address += 2 * 1024 * 1024;
    }
}

/// A stack of `pages` pages of 4 KiB, with an unmapped guard page below it. The addresses of a stack that was given back and
/// settled, with the same number of pages, are used first.
pub fn alloc(pages: u64) -> Result<Stack, MapError> {
    let size = (pages + 1) * PAGE_SIZE; // the guard page takes address space, but no frame
    let reused = without_interrupts(|| {
        let mut pool = POOL.lock();
        let at = pool.free.iter().position(|stack| stack.pages == pages);
        at.map(|at| pool.free.swap_remove(at))
    });
    let stack = reused.unwrap_or_else(|| {
        let guard = NEXT.fetch_add(size, Ordering::Relaxed);
        assert!(guard + size <= AREA_END, "the stack area is full");
        Stack {
            guard,
            top: guard + size,
            pages,
        }
    });
    for page in 1..=pages {
        let frame = match pmm::alloc_frame_zeroed() {
            Some(frame) => frame,
            None => {
                give_up(stack, page - 1);
                return Err(MapError::OutOfFrames);
            }
        };
        if let Err(error) = paging::map(stack.guard + page * PAGE_SIZE, frame, Flags::DATA) {
            pmm::free_frame(frame);
            give_up(stack, page - 1);
            return Err(error);
        }
    }
    Ok(stack)
}

/// `alloc` failed after `done` pages: the pages that are there go back, and so does the address - at once: nobody has used it.
fn give_up(stack: Stack, done: u64) {
    for page in 1..=done {
        if let Some(frame) = paging::unmap(stack.guard + page * PAGE_SIZE) {
            pmm::free_frame(frame);
        }
    }
    without_interrupts(|| POOL.lock().free.push(stack));
}

/// Takes the stack out of the tables. Its frames and its addresses are **not** available yet: other CPUs may still hold the translations
/// - `settle` (the thread that reaps ended threads calls it) shoots them down first. Does not wait, so it can be called with interrupts off.
pub fn free(stack: Stack) {
    let mut frames = Vec::with_capacity(stack.pages as usize);
    let mut page = stack.guard + PAGE_SIZE;
    while page < stack.top {
        if let Some(frame) = paging::unmap(page) {
            frames.push(frame);
        }
        page += PAGE_SIZE;
    }
    without_interrupts(|| POOL.lock().pending.push(Pending { stack, frames }));
}

/// Makes every CPU forget the pages of the stacks that were given back, then returns their frames and releases their addresses.
/// Waits for the other CPUs (a shootdown), so it does nothing - and says 0 - when interrupts are off (the caller holds a lock, as
/// `thread::create` does while it makes a thread): the stacks stay pending until the next call with interrupts on. Returns how many it settled.
pub fn settle() -> usize {
    if !interrupts::enabled() {
        return 0;
    }
    let pending: Vec<Pending> = without_interrupts(|| core::mem::take(&mut POOL.lock().pending));
    if pending.is_empty() {
        return 0;
    }
    let mut pages = Vec::new();
    for item in &pending {
        pages.extend((1..=item.stack.pages).map(|page| item.stack.guard + page * PAGE_SIZE));
    }
    tlb::shootdown(&pages);
    let count = pending.len();
    for item in pending {
        for frame in item.frames {
            pmm::free_frame(frame);
        }
        without_interrupts(|| POOL.lock().free.push(item.stack));
    }
    count
}

/// How many stacks wait to be settled (for the tests).
#[cfg(test)]
fn pending() -> usize {
    without_interrupts(|| POOL.lock().pending.len())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{smp, task};

    #[test_case]
    fn the_stack_is_mapped_and_its_guard_page_is_not() {
        let stack = alloc(4).unwrap();
        assert_eq!(stack.top % 16, 0);
        assert_eq!(paging::translate(stack.guard), None);
        for page in 1..=4 {
            assert_eq!(paging::flags(stack.guard + page * PAGE_SIZE), Some(Flags::DATA));
        }
        unsafe { ((stack.top - 8) as *mut u64).write_volatile(42) }; // the highest word is ours
        let next = alloc(1).unwrap();
        assert!(next.guard >= stack.top || next.top <= stack.guard, "stacks overlap");
        free(stack);
        free(next);
        settle();
    }

    #[test_case]
    fn a_stack_given_back_and_settled_comes_back_with_the_same_addresses_and_fresh_frames() {
        let frames = pmm::free_frames();
        let first = alloc(5).unwrap();
        unsafe { ((first.top - 8) as *mut u64).write_volatile(0xDEAD_BEEF) };
        unsafe { ((first.guard + PAGE_SIZE) as *mut u64).write_volatile(0xFEED) }; // the lowest word, too
        free(first);
        assert_eq!(paging::translate(first.top - 8), None, "out of the tables at once");
        assert_eq!(pending(), 1);
        assert!(
            pmm::free_frames() < frames + 5,
            "its frames are not given back before the other CPUs have forgotten it"
        );
        assert_eq!(settle(), 1);
        assert_eq!(pmm::free_frames(), frames);
        let again = alloc(5).unwrap();
        assert_eq!(again, first, "the same stack");
        assert_eq!(
            unsafe { ((again.top - 8) as *const u64).read_volatile() },
            0,
            "a fresh frame: nothing of the old thread is there"
        );
        assert_eq!(unsafe { ((again.guard + PAGE_SIZE) as *const u64).read_volatile() }, 0);
        // a stack of another size does not take its place
        let other = alloc(6).unwrap();
        assert_ne!(other.guard, again.guard);
        free(again);
        free(other);
        settle();
        assert_eq!(pmm::free_frames(), frames);
    }

    #[test_case]
    fn a_stack_that_cannot_be_made_gives_back_what_it_took() {
        // all frames but a few: the stack of 8 pages cannot be made, and nothing stays taken
        let frames = pmm::free_frames();
        let mut hoard = Vec::new();
        while pmm::free_frames() > 4 {
            hoard.push(pmm::alloc_frame_zeroed().unwrap());
        }
        assert!(alloc(8).is_err());
        assert_eq!(pmm::free_frames(), 4, "the frames it took are back");
        for frame in hoard {
            pmm::free_frame(frame);
        }
        assert_eq!(pmm::free_frames(), frames);
        // and its address can be used: the next one is made
        let stack = alloc(8).unwrap();
        free(stack);
        settle();
    }

    #[test_case]
    fn threads_made_and_ended_over_and_over_cost_no_frames_and_the_addresses_stay_few() {
        // 3000 threads of 8 pages + guard are 105 MiB of addresses - more than the 64 MiB that `prepare` made tables for (about 1800
        // threads, bug #36): before chapter 35 the free frames drifted from there on, and the area filled up for good
        let frames = pmm::free_frames();
        let next = NEXT.load(Ordering::Relaxed);
        for _ in 0..3000 {
            let thread = task::spawn("short", || {});
            task::join(thread);
        }
        settle(); // (`join` settled the stacks of the threads it reaped; this is for the very last)
        assert_eq!(pending(), 0);
        assert_eq!(
            pmm::free_frames(),
            frames,
            "not one frame - not for a page table either"
        );
        let used = NEXT.load(Ordering::Relaxed) - next;
        assert!(
            used < 64 * (8 + 1) * PAGE_SIZE,
            "{} bytes of new addresses for 3000 threads one after the other",
            used
        );
    }

    #[test_case]
    fn threads_alive_at_the_same_time_get_different_stacks_and_all_come_back() {
        let frames = pmm::free_frames();
        let stacks: Vec<Stack> = (0..40).map(|_| alloc(8).unwrap()).collect();
        for (i, a) in stacks.iter().enumerate() {
            for b in &stacks[i + 1..] {
                assert!(a.top <= b.guard || b.top <= a.guard, "{:?} and {:?} overlap", a, b);
            }
        }
        for stack in stacks {
            free(stack);
        }
        assert_eq!(settle(), 40);
        assert_eq!(pmm::free_frames(), frames);
    }

    #[test_case]
    fn another_cpu_that_ran_on_a_stack_does_not_see_the_old_frames_when_the_addresses_come_back() {
        // the case the chapter is about: CPU k touches the stack, the stack is given back and made again with new frames - with
        // a new word in the same place. Without the shootdown the CPU would read the *old* frame: a frame that has been given back
        for cpu in 0..smp::online() {
            let stack = alloc(2).unwrap();
            let word = stack.top - 8;
            unsafe { (word as *mut u64).write_volatile(0xAAAA) };
            let seen = smp::run_on(cpu, move || unsafe { (word as *const u64).read_volatile() }).unwrap();
            assert_eq!(seen, 0xAAAA);
            free(stack);
            assert_eq!(settle(), 1);
            let again = alloc(2).unwrap();
            assert_eq!(again, stack);
            unsafe { (word as *mut u64).write_volatile(0xBBBB) };
            let seen = smp::run_on(cpu, move || unsafe { (word as *const u64).read_volatile() }).unwrap();
            assert_eq!(seen, 0xBBBB, "CPU {} still sees the old frame", cpu);
            free(again);
            settle();
        }
    }
}
