//! The kernel and the memory of programs (chapter 34): SMEP, SMAP, and the only places where the kernel touches user memory.
//!
//! Until now the kernel could do anything with the memory of a program: read it, write it, even *run* it. Nothing in the CPU
//! stopped it, because a page that has the USER bit set is as good as any other for code in ring 0. That is a gift to an attacker: if a
//! bug of the kernel can be made to jump to an address, the attacker puts the code *there* - in a page of their own program, where they
//! can write whatever they like - and the kernel runs it with the rights of the kernel. And if a bug makes the kernel read through a
//! pointer from the program, the kernel reads what the attacker prepared. Two bits of `CR4` close both doors (Intel SDM Vol. 3A, section 4.6):
//!
//! - **SMEP**, *supervisor-mode execution prevention* (CR4 bit 20): the kernel may not fetch an instruction from a page with the USER bit.
//! - **SMAP**, *supervisor-mode access prevention* (CR4 bit 21): the kernel may not read or write a page with the USER bit - *unless* the
//!   `AC` flag of RFLAGS is set. Two instructions, `stac` and `clac`, set and clear it, so that the kernel opens the door for the
//!   few instructions that copy a program's bytes - and closes it again.
//!
//! The violation is an ordinary page fault ("protection violation", from kernel mode): the handler of chapter 5 reports it.
//! The CPU has to *offer* the two features: bits 7 (SMEP) and 20 (SMAP) of `EBX` of CPUID leaf 7. QEMU's `qemu64` does not, so
//! `run-qemu.sh` asks for them (`-cpu qemu64,+smep,+smap,+xsave,+xsaveopt,+avx`); on a CPU without them the kernel runs as before and says so.
//!
//! **What this makes of the kernel's own code.** Until now `user_bytes` handed out `&'static [u8]` - a slice into the program's memory
//! that lived as long as the call, and over a `read` that waits for a keystroke that can be a long time. With SMAP such a slice cannot exist:
//! the door would have to stay open while the thread sleeps and others run. So the kernel *copies*: `copy_from_user` and `copy_to_user`
//! open the door, copy, close the door, with interrupts off meanwhile (a timer interrupt in between would run a handler with the door
//! open), and the slow work happens on the kernel's own buffer in between. The pages are checked *and populated* first (chapter 23's
//! demand paging) - a copy never faults.

use crate::paging::Flags;
use crate::user::range_allows;
use crate::{interrupts, smp};
use alloc::vec::Vec;
use core::arch::asm;
use core::arch::x86_64::{__cpuid, __cpuid_count};
use core::sync::atomic::{AtomicBool, Ordering};

/// CR4 bit 20: the kernel may not execute pages that have the USER bit.
const CR4_SMEP: u64 = 1 << 20;
/// CR4 bit 21: the kernel may not access pages that have the USER bit, unless RFLAGS.AC is set.
const CR4_SMAP: u64 = 1 << 21;
/// CPUID leaf 7, EBX, bit 7.
const CPUID_SMEP: u32 = 1 << 7;
/// CPUID leaf 7, EBX, bit 20.
const CPUID_SMAP: u32 = 1 << 20;
/// Bit 18 of RFLAGS: with SMAP on, "the kernel may touch user pages".
const RFLAGS_AC: u64 = 1 << 18;

/// What this machine's CPU offers (and the kernel switched on).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Features {
    pub smep: bool,
    pub smap: bool,
}

/// What CPUID says: leaf 7 exists only if leaf 0 says that the highest leaf is at least 7.
pub fn cpu_features() -> Features {
    #[allow(unused_unsafe)] // `__cpuid` is safe on newer toolchains
    let highest = unsafe { __cpuid(0) }.eax;
    if highest < 7 {
        return Features {
            smep: false,
            smap: false,
        };
    }
    #[allow(unused_unsafe)]
    let ebx = unsafe { __cpuid_count(7, 0) }.ebx;
    Features {
        smep: ebx & CPUID_SMEP != 0,
        smap: ebx & CPUID_SMAP != 0,
    }
}

/// Whether the kernel uses `stac`/`clac`: set by `init` on the first CPU (every CPU has the same features), read at every copy.
static SMAP_ON: AtomicBool = AtomicBool::new(false);

/// Turns SMEP and SMAP on in *this* CPU, as far as it has them: every CPU does it for itself, the bits are in its own CR4. Returns what is on.
pub fn init() -> Features {
    let features = cpu_features();
    let mut cr4 = read_cr4();
    if features.smep {
        cr4 |= CR4_SMEP;
    }
    if features.smap {
        cr4 |= CR4_SMAP;
        SMAP_ON.store(true, Ordering::SeqCst);
    }
    unsafe { asm!("mov cr4, {}", in(reg) cr4, options(nostack, preserves_flags)) };
    features
}

