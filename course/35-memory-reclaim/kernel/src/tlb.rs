//! TLB shootdown (chapter 35): making *every* CPU forget a translation.
//!
//! To turn a virtual address into a physical one the CPU walks four tables - and keeps the result in a cache of its own, the **TLB**
//! (translation lookaside buffer), because the walk costs four memory reads. When the kernel changes a table entry, the CPU that made
//! the change forgets the old translation with `invlpg`. **The other CPUs do not**: each has a TLB of its own, and nothing tells
//! it that an entry in memory changed (Intel SDM Vol. 3A, section 4.10 - own knowledge, the manual was not read; the test below shows it
//! on this machine). A CPU that touched an address earlier goes on using the old frame for it, as long as the entry stays in its TLB.
//!
//! That is harmless as long as nobody *uses* the address again. It is a crash - or worse, a leak - when somebody does: the address is
//! given to a new stack, and the CPU that ran the old thread reads and writes the frame that the *old* stack had, a frame that
//! somebody else may own by now. Until this chapter the kernel therefore never used a stack's addresses again (bug #36, `stack.rs`).
//!
//! The cure is a **shootdown**: the CPU that changes the tables sends an inter-processor interrupt (chapters 14 and 15: `smp::run_on`) to
//! every CPU, and the handler there executes `invlpg` for the addresses - and the sender waits until all have. Only then may the
//! address, or the *frame* behind it, be used for something else.
//!
//! **Rules.** `shootdown` waits for the other CPUs, so (1) the caller must have interrupts *on* - two CPUs that wait for each other with
//! interrupts off would wait for ever - and (2) it must hold no lock that a CPU could be waiting for with interrupts off (the page table
//! lock, the heap, the scheduler). The order is always: change the tables, shoot down, *then* free the frames.

use crate::{interrupts, smp};
use alloc::vec::Vec;
use core::arch::asm;

/// More pages than this are not forgotten one by one: the CPU reloads CR3, which drops all translations of the tables in use (the
/// kernel's own pages with them - they are looked up again at the next touch).
const FLUSH_ALL_FROM: usize = 32;

/// `invlpg`: this CPU forgets the translation of the page that holds `address` (and the cached upper levels of its walk).
pub fn invalidate_page_here(address: u64) {
    unsafe { asm!("invlpg [{}]", in(reg) address, options(nostack, preserves_flags)) };
}

/// This CPU forgets all its translations: reloading CR3 does that (except for pages marked global - the kernel's own do not use that bit).
fn flush_all_here() {
    unsafe {
        asm!("mov {tmp}, cr3", "mov cr3, {tmp}", tmp = out(reg) _, options(nostack, preserves_flags));
    }
}

/// What the handler of the wake-up interrupt runs on each CPU: forget these pages (all, if there are many).
fn forget_here(pages: &[u64]) {
    if pages.len() > FLUSH_ALL_FROM {
        flush_all_here();
    } else {
        for &page in pages {
            invalidate_page_here(page);
        }
    }
}

/// How many shootdowns were made, and how many CPUs were asked in all - for the tests (and for curiosity).
static SHOOTDOWNS: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);

/// Every CPU - this one too - forgets the translations of `pages`; returns when they all have. See the rules at the top.
///
/// This CPU is asked like the others, through its own mailbox: a thread can be moved to another CPU by the timer at any moment, so
/// "the CPU I am on" is not a stable idea - the translations of *every* CPU must go.
pub fn shootdown(pages: &[u64]) {
    if pages.is_empty() {
        return;
    }
    assert!(
        interrupts::enabled(),
        "a shootdown waits for the other CPUs: interrupts must be on"
    );
    SHOOTDOWNS.fetch_add(1, core::sync::atomic::Ordering::Relaxed);
    for cpu in 0..smp::online() {
        let list: Vec<u64> = pages.to_vec();
        smp::run_on(cpu, move || forget_here(&list));
    }
}

