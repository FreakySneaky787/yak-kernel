//! The floating point registers (chapter 24).
//!
//! A CPU has two sets of registers for numbers that are not integers: the eight 80-bit registers of the old x87 FPU
//! and, since the Pentium III and the x86-64 baseline, sixteen 128-bit registers `xmm0`-`xmm15` of SSE, which
//! compilers use for `f32` and `f64` arithmetic - and for plenty of other things, such as copying memory. Programs
//! use them without knowing: a `memcpy` may keep half a structure in `xmm3` across a system call.
//!
//! The kernel itself is compiled *soft-float* (`x86_64-unknown-none`: no SSE), so it never touches these registers,
//! and until now nobody had to keep them: there was only ever one program running at a time that could use them.
//! Now threads take turns on a CPU - and these registers do not belong to the CPU's current thread unless the kernel
//! says so. Without it, one program's `xmm0` would be another's, and the second program could read the first one's
//! data. Every thread therefore has an `FpuState`; the scheduler saves the state of the thread it takes off a CPU
//! and loads that of the thread it puts on (`task::schedule`). That is *eager* switching: always, whether the next
//! thread uses the FPU or not. (The alternative, *lazy* switching, sets `CR0.TS` so that the first FPU instruction of
//! the next thread raises #NM and only then switches. It saves work for threads that never use the FPU, but it has
//! its own bugs, and this kernel keeps TS clear.)
//!
//! `FXSAVE` and `FXRSTOR` store and load the whole state - x87 registers, `xmm0`-`xmm15`, the control and status words,
//! MXCSR - in a 512-byte area. That is all of the state until a CPU has AVX: its registers are 256 bits wide (`ymm0`-`ymm15`), the
//! lower 128 bits are the `xmm` register - and the **upper halves are not in the area of `FXSAVE`**.
//!
//! **Chapter 34: XSAVE.** `XSAVE` and `XRSTOR` do what the two older instructions do for a *set* of "state components": bit 0 of the
//! mask is the x87 state, bit 1 the SSE state (`xmm`, MXCSR), bit 2 the upper halves of the `ymm` registers - and more bits for
//! components that later CPUs added. The kernel chooses which components it manages by writing the mask `XCR0` (`xsetbv`; CR4.OSXSAVE
//! must be on first): a component that is not in `XCR0` cannot be used at all - an AVX instruction raises #UD - so the kernel never
//! has to save what it did not enable. This kernel enables x87, SSE and, if the CPU has it, AVX: the area is the 512 bytes of `FXSAVE`,
//! a 64-byte header and 256 bytes for the upper halves - 832 bytes, which CPUID leaf 0xD says (and the test checks). A CPU
//! without XSAVE keeps working with `FXSAVE`, as in chapter 24.
//!
//! Without this, a program that uses AVX (any `memcpy` of a recent C library does) would lose the upper halves of its registers
//! whenever another thread ran - and *another program would find them*: a leak of whatever the first one held in a register.

use core::arch::asm;
use core::arch::x86_64::{__cpuid, __cpuid_count};
use core::sync::atomic::{AtomicU64, Ordering};
use spin::Once;

const CR0_MP: u64 = 1 << 1;
/// Emulation: with it set, every FPU instruction raises #NM - "there is no FPU, emulate it".
const CR0_EM: u64 = 1 << 2;
/// Task switched: with it set, the next FPU instruction raises #NM - lazy switching, which we do not do.
const CR0_TS: u64 = 1 << 3;
/// Numeric error: x87 errors raise #MF, not a signal from the chipset.
const CR0_NE: u64 = 1 << 5;
/// The operating system knows `FXSAVE`/`FXRSTOR` and SSE state: SSE instructions work (else #UD).
const CR4_OSFXSR: u64 = 1 << 9;
/// ... and handles SIMD floating point exceptions (#XM) - else they raise #UD.
const CR4_OSXMMEXCPT: u64 = 1 << 10;
/// The operating system uses XSAVE: `xsetbv`, `xgetbv`, `xsave`, `xrstor` work, and AVX can be switched on in XCR0 (chapter 34).
const CR4_OSXSAVE: u64 = 1 << 18;
/// The components of XCR0: x87 (must be on), SSE (the `xmm` registers and MXCSR), AVX (the upper halves of the `ymm` registers).
const XCR0_X87: u64 = 1 << 0;
const XCR0_SSE: u64 = 1 << 1;
const XCR0_AVX: u64 = 1 << 2;
/// Where the state of the upper halves is in the XSAVE area (in the standard format: after the 512 bytes of `FXSAVE` and the 64-byte header).
/// `init` checks this against CPUID leaf 0xD.
const YMM_HI0: usize = 576;
/// Where the header of the XSAVE area is, and what is in its first 8 bytes: which components are not in their initial state.
const XSTATE_BV: usize = 512;
/// How much room a thread has for its registers: x87 + SSE + AVX need 832 bytes; the rest is room for nothing (`init` asserts that what
/// CPUID asks for fits).
pub const AREA: usize = 1024;