fn read_cr4() -> u64 {
    let value: u64;
    unsafe { asm!("mov {}, cr4", out(reg) value, options(nomem, nostack, preserves_flags)) };
    value
}

/// RFLAGS of this CPU (the tests look at the AC flag).
#[cfg(test)]
fn read_rflags() -> u64 {
    let value: u64;
    unsafe { asm!("pushfq", "pop {}", out(reg) value) };
    value
}

/// Runs `f` with the door to user memory open - `stac` before, `clac` after - and with interrupts off in between: no handler may run while the
/// door is open, and `f` must be short and must not wait, fault, or take a lock.
///
/// (No `nomem` on the two instructions: that would let the compiler move the copy in `f` across them.)
fn with_user_access<T>(f: impl FnOnce() -> T) -> T {
    interrupts::without_interrupts(|| {
        let smap = SMAP_ON.load(Ordering::Relaxed);
        if smap {
            unsafe { asm!("stac", options(nostack)) };
        }
        let result = f();
        if smap {
            unsafe { asm!("clac", options(nostack)) };
        }
        result
    })
}

/// Whether the program may read all of `address..address + length`: in the lower half, on pages it may use. (The pages that are the
/// heap and not yet touched are mapped now, chapter 23.) An empty range is always fine: nobody looks at the address.
pub fn readable(address: u64, length: u64) -> bool {
    length == 0 || range_allows(address, length, Flags::USER)
}

/// The same for memory the kernel is to *write*: the program must be allowed to write there too. Else the kernel would write into the
/// program's read-only code for anyone who asks.
pub fn writable(address: u64, length: u64) -> bool {
    length == 0 || range_allows(address, length, Flags::USER_WRITABLE)
}

/// A copy of `length` bytes of the program's memory, or `None` if the program may not read them all.
pub fn copy_from_user(address: u64, length: u64) -> Option<Vec<u8>> {
    if !readable(address, length) {
        return None;
    }
    let mut bytes = alloc::vec![0u8; length as usize];
    if length > 0 {
        with_user_access(|| unsafe {
            core::ptr::copy_nonoverlapping(address as *const u8, bytes.as_mut_ptr(), bytes.len());
        });
    }
    Some(bytes)
}

/// Writes `bytes` into the program's memory at `address`. `false` (and nothing written) if the program may not write them all.
pub fn copy_to_user(address: u64, bytes: &[u8]) -> bool {
    if !writable(address, bytes.len() as u64) {
        return false;
    }
    if !bytes.is_empty() {
        with_user_access(|| unsafe {
            core::ptr::copy_nonoverlapping(bytes.as_ptr(), address as *mut u8, bytes.len());
        });
    }
    true
}

/// The 32-bit word at `address` - for the futex, which looks at it under its lock (so the page must be there already: `readable` first).
pub fn load_user_u32(address: u64) -> u32 {
    with_user_access(|| unsafe { core::sync::atomic::AtomicU32::from_ptr(address as *mut u32).load(Ordering::SeqCst) })
}

/// The test boots that crash on purpose (`fault=smap`, `fault=smep`): the kernel reads a user page without opening the door - and
/// jumps into a user page. Each must end in the page fault handler.
pub mod provoke {
    use crate::mem::PAGE_SIZE;
    use crate::paging::{self, Flags};
    use crate::{pmm, println};
    use core::arch::asm;

    /// A page of its own in the lower half that no program uses (the kernel's tables have nothing there at this point).
    const PAGE: u64 = 0x0000_0000_6000_0000;

    fn user_page(code: bool) -> u64 {
        let frame = pmm::alloc_frame_zeroed().expect("a frame");
        paging::map(PAGE, frame, if code { Flags::USER_CODE } else { Flags::USER_DATA }).expect("a page");
        // a `ret` at the start, written through the kernel's own mapping of the frame (not through the user address)
        unsafe { frame.as_mut_ptr::<u8>().write_volatile(0xC3) };
        let _ = PAGE_SIZE;
        PAGE
    }

    /// The kernel *reads* a byte of a user page - without `stac`. With SMAP on this is a protection violation.
    pub fn read_user_page() -> ! {
        let page = user_page(false);
        println!("The kernel reads a byte of a user page without opening the door ...");
        let byte = unsafe { (page as *const u8).read_volatile() };
        panic!("the read of a user page went through (SMAP is off): byte {:#x}", byte);
    }

