# 34 – SMEP, SMAP and XSAVE

**Goal:** the processor's own guards against the kernel *itself* touching the memory of programs are switched on – and the one thing that every thread owns and that the kernel saves for it, the registers of the floating point unit, is saved with the instruction that knows *all* of them, including the 256-bit registers of AVX.
**You end up with:** a module `uaccess.rs` with the only places where the kernel reads or writes a program's memory (`copy_from_user`, `copy_to_user`, `load_user_u32`) and with `stac`/`clac` around exactly that, SMEP and SMAP switched on in the CR4 of every CPU, two new crash boots (`fault=smap`, `fault=smep`) that show the CPU stopping the kernel,
the floating point state in the XSAVE format (x87, SSE and AVX in 832 bytes instead of 512) with the old `FXSAVE` as a fallback, and three new test programs: `ymmtest` and `ymmpeek` (assembler, AVX) and the boot lines that say what was found.
**Code:** [`course/34-smep-smap-xsave/`](https://github.com/FreakySneaky787/yak-kernel/tree/main/course/34-smep-smap-xsave)
(chapter 33 plus `kernel/src/uaccess.rs`, `programs/ymmtest.S`, `programs/ymmpeek.S`, `expected-smap.txt`, `expected-smep.txt`; `fpu.rs`, `user.rs`, `files.rs`, `process.rs`, `socket.rs`, `stream.rs`, `main.rs`, `smp.rs`, `run-qemu.sh`, the Makefile grow or change)
**What changed:** `diff -ru course/33-dhcp-dns-http course/34-smep-smap-xsave` (in the repository) shows every line this chapter adds.

## Background: two bits that stop the kernel, and one instruction that saves more
**Where this comes from.** Every fact below that I could read in a source is marked with it; the sources are the Linux kernel at tag v6.12 (files `arch/x86/include/asm/smap.h`, `arch/x86/kernel/cpu/common.c`, `arch/x86/kernel/fpu/xstate.c`, read in the sandbox from `raw.githubusercontent.com`). **The Intel manuals (SDM Vol. 1 chapter 13, Vol. 3A section 4.6) I could not read here** – what they say I know from memory; where a number is from there, it is marked *own knowledge*, and where the machine itself confirms it (a test, a boot line) it says so.

**What a page's USER bit does not do.** Every page table entry has a USER bit (paging is chapter 9, ring 3 is chapter 20): with it clear a program in ring 3 cannot use the page. The other direction was never closed: code in ring 0 can read, write and *execute* a page with the USER bit just as well as any other. That is a gift to an attacker. If a bug of the kernel lets the attacker make it jump to an address, they choose an address in *their own program*, where they can write what they like, and the kernel runs it with its own rights. If a bug makes the kernel read through a pointer that came from the program, the kernel reads what the attacker prepared there.
Two bits of CR4 close both doors (own knowledge: CR4 bit 20 and bit 21; the machine confirms: the tests below read CR4 on every CPU and the numbers `0x140620` and `0x240620` in the counter-checks are what is left when one of them is missing):
- **SMEP** (*supervisor-mode execution prevention*, CR4 bit 20): the kernel may not fetch an instruction from a page that has the USER bit.
- **SMAP** (*supervisor-mode access prevention*, CR4 bit 21): the kernel may not read or write a page that has the USER bit – **unless the AC flag of RFLAGS (bit 18, own knowledge) is set**. Two instructions set and clear it: `stac` and `clac` (Linux, `smap.h`, writes them as the raw bytes `0f 01 cb` and `0f 01 ca`, with a comment "Supervisor Mode Access Prevention support"). So the kernel opens the door for the few instructions that copy a program's bytes, and closes it again.
A violation is an ordinary page fault ("protection violation", from kernel mode); the handler of chapter 5 reports it – which is how the crash boots below show it.

**Whether the CPU has them** is in CPUID: leaf 7, EBX bit 7 (SMEP) and bit 20 (SMAP) (own knowledge; the boot line `Protection: SMEP on, SMAP on` shows what `uaccess::cpu_features` read). Linux does what this chapter does: `setup_smep` and `setup_smap` in `common.c` set the CR4 bit *if the CPU has the feature* (`cpu_has(c, X86_FEATURE_SMEP)` / `…SMAP`); `setup_smap` also asserts that RFLAGS.AC is clear ("This should have been cleared long ago"). QEMU's default `qemu64` has neither feature, so `run-qemu.sh` now asks for them: `-cpu qemu64,+smep,+smap,+xsave,+xsaveopt,+avx` (the variable `KERNEL_CPU` overrides it). A CPU without them still boots – the kernel says so and goes on as before; the tests, on the other hand, *require* them (a test that skips itself on the wrong machine proves nothing).

**What this makes of the kernel's own code.** Until now `user::user_bytes` handed out a `&'static [u8]` – a slice into the program's memory that lived as long as the call. Over a `read` that waits for a keystroke that can be a long time; with SMAP such a slice cannot exist, because the door would have to stay open while the thread sleeps and others run. So the kernel **copies**: `copy_from_user` and `copy_to_user` check the range (the checks the old `user_bytes` made, which also *map* a heap page that was not touched yet, chapter 23 – so a copy never faults), open the door, copy, close the door – and the slow work happens on the kernel's own buffer in between. Every use of `user_bytes` (in `files.rs`, `process.rs`, `socket.rs`, `stream.rs` and the futex in `user.rs`) is rewritten; the function is gone.
**Interrupts are off while the door is open.** This is a decision of this kernel, not something I read: whether the CPU clears AC when it takes an interrupt I did not verify here, so the kernel does not depend on it – no interrupt can happen between `stac` and `clac`, and the copy is a short `copy_nonoverlapping` of at most `MAX_IO` bytes.

**XSAVE.** Chapter 24 saved the floating point state of a thread with `fxsave64` into 512 bytes: the x87 registers, `xmm0`–`xmm15`, the control and status words, MXCSR. A CPU with **AVX** has registers that are 256 bits wide (`ymm0`–`ymm15`); their lower half *is* the `xmm` register, and **the upper halves are not in the 512 bytes** (own knowledge; row I of the counter-checks is what shows it on this machine). A kernel that keeps using `fxsave` on a CPU where programs use AVX loses the upper halves whenever another thread runs – and *the other thread finds them*: a leak of whatever the first one held in a register. The instruction that knows all of it is **XSAVE**: it saves a *set of state components* that the caller names with a mask (EDX:EAX): bit 0 is the x87 state, bit 1 the SSE state (`xmm`, MXCSR), bit 2 the upper halves of the `ymm` registers; `xrstor` loads the same set (own knowledge).
Which components exist for the program at all, the kernel decides with the register **XCR0** (written with `xsetbv`; Linux, `xstate.c`: "XCR_XFEATURE_ENABLED_MASK (aka. XCR0) sets user features managed by XSAVE{C, OPT, S} and XRSTOR{S}"). A component that is not in XCR0 cannot be used – an AVX instruction raises #UD, *invalid opcode* (the real run of `ymmtest` on `qemu64` below). And `xsetbv` works only after CR4.OSXSAVE (bit 18) is set: Linux's `fpu__init_cpu_xstate` does `cr4_set_bits(X86_CR4_OSXSAVE)` first and `xsetbv(XCR_XFEATURE_ENABLED_MASK, …)` after – this chapter does the same, in this order.
**How big the area is** the CPU says: CPUID leaf 0xD sub-leaf 0, EBX is "the size (in bytes) required by the XSAVE instruction for an XSAVE area containing all the *user* state components corresponding to bits currently set in XCR0" (Linux, the comment in `get_xsave_size_user`). This kernel enables x87, SSE and AVX; the area is the 512 bytes of the old format, a 64-byte header (its first 8 bytes, `XSTATE_BV`, say which components are *not* in their initial state) and 256 bytes for the upper halves: 576 + 256 = **832 bytes**. The test `the_area_is_as_big_as_cpuid_says_and_the_upper_halves_are_where_it_says` checks the 832 *and* that the AVX state starts at byte 576 (CPUID leaf 0xD sub-leaf 2, EBX) – the machine says it, my memory does not have to be right.

**What this chapter does not do** – the honest list first: the CR4 bits are **not pinned** (Linux re-sets `SMEP`, `SMAP` and a few others if a later write of CR4 clears them – `native_write_cr4` in `common.c`, with `cr4_pinned_mask` – so that an attacker who can run one `mov cr4` cannot switch the guards off; this kernel does not); there is **no fix-up for a fault inside a copy** (see "What can go wrong": a program thread that shrinks the heap with `brk` at the wrong moment can still crash the kernel); no UMIP, no KPTI; XSAVE only for x87, SSE and AVX – not AVX-512, not protection keys, not `XSAVEOPT`/`XSAVEC`/`XSAVES` (the plain `xsave64` is used; the CPU flag `+xsaveopt` is in `run-qemu.sh` for a different reason, see below); no lazy saving – the state is saved at every switch, as in chapter 24; the kernel itself does not use `ymm` registers.

## Step 1: CPUID, and the two bits
```text
CPUID leaf 7, sub-leaf 0, EBX: bit 7 SMEP, bit 20 SMAP    (leaf 7 exists only if leaf 0 says that the highest leaf is at least 7)
CR4:                           bit 20 SMEP, bit 21 SMAP
```
```rust,file=kernel/src/uaccess.rs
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
```

`init` turns on what the CPU has, **in this CPU** – every CPU does it for itself (the bits are in its own CR4), at the same place where it initialises its floating point unit: `kmain` for the first, `smp::ap_main` for the others, and the test `kmain`.
```rust,file=kernel/src/uaccess.rs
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
```

## Step 2: the only places that touch a program's memory
```rust,file=kernel/src/uaccess.rs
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
```

Three things in it are on purpose. `stac` and `clac` are *not* `nomem` instructions: told that they touch no memory, the compiler may move the copy in `f` across them – and the door would be closed when the copy runs, or open when it does not. The interrupts are off in between (above). And the door is opened **only if SMAP is on** (`SMAP_ON`): `stac` on a CPU that has no SMAP is an invalid opcode (own knowledge; I did not run it).
```rust,file=kernel/src/uaccess.rs
pub fn readable(address: u64, length: u64) -> bool {
    length == 0 || range_allows(address, length, Flags::USER)
}
```
```rust,file=kernel/src/uaccess.rs
pub fn writable(address: u64, length: u64) -> bool {
    length == 0 || range_allows(address, length, Flags::USER_WRITABLE)
}
```
```rust,file=kernel/src/uaccess.rs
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
```
```rust,file=kernel/src/uaccess.rs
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
```
```rust,file=kernel/src/uaccess.rs
pub fn load_user_u32(address: u64) -> u32 {
    with_user_access(|| unsafe { core::sync::atomic::AtomicU32::from_ptr(address as *mut u32).load(Ordering::SeqCst) })
}
```

`readable` and `writable` are the checks of the old `user_bytes` (`user::range_allows`, which looks at the page tables in use and maps an untouched heap page), now reachable from `uaccess`. `writable` is stricter on purpose: a program may not make the kernel write into its *read-only* code (counter-check F).

## Step 3: the places that used the old function
The pattern is always the same: **check first (before anything that can wait or change state), copy through the kernel's own buffer, and only then do the slow part.** An example, the read of a pipe – the thread may sleep until another writes, and the program's page must neither be kept open nor be touched before the data is there:
```rust,file=kernel/src/files.rs
fn read_pipe(end: &End, address: u64, length: u64) -> Outcome {
    let length = length.min(MAX_IO);
    if !uaccess::writable(address, length) {
        return Err(EFAULT);
    }
    // read into a buffer of the kernel's own: the call may wait, and the door to the program's memory is open only for the copy
    let mut bytes = vec![0u8; length as usize];
    match end.read(&mut bytes) {
        Ok(count) => {
            if !uaccess::copy_to_user(address, &bytes[..count]) {
                return Err(EFAULT);
            }
            Ok(count as u64)
        }
        Err(_) => Err(EINTR),
    }
}
```

`recvfrom` checks that *both* places (the buffer and the 8 bytes for the sender) are writable before it takes a datagram out of the queue – so a bad pointer does not eat the datagram. The futex reads the word *under its own lock*, which is why the page is checked first (a page fault under the lock would take it again) and the one load happens with the door open:
```rust,file=kernel/src/user.rs
fn futex_wait_call(address: u64, expected: u64) -> Result<u64, i64> {
    if address % 4 != 0 {
        return Err(EINVAL);
    }
    // checked first: the page is there (or mapped now) before the futex lock is taken - a fault under the lock would take it again.
    // The word itself is read under the lock, with the door to user memory opened for that one load (chapter 34)
    if !uaccess::readable(address, 4) {
        return Err(files::EFAULT);
    }
    futex::wait(thread::pid(), address, expected as u32, || {
        uaccess::load_user_u32(address)
    })
    .map(|()| 0)
}
```

## Step 4: the crash boots
Two more boots that crash on purpose, like `fault=page` of chapter 5: `KERNEL_CMDLINE=fault=smap make run` and `…=fault=smep`. Each maps a page with the USER bit at an address nobody uses and then does what the CPU must now refuse:
```rust,file=kernel/src/uaccess.rs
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
```

The expected output was copied from a real run (`expected-smap.txt`, `expected-smep.txt`), and `make test` runs both. The Makefile has six crash boots now.

## Step 5: XSAVE in `fpu.rs`
`FpuState` is 1024 bytes now (`AREA`), aligned to 64 – `xsave64` wants that – and the thread structure that holds one is a `Box`, which the heap of chapter 10 aligns (`Layout::align`). 1024 is room for the 832 bytes; `init` asserts that the CPU's answer fits, so that a CPU with a bigger area for the same components stops the boot with a message instead of writing past the end.
```rust,file=kernel/src/fpu.rs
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
```

**Who decides what.** A thread that starts gets the `DEFAULT_STATE`: the registers as `init` left them, `xmm0`–`xmm15` zeroed and – new – the 256 bytes of the upper halves zeroed with the AVX bit of `XSTATE_BV` cleared, so that `xrstor` sets the upper halves to their *initial* state. `save` and `restore` use `xsave64`/`xrstor64` with the mask of all enabled components if XSAVE is on, and the old `fxsave64`/`fxrstor64` if not:
```rust,file=kernel/src/fpu.rs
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
```
```rust,file=kernel/src/fpu.rs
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
```

`init` is called by *every* CPU and every CPU writes the same XCR0 (`compare_exchange` against the first one; a CPU that wants another mask stops the boot): a thread moves from one CPU to another with its area, and an area saved with AVX state cannot be restored on a CPU where AVX is off.

## Step 6: two programs that look at the upper halves
`ymmtest` is `fputest` of chapter 24 for AVX: it fills `ymm0`–`ymm15` with values that depend on the time stamp counter – **all 32 bytes of each register, the upper half different from the lower** – and checks them 400 000 times, while the timer takes the CPU away again and again.
```asm,file=programs/ymmtest.S
_start:
        rdtsc                           # a number that differs between copies
        mov     r12d, eax
        and     r12d, 0xFF
        # expected[n] = 32 bytes: byte i of register n is (salt + 32 * n + i) - the upper half differs from the lower one
        xor     ecx, ecx                # the byte index 0..511
make:
        lea     eax, [r12 + rcx]
        lea     rsi, [rip + expected]
        mov     [rsi + rcx], al
        inc     ecx
        cmp     ecx, 512
        jb      make
        .irp    n, 0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15
        vmovdqu ymm\n, [rip + expected + 32 * \n]
        .endr
        mov     ebx, 400000             # rounds
again:
        .irp    n, 0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15
        vmovdqu [rip + buffer], ymm\n
        mov     rax, [rip + buffer]
        cmp     rax, [rip + expected + 32 * \n]
        jne     bad
        mov     rax, [rip + buffer + 8]
        cmp     rax, [rip + expected + 32 * \n + 8]
        jne     bad
        mov     rax, [rip + buffer + 16]
        cmp     rax, [rip + expected + 32 * \n + 16]
        jne     bad
        mov     rax, [rip + buffer + 24]
        cmp     rax, [rip + expected + 32 * \n + 24]
        jne     bad
        .endr
        dec     ebx
        jnz     again
        xor     edi, edi
        jmp     leave
bad:
        mov     edi, 1
leave:
        mov     eax, 2
        int     0x80
        ud2
```

`ymmpeek` is `xmmpeek` for the upper halves: the moment it starts, before it has written a register, it counts the `ymm` registers whose upper half is not zero. Its exit code is that number – a program that starts must find nothing of what a program before it left.
```asm,file=programs/ymmpeek.S
_start:
        xor     ebx, ebx
        .macro  peek n
        vmovdqu [rip + buffer], ymm\n
        mov     rax, [rip + buffer + 16]
        or      rax, [rip + buffer + 24]
        jz      1f
        inc     ebx
1:
        .endm
        .irp    n, 0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15
        peek    \n
        .endr
        mov     edi, ebx
        mov     eax, 2
        int     0x80
        ud2
```

Both use AVX instructions (`vmovdqu ymm…`); a CPU without AVX kills them with *invalid opcode* – which is the right result there (below).

## The tests
`make test` runs 403 tests in the kernel (chapter 33: 390). New: 6 in `uaccess.rs` and 7 in `fpu.rs`; `user.rs`'s tests of the range checks now use `uaccess::readable`.

**SMEP, SMAP and the copy** (`uaccess.rs`):
- `the_cpu_offers_smep_and_smap_and_every_cpu_has_them_switched_on`: CPUID says yes (else the test *fails*, with the message that `run-qemu.sh` asks QEMU for it), and CR4 of **every** CPU – read on that CPU through `smp::run_on` – has bits 20 and 21.
- `the_kernel_copies_bytes_in_and_out_of_a_programs_pages`: in a thread with an address space of its own (a page the program may write, a page it may only read): `copy_from_user` of 5 bytes, `copy_to_user` of 3, a copy across the end of one page into the next (both readable), an empty range at address 0 (nobody looks at the address) – and the bytes are where they should be, checked through the address space, not through the function under test.
- `the_kernel_does_not_write_where_the_program_may_not_or_read_what_it_may_not_have`: a write to the read-only page, a write that *starts* in a writable page and runs into the read-only one (nothing is written, "not even the part that fits"), a kernel address, a range that wraps round, an address with nothing mapped.
- `the_door_is_closed_again_after_a_copy_and_interrupts_are_as_they_were`: after `copy_from_user`, `copy_to_user` and `load_user_u32` the AC flag of RFLAGS is clear and the interrupt flag is what it was before.
- `the_futex_word_is_read_with_the_door_opened_for_it` and `a_copy_does_not_lose_a_frame` (a hundred copies in and out: the frame counter is the same afterwards).
- The 390 older tests are the real test of the refactor: every system call that moves bytes – `read`, `write`, `pipe`, `spawn` with arguments, UDP and TCP calls, the futex – runs *with SMAP on* in them.
**XSAVE and the upper halves** (`fpu.rs`):
- `xsave_and_avx_are_switched_on_in_every_cpu`: XCR0 is 7 (x87, SSE, AVX) and CR4.OSXSAVE is on, on every CPU.
- `the_area_is_as_big_as_cpuid_says_and_the_upper_halves_are_where_it_says`: 832 bytes, the AVX state at byte 576 and 256 bytes long – from CPUID.
- `save_and_restore_keep_the_upper_halves_of_the_ymm_registers`: fills the 16 registers with a pattern, saves, clears all with `vzeroall` (which clears the upper halves too), asserts that the clearing worked, restores – and the 512 bytes are back; the `XSTATE_BV` bit of AVX is set in the saved area.
- `threads_that_take_turns_keep_the_upper_halves_of_their_ymm_registers`: four threads, each with 512 bytes of its own in the registers, give the CPU up 300 times each (and the timer takes it too); after every turn each checks all 16 registers, **both halves**.
- `the_upper_halves_of_a_thread_do_not_leak_into_a_new_one`: this thread fills the registers; a new thread looks first thing: no upper half is non-zero.
- `four_programs_keep_their_ymm_registers_apart` (four copies of `ymmtest` at once) and `a_new_program_starts_with_clean_upper_halves` (after four `ymmtest`s, eight `ymmpeek`s all say 0).
- The tests of chapter 24 (`fputest`, `xmmpeek`, the FPU control word and MXCSR of new threads) still pass: with XSAVE they run on the same code path.
**At boot** (`expected.txt`): the lines `Protection: SMEP on, SMAP on` and `FPU state: XSAVE, components 0x7 (x87, SSE, AVX)`, and the shell's `run /bin/ymmpeek` and `run /bin/ymmtest` ending with `Code(0)` (the typed commands are 44 now).

## Real transcript
A real boot of the normal kernel with the CPU of `run-qemu.sh` (the first lines of the serial output, and two commands typed through the QEMU monitor):

```text
Hello from YAK!
Console: 160 x 50 characters
Grüße - umlauts work too: äöü ÄÖÜ ß
Protection: SMEP on, SMAP on (the kernel may not run or touch the pages of programs on its own)
FPU state: XSAVE, components 0x7 (x87, SSE, AVX)
GDT loaded: code segment 0x8, TSS 0x18, double fault stack top 0xffffffff8014cf60
...
yak> run /bin/ymmpeek
/bin/ymmpeek: Code(0)
yak> run /bin/ymmtest
/bin/ymmtest: Code(0)
```

The two crash boots (`KERNEL_CMDLINE=fault=smap`, `fault=smep`), the end of the serial output:

```text
The kernel reads a byte of a user page without opening the door ...
KERNEL PANIC: panicked at src/interrupts.rs:228:5:
EXCEPTION: PAGE FAULT at address 0x0000000060000000
  cause: protection violation, read, kernel mode
rip=0xffffffff8004cbf0 cs=0x8 rflags=0x282 rsp=0xffff800007f84ad0 ss=0x0
```
```text
The kernel calls code in a user page ...
KERNEL PANIC: panicked at src/interrupts.rs:228:5:
EXCEPTION: PAGE FAULT at address 0x0000000060000000
  cause: protection violation, read, kernel mode, instruction fetch
rip=0x0000000060000000 cs=0x8 rflags=0x282 rsp=0xffff800007f84af8 ss=0x0
```
In the second one the `rip` *is* the user page: the CPU got as far as fetching, and refused. (`cause: …, read` is how the handler of chapter 5 prints a fault that is not a write; the `instruction fetch` is its own word.)

**The same kernel on a CPU that has none of this** (`KERNEL_CPU=qemu64 ./run-qemu.sh …`, a real run, the programs typed through the monitor):

```text
Protection: SMEP not offered by this CPU, SMAP not offered by this CPU (the kernel may not run or touch the pages of programs on its own)
FPU state: FXSAVE (this CPU has no XSAVE)
...
yak> run /bin/float
float: 1.5 * 4.0 + 2.25 = 8.25
/bin/float: Code(0)
yak> run /bin/fputest
/bin/fputest: Code(0)
yak> run /bin/ymmtest
Ring 3: invalid opcode at 0x400026 - the program is ended
/bin/ymmtest: Killed("invalid opcode")
```
It boots, the floating point of chapter 24 works with `fxsave`, and the AVX program is killed by the CPU – exactly as it should be. The two crash boots on this CPU end with the *panic text of the kernel* instead of the fault – `the read of a user page went through (SMAP is off): byte 0xc3` – which is how they tell "the guard did not stop it" from "the guard stopped it".

## Counter-checks
Counter-checks, one run each, in the sandbox; the results are the real ones. As in earlier chapters the harness **stops at the first red test**, and tests run in the order of the names of their modules (`appproto` before `files` before `fpu` before `uaccess` …), so the test shown is the *first* one that went red, which need not be the one that was written for the broken line.

| | what I broke | what went red (real result) |
|---|---|---|
| A | `stac` not executed (the door never opens) | `appproto::a_hundred_web_pages_one_after_the_other_lose_no_frame_no_socket_and_no_heap`: `PAGE FAULT at address 0x00007ffffffef580 – protection violation, read, kernel mode` – the first system call that copies from the program's stack stops the kernel. |
| B | CR4.SMAP not set | `the_cpu_offers_smep_and_smap_and_every_cpu_has_them_switched_on`: `CPU 0: CR4 0x140620` (only bit 20 of the two). |
| C | CR4.SMEP not set | the same test: `CPU 0: CR4 0x240620` (only bit 21). |
| D | `clac` not executed (the door is left open) | `the_door_is_closed_again_after_a_copy_and_interrupts_are_as_they_were`: "RFLAGS.AC is set after a copy: the door stays open" (`262144` = bit 18 instead of 0). |
| E | `copy_from_user` without its range check | `files::bad_calls_get_an_error_and_change_nothing`: two calls that must give `-14` (`EFAULT`) give `-22` (`EINVAL`) – without the range check the call goes on and fails for another reason. |
| F | `copy_to_user` checks `readable` instead of `writable` | `the_kernel_does_not_write_where_the_program_may_not_or_read_what_it_may_not_have`: `PAGE FAULT at address 0x401000 – protection violation, write, kernel mode` – the CPU stops the kernel from writing into the read-only page (so write protection is on for ring 0), but as a *crash*, not as an error code for the program. |
| G | `save` uses `fxsave64` (512 bytes) with `xrstor64` still restoring | `a_new_program_starts_with_clean_registers` (an older test!): `fputest` ends with code 1, "an xmm register changed" – (my explanation, not tested separately: an area written by `fxsave` has a zero header, and `xrstor` takes a component whose header bit is clear to its initial state). |
| H | `restore` uses the mask 3 (x87, SSE – not AVX) | `a_new_program_starts_with_clean_upper_halves`: the first loop (`ymmtest` ×4) says code 1, "a ymm register changed" – the upper halves are not restored. |
| J | AVX not enabled in XCR0 | the same test, the same place: `Killed("invalid opcode")` – `vmovdqu ymm0, …` is #UD. |
| I | `save` and `restore` use `fxsave64`/`fxrstor64` although AVX is on in XCR0 (the old way) | `a_new_program_starts_with_clean_upper_halves`: the four `ymmtest`s pass (on four CPUs they are hardly ever switched), then `ymmpeek` says **`Code(16)`: in all 16 registers of a new program the upper half is not zero** – what earlier programs left on the CPU. This is the leak the chapter is about, seen on this machine. |
| N | the default state of a new thread keeps whatever `init` found in the upper halves (the two lines that zero them and clear the AVX bit of `XSTATE_BV` removed) | **nothing went red.** The registers are zero when the machine boots, so the lines change nothing *here*. They stay as a defence for a CPU or a boot loader that leaves something in them – and I have no test that would catch their removal on this machine. |
| K | SMEP not set, then `fault=smep` | the unit test of C is red, **and** the crash boot: `KERNEL PANIC … the call into a user page went through (SMEP is off)` instead of the page fault – `run-qemu.sh` ends with status 1. |
| L | SMAP not set, then `fault=smap` | the unit test of B is red, **and** the crash boot: `the read of a user page went through (SMAP is off): byte 0xc3`. |
| M | the whole kernel on `-cpu qemu64` (`KERNEL_CPU=qemu64`) | see the transcript: it boots, the feature lines say "not offered", `ymmtest` is killed; the two crash boots say "went through". |

**What these show and what they do not.** A to F show that every line of `uaccess.rs` is needed by *some* test, and that the CPU – not only my checks – stops the kernel (A, F). G and H went red at the *fill* step of the SSE or AVX test: they show that the area must be a real XSAVE area and that all three components must be restored. **I is the one that shows the leak** – the reason for the chapter's second half: with `fxsave`, the upper halves of the registers of one program are there for the next. N is the honest exception: one defensive line of `init` that no test on this machine can see.

**A finding that is not a counter-check, but belongs here.** The first XSAVE build did not boot: `qemu-system-x86_64` with `-cpu qemu64,+xsave` stopped at the first write of CR4 with the OSXSAVE bit (QEMU 8.2.2 printed `vmexit(ffffffff…)` lines to its log in an endless loop at that instruction – no exception, no output). I found by trying what helps: `+xsaveopt` in the list (with `+xsavec` or `+xsaves` instead it still hangs; `-cpu max`, `SandyBridge` and `Haswell` boot without any extra flag). **I did not look into why** – it is a behaviour of that QEMU version, found by experiment; if your QEMU is another one, the list may be longer than needed. `run-qemu.sh` says so in a comment.

## What can go wrong
- **The door left open is worse than no door.** A `clac` that is skipped on one path (an early `return` between `stac` and `clac`, a `?`) leaves AC set: the kernel can then read any user page *and run with the guard off* until the next `clac`. That is why `with_user_access` takes a closure and has exactly one way out, and why counter-check D has a test of its own.
- **A timer interrupt inside the door.** The kernel does not rely on the CPU clearing AC when an interrupt is taken (I did not verify it): the interrupts are off between `stac` and `clac`. A copy of 64 KiB (`MAX_IO`) with the interrupts off takes some microseconds – a cost this chapter accepts and does not measure.
- **Check, then copy is a race.** `readable` looks at the page tables, `copy_nonoverlapping` runs a few instructions later. Another thread *of the same program* can call `brk` with a smaller break in between (chapter 23's `demand::brk` gives the pages back), and then the copy faults **in the kernel**, and the kernel panics. The old `user_bytes` had the same hole – for the whole time the slice lived; now it is a few microseconds, not closed. What closes it is a table of the instructions that may fault and where to go when one does (Linux has one; I did not read its code here, own knowledge). A program that does this is a program that crashes the machine – the first thing chapter 35 should look at.
- **A buffer for SIMD state that is too small is silent.** `xsave64` writes as many bytes as the components need; with an `AREA` of 512 it would have written over the neighbouring field of the thread structure and nothing would have said so. That is why `init` asserts the size from CPUID against `AREA` and a test compares it with 832.
- **`xsetbv` before OSXSAVE** is a #UD (own knowledge); the order is copied from Linux.
- **A test that skips on the wrong machine proves nothing.** The tests demand SMEP, SMAP, XSAVE and AVX from the CPU of `run-qemu.sh` and fail if it has less. The cost: `KERNEL_CPU=qemu64 cargo test` is red from the first FPU test on, by design.

## The limits of this chapter
No pinning of CR4 (Linux has it); no exception table for faults inside a copy, so the `brk` race above stays; no UMIP, no KPTI/PCID, no SMEP/SMAP for the *firmware's* or the bootloader's code; XSAVE for x87, SSE and AVX only – the kernel does not know AVX-512, MPX, protection keys or the supervisor components (`XSAVES`), and uses neither `XSAVEOPT` nor `XSAVEC` (the plain instruction is simple and always saves what it is told); an area of fixed 1024 bytes; all CPUs must have the same XCR0 (a machine that mixes them stops at boot); the state is saved at every switch (no lazy FPU); the kernel's own code uses no `ymm` register, so it never has to save its own. What I did not test: a real machine – every run here is QEMU's emulation (TCG, no KVM), which implements these instructions and checks, but is not the silicon; the Intel manuals were not read (see the top).
Also: the course's machine got a **new CPU model** with this chapter. Everything of chapters 1–33 ran on `qemu64`, and the 390 older tests pass on the new one (`make test`, the SMP series) – that is the evidence that nothing else depended on the old model, not a proof.

## Run it
```sh
cd course/34-smep-smap-xsave
make run
```
In the kernel's shell: `run /bin/ymmtest`. The crash boots: `KERNEL_CMDLINE=fault=smap make run` and `KERNEL_CMDLINE=fault=smep make run`. Another CPU: `KERNEL_CPU=qemu64 make run` (no SMEP, SMAP, XSAVE; the tests will be red).

## Experiments
1. Move the `clac` of `with_user_access` *before* `f()` (so that the copy runs with the door shut) – which test is first red, and what does the page fault say about the *address*?
2. Make `copy_to_user` do the copy *without* `with_user_access` and run `make test`: where does it stop first, and why is it a system call that goes first and not the tests of `uaccess.rs`?
3. Add `cr4 & !CR4_SMAP` to the write of CR4 somewhere late in `kmain` (as an attacker's code would) and run `fault=smap`. Which output do you get? Now write the pinning of Linux's `native_write_cr4` for this kernel (a function `write_cr4` that puts the guard bits back) and make the experiment fail.
4. Make a program call `brk` with a smaller break in a loop in one thread while another thread calls `write` on a buffer in the heap. Can you make the kernel panic? How long does it take? (If it never does, is that proof that the race is not there?)
5. Switch `AREA` to 512 and run the tests with `+avx` – which one catches it first, and does anything *say* "the area is too small"?
6. Add AVX-512 (`+avx512f` in `KERNEL_CPU`) and look at what CPUID leaf 0xD says. What would the kernel have to change? (Not: do it.)

## Next
The kernel now keeps programs' memory and registers apart from itself, and from each other. What it does not do yet is give memory *back*: the stacks of threads are never reused (chapter 31 saw the address space of the kernel drift after about 1800 threads), empty page tables stay, and a thread that overflows its stack runs into whatever lies next to it. **Chapter 35** reuses stack addresses (with a TLB shootdown, so that no CPU still has the old translation), frees empty page tables and puts a guard page under every thread stack.