/// What the kernel enabled in XCR0, once: 0 means "this CPU has no XSAVE, the kernel uses FXSAVE".
static XCR0: AtomicU64 = AtomicU64::new(0);

/// MXCSR after reset: all SIMD exceptions masked, round to nearest.
pub const DEFAULT_MXCSR: u32 = 0x1F80;
/// The x87 control word after `fninit`: all exceptions masked, 64-bit precision (the tests look at it).
#[cfg(test)]
pub const DEFAULT_FCW: u16 = 0x037F;

/// The memory image of `xsave64`, or - on a CPU without XSAVE - of `fxsave64` (Intel SDM Vol. 1, section 10.5.1): the first 512 bytes are the
/// same in both. Byte 0: the x87 control word; bytes 24-27: MXCSR; from byte 32 the eight x87 registers, from byte 160 the sixteen `xmm`
/// registers, 16 bytes each. With XSAVE: at 512 the header (the first 8 bytes say which components are in use), at 576 the upper halves of the
/// `ymm` registers, 16 bytes each. `xsave` wants the area aligned to 64.
#[repr(C, align(64))]
#[derive(Clone)]
pub struct FpuState(pub [u8; AREA]);

#[cfg(test)]
const FCW: usize = 0;
#[cfg(test)]
const MXCSR: usize = 24;
const XMM0: usize = 160;

impl FpuState {
    pub const fn zeroed() -> FpuState {
        FpuState([0; AREA])
    }

    /// The bytes of the upper half of `ymm<n>`.
    #[cfg(test)]
    pub fn ymm_high(&self, n: usize) -> &[u8] {
        &self.0[YMM_HI0 + 16 * n..YMM_HI0 + 16 * n + 16]
    }

    /// What a new thread starts with: clean registers, default modes. Not before `init` ran.
    pub fn initial() -> FpuState {
        DEFAULT_STATE.get().expect("fpu::init ran").clone()
    }

    #[cfg(test)]
    pub fn fcw(&self) -> u16 {
        u16::from_le_bytes([self.0[FCW], self.0[FCW + 1]])
    }

    #[cfg(test)]
    pub fn mxcsr(&self) -> u32 {
        u32::from_le_bytes(self.0[MXCSR..MXCSR + 4].try_into().unwrap())
    }

    /// The bytes of `xmm<n>`.
    #[cfg(test)]
    pub fn xmm(&self, n: usize) -> &[u8] {
        &self.0[XMM0 + 16 * n..XMM0 + 16 * n + 16]
    }
}

/// The state right after `init`, once: the starting state of every new thread.
static DEFAULT_STATE: Once<FpuState> = Once::new();

fn read_cr0() -> u64 {
    let value: u64;
    unsafe { asm!("mov {}, cr0", out(reg) value, options(nomem, nostack, preserves_flags)) };
    value
}

fn read_cr4() -> u64 {
    let value: u64;
    unsafe { asm!("mov {}, cr4", out(reg) value, options(nomem, nostack, preserves_flags)) };
    value
}