/// How many shootdowns the kernel has made since boot.
#[cfg(test)]
pub fn count() -> u64 {
    SHOOTDOWNS.load(core::sync::atomic::Ordering::Relaxed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mem::{PAGE_SIZE, PhysAddr};
    use crate::paging::{self, Flags};
    use crate::pmm;

    /// A page nobody uses: in the kernel's half (every address space has its tables), below the area of the kernel stacks.
    const PAGE: u64 = 0xFFFF_FE00_0000_0000;

    /// The word at `PAGE` as CPU `cpu` sees it - read by that CPU itself, in the handler of the wake-up interrupt.
    fn read_on(cpu: usize) -> u64 {
        smp::run_on(cpu, || unsafe { (PAGE as *const u64).read_volatile() }).expect("the CPU runs")
    }

    fn frame_with(value: u64) -> PhysAddr {
        let frame = pmm::alloc_frame_zeroed().expect("a frame");
        unsafe { frame.as_mut_ptr::<u64>().write_volatile(value) };
        frame
    }

    /// Changes the mapping of `PAGE` *on CPU 0* (in the handler there): that CPU forgets the old translation (`unmap` does `invlpg`),
    /// the others are not told. (Done there, not here: a thread can be moved to another CPU between two lines.)
    fn remap_on_cpu_0(new: PhysAddr) -> PhysAddr {
        smp::run_on(0, move || {
            let old = paging::unmap(PAGE).expect("it was mapped");
            paging::map(PAGE, new, Flags::DATA).unwrap();
            old
        })
        .expect("CPU 0 runs")
    }

    #[test_case]
    fn another_cpu_goes_on_using_a_translation_that_cpu_0_has_dropped_until_it_is_shot_down() {
        // What a CPU does with a translation it has is its own business: it may *keep* it (that is the danger), but nothing makes it keep
        // it - another thread's accesses can push it out of the TLB, a switch of the tables flushes it. So the test does not claim that a
        // given CPU is stale in a given try; it tries up to 50 times and claims that **some CPU was stale in at least one try** (this
        // is the first version's flaw: it demanded it of every CPU in every try, passed in 11 runs of the SMP series of chapter 35 and failed in
        // one run of chapter 36 - the number of such runs I made is not large enough to say how often)
        // - and that after the shootdown **no CPU ever** is, in every try. (The second half is the one the kernel depends on.)
        let cpus = smp::online();
        let mut stale_seen = false;
        for _try in 0..50 {
            let (old, new) = (frame_with(0x01D), frame_with(0x0E7));
            paging::map(PAGE, old, Flags::DATA).unwrap();
            // every CPU reads the word: now each has the translation in its TLB
            for cpu in 0..cpus {
                assert_eq!(read_on(cpu), 0x01D);
            }
            assert_eq!(remap_on_cpu_0(new), old);
            // CPU 0 made the change and has dropped the old translation itself; the others - if there are others - may not have
            assert_eq!(read_on(0), 0x0E7, "CPU 0 made the change");
            for cpu in 1..cpus {
                if read_on(cpu) == 0x01D {
                    stale_seen = true;
                }
            }
            // the shootdown: now every CPU sees the new one
            shootdown(&[PAGE]);
            for cpu in 0..cpus {
                assert_eq!(read_on(cpu), 0x0E7, "CPU {} after the shootdown", cpu);
            }
            paging::unmap(PAGE);
            shootdown(&[PAGE]);
            pmm::free_frame(old);
            pmm::free_frame(new);
            if stale_seen && _try >= 4 {
                break; // seen, and the second half checked a few times
            }
        }
        assert!(
            stale_seen || cpus == 1,
            "in 50 tries not one of the {} CPUs held the old translation - the TLB is per CPU, this should be seen",
            cpus
        );
    }

    #[test_case]
    fn a_shootdown_of_many_pages_flushes_everything_and_of_none_does_nothing() {
        let before = count();
        shootdown(&[]);
        assert_eq!(count(), before, "no pages, no shootdown");
        let (old, new) = (frame_with(5), frame_with(6));
        paging::map(PAGE, old, Flags::DATA).unwrap();
        let cpus = smp::online();
        for cpu in 0..cpus {
            assert_eq!(read_on(cpu), 5);
        }
        remap_on_cpu_0(new);
        // 100 pages named - more than FLUSH_ALL_FROM: the CPUs reload CR3, and the page that matters is not even among them
        let many: Vec<u64> = (1..=100).map(|n| PAGE + n * PAGE_SIZE).collect();
        shootdown(&many);
        for cpu in 0..cpus {
            assert_eq!(read_on(cpu), 6, "CPU {}: a full flush forgets this page too", cpu);
        }
        paging::unmap(PAGE);
        shootdown(&[PAGE]);
        pmm::free_frame(old);
        pmm::free_frame(new);
    }

    #[test_case]
    fn shootdowns_from_several_threads_at_the_same_time_all_finish() {
        // threads on different CPUs shoot down in loops while the others do the same: with interrupts on while they wait, nobody waits for ever
        let done = alloc::sync::Arc::new(core::sync::atomic::AtomicUsize::new(0));
        let threads: Vec<_> = (0..4u64)
            .map(|k| {
                let done = done.clone();
                crate::task::spawn("shooter", move || {
                    for round in 0..50u64 {
                        shootdown(&[PAGE + (k * 100 + round) * PAGE_SIZE]);
                    }
                    done.fetch_add(1, core::sync::atomic::Ordering::SeqCst);
                })
            })
            .collect();
        for thread in threads {
            crate::task::join(thread);
        }
        assert_eq!(done.load(core::sync::atomic::Ordering::SeqCst), 4);
    }

    #[test_case]
    fn every_shootdown_is_counted_and_asking_for_no_pages_is_not_one() {
        let before = count();
        shootdown(&[]);
        assert_eq!(count(), before, "no pages, no shootdown");
        shootdown(&[PAGE]);
        assert!(count() > before, "a shootdown that nobody counted");
    }
}
