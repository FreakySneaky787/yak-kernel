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
//! MXCSR - in a 512-byte area. XSAVE would add AVX's wider registers; the CPU model of the course (`qemu64`) has
//! neither, so this chapter uses `FXSAVE` only.

use core::arch::asm;
use core::arch::x86_64::__cpuid;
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

/// MXCSR after reset: all SIMD exceptions masked, round to nearest.
pub const DEFAULT_MXCSR: u32 = 0x1F80;
/// The x87 control word after `fninit`: all exceptions masked, 64-bit precision (the tests look at it).
#[cfg(test)]
pub const DEFAULT_FCW: u16 = 0x037F;

/// The memory image of `fxsave64` (Intel SDM Vol. 1, section 10.5.1): 512 bytes, which the instruction wants aligned
/// to 16. Byte 0: the x87 control word; bytes 24-27: MXCSR; from byte 32 the eight x87 registers, from byte 160 the
/// sixteen `xmm` registers, 16 bytes each.
#[repr(C, align(16))]
#[derive(Clone)]
pub struct FpuState(pub [u8; 512]);

#[cfg(test)]
const FCW: usize = 0;
#[cfg(test)]
const MXCSR: usize = 24;
const XMM0: usize = 160;

impl FpuState {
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
        let cr4 = read_cr4() | CR4_OSFXSR | CR4_OSXMMEXCPT;
        asm!("mov cr4, {}", in(reg) cr4, options(nostack, preserves_flags));
        let mxcsr = DEFAULT_MXCSR;
        asm!("fninit", "ldmxcsr [{}]", in(reg) &mxcsr, options(nostack));
    }
    DEFAULT_STATE.call_once(|| {
        let mut state = FpuState([0; 512]);
        unsafe { save(&mut state) };
        // nobody has used the vector registers yet - but whatever the firmware left in them, a new thread must not see
        state.0[XMM0..XMM0 + 256].fill(0);
        state
    });
}

/// Stores the registers of this CPU into `state`.
///
/// # Safety
/// `init` must have run on this CPU.
pub unsafe fn save(state: &mut FpuState) {
    unsafe { asm!("fxsave64 [{}]", in(reg) state.0.as_mut_ptr(), options(nostack, preserves_flags)) };
}

/// Loads the registers of this CPU from `state`.
///
/// # Safety
/// `state` must come from `save` or `FpuState::initial`: a MXCSR with reserved bits set makes `fxrstor` fault.
pub unsafe fn restore(state: &FpuState) {
    unsafe { asm!("fxrstor64 [{}]", in(reg) state.0.as_ptr(), options(nostack, preserves_flags)) };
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
        let mut before = FpuState([0; 512]);
        let mut mine = FpuState([0; 512]);
        let mut after = FpuState([0; 512]);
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
            let mut restored = FpuState([0; 512]);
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
        let mut state = FpuState([0; 512]);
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

    #[test_case]
    fn the_registers_of_a_thread_do_not_leak_into_a_new_one() {
        // the same in the kernel: this thread fills the registers, a new thread looks at them first thing
        static SEEN: AtomicUsize = AtomicUsize::new(usize::MAX);
        load(&pattern(9));
        let thread = task::spawn("peek", || {
            let mut state = FpuState([0; 512]);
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