/// Turns the FPU and SSE on in *this* CPU: every CPU does it for itself, the bits are in its own registers. Records
/// the clean state the first time.
pub fn init() {
    // CPUID leaf 1, EDX: bit 24 FXSR (`fxsave`), bit 25 SSE, bit 26 SSE2 - the floating point of x86-64 is SSE2
    #[allow(unused_unsafe)] // `__cpuid` is safe on newer toolchains
    let edx = unsafe { __cpuid(1) }.edx;
    assert!(edx & (7 << 24) == 7 << 24, "this CPU has no FXSAVE/SSE/SSE2");
    unsafe {
        let cr0 = (read_cr0() & !(CR0_EM | CR0_TS)) | CR0_MP | CR0_NE;
        asm!("mov cr0, {}", in(reg) cr0, options(nostack, preserves_flags));
        let mut cr4 = read_cr4() | CR4_OSFXSR | CR4_OSXMMEXCPT;
        // CPUID leaf 1, ECX: bit 26 XSAVE, bit 28 AVX
        let ecx = __cpuid(1).ecx;
        let xsave = ecx & (1 << 26) != 0;
        if xsave {
            cr4 |= CR4_OSXSAVE;
        }
        asm!("mov cr4, {}", in(reg) cr4, options(nostack, preserves_flags));
        if xsave {
            // what the CPU can switch on: CPUID leaf 0xD, sub-leaf 0, EAX is the mask of the components XCR0 may have
            let possible = u64::from(__cpuid_count(0xD, 0).eax);
            let mut xcr0 = XCR0_X87 | XCR0_SSE;
            if ecx & (1 << 28) != 0 && possible & XCR0_AVX != 0 {
                xcr0 |= XCR0_AVX;
            }
            asm!("xsetbv", in("ecx") 0u32, in("eax") xcr0 as u32, in("edx") (xcr0 >> 32) as u32, options(nostack, preserves_flags));
            // every CPU gets the same mask: a thread moves from one CPU to another with its area
            let first = XCR0.compare_exchange(0, xcr0, Ordering::SeqCst, Ordering::SeqCst);
            assert!(
                first.is_ok() || first == Err(xcr0),
                "the CPUs enable different XSAVE components"
            );
            // the size of the area for what is enabled now (leaf 0xD, sub-leaf 0, EBX), and where the AVX state is (sub-leaf 2, EBX)
            let size = __cpuid_count(0xD, 0).ebx as usize;
            assert!(size <= AREA, "XSAVE needs {} bytes, a thread has {}", size, AREA);
            if xcr0 & XCR0_AVX != 0 {
                assert_eq!(
                    __cpuid_count(0xD, 2).ebx as usize,
                    YMM_HI0,
                    "the AVX state is not where this code expects it"
                );
            }
        }
        let mxcsr = DEFAULT_MXCSR;
        asm!("fninit", "ldmxcsr [{}]", in(reg) &mxcsr, options(nostack));
    }
    DEFAULT_STATE.call_once(|| {
        let mut state = FpuState::zeroed();
        unsafe { save(&mut state) };
        // nobody has used the vector registers yet - but whatever the firmware left in them, a new thread must not see
        state.0[XMM0..XMM0 + 256].fill(0);
        if XCR0.load(Ordering::SeqCst) != 0 {
            // ... the same for the upper halves: zero, and "not in use", so that `xrstor` sets them to their initial state
            state.0[YMM_HI0..YMM_HI0 + 256].fill(0);
            state.0[XSTATE_BV] &= !(XCR0_AVX as u8);
        }
        state
    });
}

/// The components `xsave` and `xrstor` handle: all that are enabled; 0 if there is no XSAVE.
pub fn components() -> u64 {
    XCR0.load(Ordering::SeqCst)
}

/// What the kernel found (for the boot message): `Some(mask)` if XSAVE is used, with the mask in XCR0.
pub fn xsave() -> Option<u64> {
    Some(components()).filter(|&mask| mask != 0)
}

/// Stores the registers of this CPU into `state`.
///
/// # Safety
/// `init` must have run on this CPU.
pub unsafe fn save(state: &mut FpuState) {
    let mask = components();
    if mask != 0 {
        unsafe {
            asm!("xsave64 [{}]", in(reg) state.0.as_mut_ptr(), in("eax") mask as u32, in("edx") (mask >> 32) as u32,
                 options(nostack, preserves_flags))
        };
    } else {
        unsafe { asm!("fxsave64 [{}]", in(reg) state.0.as_mut_ptr(), options(nostack, preserves_flags)) };
    }
}