    /// The kernel *calls* code in a user page. With SMEP on the fetch is a protection violation.
    pub fn run_user_page() -> ! {
        let page = user_page(true);
        println!("The kernel calls code in a user page ...");
        unsafe { asm!("call {}", in(reg) page, clobber_abi("C")) };
        panic!("the call into a user page went through (SMEP is off)");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::address_space::AddressSpace;
    use crate::mem::PAGE_SIZE;
    use crate::{pmm, task};

    const A: u64 = 0x40_0000;
    const B: u64 = A + PAGE_SIZE;

    #[test_case]
    fn the_cpu_offers_smep_and_smap_and_every_cpu_has_them_switched_on() {
        // `-cpu qemu64,+smep,+smap`: if CPUID says no, the course's machine is not the one it should be - this must fail, not skip
        let features = cpu_features();
        assert!(
            features.smep && features.smap,
            "{:?}: run-qemu.sh asks QEMU for +smep,+smap",
            features
        );
        for cpu in 0..smp::online() {
            let cr4 = smp::run_on(cpu, read_cr4).expect("the CPU runs");
            assert_eq!(
                cr4 & (CR4_SMEP | CR4_SMAP),
                CR4_SMEP | CR4_SMAP,
                "CPU {}: CR4 {:#x}",
                cpu,
                cr4
            );
        }
        assert!(SMAP_ON.load(Ordering::SeqCst));
    }

    /// Runs `f` on a thread that has the address space with: A - a page the program may write (`pattern` in its first bytes), B - a page it
    /// may only read.
    fn in_a_program<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> (T, AddressSpace) {
        let mut space = AddressSpace::new().unwrap();
        space.map_fresh(A, Flags::USER_DATA).unwrap();
        space.map_fresh(B, Flags::USER_READ_ONLY).unwrap();
        space.write(A, b"hello, kernel").unwrap();
        space.write(B, b"read only").unwrap();
        let cell = alloc::sync::Arc::new(spin::Mutex::new(None));
        let put = cell.clone();
        let thread = task::spawn_in("copy", space.root(), move || *put.lock() = Some(f()));
        task::join(thread);
        let result = cell.lock().take().expect("the thread ran");
        (result, space)
    }

    #[test_case]
    fn the_kernel_copies_bytes_in_and_out_of_a_programs_pages() {
        let (results, space) = in_a_program(|| {
            let read = copy_from_user(A, 5);
            let wrote = copy_to_user(A + 7, b"YAK");
            let across = copy_from_user(A + PAGE_SIZE - 2, 4); // the end of A and the start of B: both are readable
            let empty = copy_from_user(0, 0); // an empty range is nobody's business
            (read, wrote, across, empty)
        });
        assert_eq!(results.0.as_deref(), Some(&b"hello"[..]));
        assert!(results.1);
        assert_eq!(results.2.map(|bytes| bytes.len()), Some(4));
        assert_eq!(results.3.as_deref(), Some(&[][..]));
        let mut back = [0u8; 13];
        space.read(A, &mut back).unwrap();
        assert_eq!(&back, b"hello, YAKnel");
    }

    #[test_case]
    fn the_kernel_does_not_write_where_the_program_may_not_or_read_what_it_may_not_have() {
        let (results, space) = in_a_program(|| {
            (
                copy_to_user(B, b"X"),                              // a page the program may only read
                copy_to_user(A + PAGE_SIZE - 1, b"XY"),             // runs into it
                copy_from_user(0xFFFF_8000_0000_0000, 8).is_none(), // a kernel address
                copy_from_user(u64::MAX - 3, 8).is_none(),          // wraps
                copy_from_user(0x1000, 8).is_none(),                // nothing there
            )
        });
        assert_eq!(results, (false, false, true, true, true));
        let mut back = [0u8; 9];
        space.read(B, &mut back).unwrap();
        assert_eq!(&back, b"read only", "nothing was written");
        let mut last = [0u8; 1];
        space.read(A + PAGE_SIZE - 1, &mut last).unwrap();
        assert_eq!(last, [0], "not even the part that fits");
    }

    #[test_case]
    fn the_door_is_closed_again_after_a_copy_and_interrupts_are_as_they_were() {
        let (flags, _space) = in_a_program(|| {
            let before = interrupts::enabled();
            let _ = copy_from_user(A, 5);
            let _ = copy_to_user(A, b"x");
            let _ = load_user_u32(A);
            (read_rflags() & RFLAGS_AC, before, interrupts::enabled())
        });
        assert_eq!(flags.0, 0, "RFLAGS.AC is set after a copy: the door stays open");
        assert_eq!(flags.1, flags.2, "interrupts");
    }

    #[test_case]
    fn the_futex_word_is_read_with_the_door_opened_for_it() {
        let (word, _space) = in_a_program(|| load_user_u32(A));
        assert_eq!(word, u32::from_le_bytes(*b"hell"));
    }

    #[test_case]
    fn a_copy_does_not_lose_a_frame() {
        let before = pmm::free_frames();
        let (_, space) = in_a_program(|| {
            for _ in 0..100 {
                let bytes = copy_from_user(A, 13).unwrap();
                assert!(copy_to_user(A, &bytes));
            }
        });
        drop(space);
        assert_eq!(pmm::free_frames(), before);
    }
}