/// Loads the registers of this CPU from `state`.
///
/// # Safety
/// `state` must come from `save` or `FpuState::initial`: a MXCSR with reserved bits set makes `fxrstor` fault.
pub unsafe fn restore(state: &FpuState) {
    let mask = components();
    if mask != 0 {
        unsafe {
            asm!("xrstor64 [{}]", in(reg) state.0.as_ptr(), in("eax") mask as u32, in("edx") (mask >> 32) as u32,
                 options(nostack, preserves_flags))
        };
    } else {
        unsafe { asm!("fxrstor64 [{}]", in(reg) state.0.as_ptr(), options(nostack, preserves_flags)) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test_case]
    fn the_fpu_and_sse_are_switched_on_in_every_cpu() {
        let check = || (read_cr0(), read_cr4());
        for cpu in 0..crate::smp::online() {
            let (cr0, cr4) = crate::smp::run_on(cpu, check).expect("the CPU runs");
            assert_eq!(
                cr0 & (CR0_EM | CR0_TS),
                0,
                "CPU {}: emulation or task-switched flag set",
                cpu
            );
            assert_eq!(cr0 & (CR0_MP | CR0_NE), CR0_MP | CR0_NE, "CPU {}", cpu);
            assert_eq!(
                cr4 & (CR4_OSFXSR | CR4_OSXMMEXCPT),
                CR4_OSFXSR | CR4_OSXMMEXCPT,
                "CPU {}",
                cpu
            );
        }
    }

    #[test_case]
    fn a_new_thread_starts_with_clean_registers_and_default_modes() {
        let state = FpuState::initial();
        assert_eq!(state.fcw(), DEFAULT_FCW);
        assert_eq!(state.mxcsr(), DEFAULT_MXCSR);
        assert!(
            (0..16).all(|n| state.xmm(n).iter().all(|&b| b == 0)),
            "an xmm register is not clean"
        );
    }

    /// The registers hold what `save` finds in them: load `xmm3` and MXCSR, save, look.
    #[test_case]
    fn save_and_restore_keep_xmm_and_the_control_register() {
        let pattern: [u8; 16] = core::array::from_fn(|i| 0x30 + i as u8);
        let mut before = FpuState::zeroed();
        let mut mine = FpuState::zeroed();
        let mut after = FpuState::zeroed();
        let mut back = [0u8; 16];
        unsafe {
            save(&mut before);
            // xmm3 and MXCSR "round toward zero" (RC = 3, bits 13-14)
            let mxcsr = DEFAULT_MXCSR | 3 << 13;
            asm!("movdqu xmm3, [{}]", "ldmxcsr [{}]", in(reg) pattern.as_ptr(), in(reg) &mxcsr, options(nostack));
            save(&mut mine);
            // somebody else changes both ...
            asm!("pxor xmm3, xmm3", "ldmxcsr [{}]", in(reg) &DEFAULT_MXCSR, options(nostack));
            save(&mut after);
            // ... and we get ours back
            restore(&mine);
            asm!("movdqu [{}], xmm3", in(reg) back.as_mut_ptr(), options(nostack));
            let mut restored = FpuState::zeroed();
            save(&mut restored);
            restore(&before);
            assert_eq!(restored.mxcsr(), DEFAULT_MXCSR | 3 << 13, "MXCSR");
        }
        assert_eq!(mine.xmm(3), pattern, "saved");
        assert!(after.xmm(3).iter().all(|&b| b == 0), "the other one's xmm3");
        assert_eq!(back, pattern, "restored");
    }

    use crate::user::{self, Exit};
    use crate::{fs, task};
    use alloc::vec::Vec;
    use core::sync::atomic::{AtomicUsize, Ordering};

    /// 256 bytes: sixteen different registers' worth, depending on `salt`.
    fn pattern(salt: u8) -> [u8; 256] {
        core::array::from_fn(|i| salt.wrapping_mul(7).wrapping_add((i / 16) as u8 * 16 + (i % 16) as u8))
    }

    /// Puts the pattern into xmm0-xmm15 of this CPU.
    fn load(pattern: &[u8; 256]) {
        unsafe {
            asm!(
                "movdqu xmm0, [{p}]",
                "movdqu xmm1, [{p} + 16]",
                "movdqu xmm2, [{p} + 32]",
                "movdqu xmm3, [{p} + 48]",
                "movdqu xmm4, [{p} + 64]",
                "movdqu xmm5, [{p} + 80]",
                "movdqu xmm6, [{p} + 96]",
                "movdqu xmm7, [{p} + 112]",
                "movdqu xmm8, [{p} + 128]",
                "movdqu xmm9, [{p} + 144]",
                "movdqu xmm10, [{p} + 160]",
                "movdqu xmm11, [{p} + 176]",
                "movdqu xmm12, [{p} + 192]",
                "movdqu xmm13, [{p} + 208]",
                "movdqu xmm14, [{p} + 224]",
                "movdqu xmm15, [{p} + 240]",
                p = in(reg) pattern.as_ptr(),
                options(nostack)
            )
        };
    }

    /// Whether xmm0-xmm15 of this CPU still hold the pattern.
    fn holds(pattern: &[u8; 256]) -> bool {
        let mut state = FpuState::zeroed();
        unsafe { save(&mut state) };
        (0..16).all(|n| state.xmm(n) == &pattern[16 * n..16 * n + 16])
    }

    #[test_case]
    fn threads_that_take_turns_keep_their_registers() {
        // four threads, each with registers of its own, give the CPU up again and again - and the timer takes it away
        // from them too. Whichever CPU they run on, what they find is what they put there.
        static CHANGED: AtomicUsize = AtomicUsize::new(0);
        let threads: Vec<task::Id> = (1..=4u8)
            .map(|k| {
                task::spawn("fpu", move || {
                    let mine = pattern(k);
                    load(&mine);
                    for _ in 0..300 {
                        task::yield_now();
                        if !holds(&mine) {
                            CHANGED.fetch_add(1, Ordering::SeqCst);
                            load(&mine);
                        }
                    }
                })
            })
            .collect();
        for thread in threads {
            task::join(thread);
        }
        assert_eq!(
            CHANGED.load(Ordering::SeqCst),
            0,
            "registers changed under a thread's feet"
        );
    }

    fn read_program(path: &str) -> Vec<u8> {
        fs::FS.lock().as_mut().unwrap().read_file(path).unwrap()
    }

    #[test_case]
    fn a_program_calculates_with_floating_point() {
        // SSE2 in ring 3: without `fpu::init` the first instruction is an invalid opcode
        user::OUTPUT.lock().clear();
        assert_eq!(user::run_file("/bin/float").unwrap(), Exit::Code(0));
        assert_eq!(*user::OUTPUT.lock(), "float: 1.5 * 4.0 + 2.25 = 8.25\n");
    }

    #[test_case]
    fn four_programs_keep_their_registers_apart() {
        // each fills the sixteen registers and the rounding mode with values of its own and checks them 400 000 times
        let image = read_program("/bin/fputest");
        let programs: Vec<_> = (0..4).map(|_| user::spawn(&image).unwrap()).collect();
        for program in programs {
            assert_eq!(program.join(), Exit::Code(0), "1: an xmm register changed, 2: MXCSR");
        }
    }

    #[test_case]
    fn a_new_program_starts_with_clean_registers() {
        // after programs that filled the registers on every CPU, new programs find nothing in them
        let fill = read_program("/bin/fputest");
        let programs: Vec<_> = (0..4).map(|_| user::spawn(&fill).unwrap()).collect();
        for program in programs {
            assert_eq!(program.join(), Exit::Code(0));
        }
        let peek = read_program("/bin/xmmpeek");
        let programs: Vec<_> = (0..8).map(|_| user::spawn(&peek).unwrap()).collect();
        for program in programs {
            assert_eq!(
                program.join(),
                Exit::Code(0),
                "the number of xmm registers that were not zero"
            );
        }
    }

    // ---- chapter 34: XSAVE and the upper halves of the ymm registers ----

    fn xgetbv0() -> u64 {
        let (low, high): (u32, u32);
        unsafe {
            asm!("xgetbv", in("ecx") 0u32, out("eax") low, out("edx") high, options(nomem, nostack, preserves_flags))
        };
        u64::from(high) << 32 | u64::from(low)
    }

    #[test_case]
    fn xsave_and_avx_are_switched_on_in_every_cpu() {
        // `-cpu qemu64,+xsave,+avx`: if the CPU does not offer them this must fail, not skip
        assert_eq!(
            xsave(),
            Some(XCR0_X87 | XCR0_SSE | XCR0_AVX),
            "run-qemu.sh asks QEMU for +xsave,+avx"
        );
        for cpu in 0..crate::smp::online() {
            let (cr4, xcr0) = crate::smp::run_on(cpu, || (read_cr4(), xgetbv0())).expect("the CPU runs");
            assert_ne!(cr4 & CR4_OSXSAVE, 0, "CPU {}: CR4.OSXSAVE", cpu);
            assert_eq!(xcr0, XCR0_X87 | XCR0_SSE | XCR0_AVX, "CPU {}: XCR0", cpu);
        }
    }

    #[test_case]
    fn the_area_is_as_big_as_cpuid_says_and_the_upper_halves_are_where_it_says() {
        // CPUID leaf 0xD, sub-leaf 0: EBX is the size of the area for what XCR0 enables now; sub-leaf 2: where the AVX state is, and how big
        let area = __cpuid_count(0xD, 0).ebx as usize;
        let avx = __cpuid_count(0xD, 2);
        assert_eq!(
            (avx.ebx as usize, avx.eax as usize),
            (YMM_HI0, 256),
            "offset and size of the AVX state"
        );
        assert_eq!(area, 832, "512 of FXSAVE + 64 of header + 256 of AVX");
        assert!(area <= AREA);
    }

    /// Puts the 512 bytes into ymm0-ymm15 of this CPU: 32 bytes each, upper halves too.
    fn load_ymm(pattern: &[u8; 512]) {
        unsafe {
            asm!(
                "vmovdqu ymm0, [{p} + 0]",
                "vmovdqu ymm1, [{p} + 32]",
                "vmovdqu ymm2, [{p} + 64]",
                "vmovdqu ymm3, [{p} + 96]",
                "vmovdqu ymm4, [{p} + 128]",
                "vmovdqu ymm5, [{p} + 160]",
                "vmovdqu ymm6, [{p} + 192]",
                "vmovdqu ymm7, [{p} + 224]",
                "vmovdqu ymm8, [{p} + 256]",
                "vmovdqu ymm9, [{p} + 288]",
                "vmovdqu ymm10, [{p} + 320]",
                "vmovdqu ymm11, [{p} + 352]",
                "vmovdqu ymm12, [{p} + 384]",
                "vmovdqu ymm13, [{p} + 416]",
                "vmovdqu ymm14, [{p} + 448]",
                "vmovdqu ymm15, [{p} + 480]",
                p = in(reg) pattern.as_ptr(),
                options(nostack)
            )
        };
    }

    /// 512 bytes, 32 per register, depending on `salt`; the upper half of a register is different from its lower half.
    fn ymm_pattern(salt: u8) -> [u8; 512] {
        core::array::from_fn(|i| salt.wrapping_mul(11).wrapping_add((i % 251) as u8))
    }

    /// Whether ymm0-ymm15 of this CPU still hold the pattern - both halves.
    fn holds_ymm(pattern: &[u8; 512]) -> bool {
        let mut state = FpuState::zeroed();
        unsafe { save(&mut state) };
        (0..16).all(|n| {
            state.xmm(n) == &pattern[32 * n..32 * n + 16] && state.ymm_high(n) == &pattern[32 * n + 16..32 * n + 32]
        })
    }

    #[test_case]
    fn save_and_restore_keep_the_upper_halves_of_the_ymm_registers() {
        let pattern = ymm_pattern(5);
        let mut before = FpuState::zeroed();
        let mut mine = FpuState::zeroed();
        unsafe {
            save(&mut before);
            load_ymm(&pattern);
            save(&mut mine);
            // somebody else clears all sixteen registers (a `vzeroall` clears the upper halves too) ...
            asm!("vzeroall", options(nostack));
            assert!(!holds_ymm(&pattern), "the clearing did nothing");
            // ... and we get ours back
            restore(&mine);
        }
        let held = holds_ymm(&pattern);
        unsafe { restore(&before) };
        assert!(held, "restore did not bring the upper halves back");
        assert_eq!(mine.ymm_high(3), &pattern[32 * 3 + 16..32 * 3 + 32], "saved");
        assert_ne!(
            u64::from_le_bytes(mine.0[XSTATE_BV..XSTATE_BV + 8].try_into().unwrap()) & XCR0_AVX,
            0,
            "AVX state is in use"
        );
    }

    #[test_case]
    fn threads_that_take_turns_keep_the_upper_halves_of_their_ymm_registers() {
        // four threads, each with 16 registers of 256 bits of its own, give the CPU up again and again - the timer takes it away too
        static CHANGED: AtomicUsize = AtomicUsize::new(0);
        let threads: Vec<task::Id> = (1..=4u8)
            .map(|k| {
                task::spawn("ymm", move || {
                    let mine = ymm_pattern(k);
                    load_ymm(&mine);
                    for _ in 0..300 {
                        task::yield_now();
                        if !holds_ymm(&mine) {
                            CHANGED.fetch_add(1, Ordering::SeqCst);
                            load_ymm(&mine);
                        }
                    }
                })
            })
            .collect();
        for thread in threads {
            task::join(thread);
        }
        assert_eq!(
            CHANGED.load(Ordering::SeqCst),
            0,
            "registers changed under a thread's feet"
        );
    }

    #[test_case]
    fn the_upper_halves_of_a_thread_do_not_leak_into_a_new_one() {
        static SEEN: AtomicUsize = AtomicUsize::new(usize::MAX);
        load_ymm(&ymm_pattern(9));
        let thread = task::spawn("peek", || {
            let mut state = FpuState::zeroed();
            unsafe { save(&mut state) };
            SEEN.store(
                (0..16).filter(|&n| state.ymm_high(n).iter().any(|&b| b != 0)).count(),
                Ordering::SeqCst,
            );
        });
        task::join(thread);
        assert_eq!(SEEN.load(Ordering::SeqCst), 0);
    }

    #[test_case]
    fn four_programs_keep_their_ymm_registers_apart() {
        // each fills all 32 bytes of sixteen registers with values of its own and checks them 400 000 times
        let image = read_program("/bin/ymmtest");
        let programs: Vec<_> = (0..4).map(|_| user::spawn(&image).unwrap()).collect();
        for program in programs {
            assert_eq!(program.join(), Exit::Code(0), "1: a ymm register changed");
        }
    }

    #[test_case]
    fn a_new_program_starts_with_clean_upper_halves() {
        let fill = read_program("/bin/ymmtest");
        let programs: Vec<_> = (0..4).map(|_| user::spawn(&fill).unwrap()).collect();
        for program in programs {
            assert_eq!(program.join(), Exit::Code(0));
        }
        let peek = read_program("/bin/ymmpeek");
        let programs: Vec<_> = (0..8).map(|_| user::spawn(&peek).unwrap()).collect();
        for program in programs {
            assert_eq!(
                program.join(),
                Exit::Code(0),
                "the number of ymm registers whose upper half was not zero"
            );
        }
    }

    #[test_case]
    fn the_registers_of_a_thread_do_not_leak_into_a_new_one() {
        // the same in the kernel: this thread fills the registers, a new thread looks at them first thing
        static SEEN: AtomicUsize = AtomicUsize::new(usize::MAX);
        load(&pattern(9));
        let thread = task::spawn("peek", || {
            let mut state = FpuState::zeroed();
            unsafe { save(&mut state) };
            SEEN.store(
                (0..16).filter(|&n| state.xmm(n).iter().any(|&b| b != 0)).count(),
                Ordering::SeqCst,
            );
        });
        task::join(thread);
        assert_eq!(SEEN.load(Ordering::SeqCst), 0);
    }
}
