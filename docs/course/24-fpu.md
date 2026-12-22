# 24 – Floating point and SSE state

**Goal:** let programs calculate with `f32`, `f64` and SSE – without one program ever seeing, or changing, what another
keeps in its registers.
**You end up with:** the FPU and SSE switched on in every CPU, an `FpuState` for every thread that the scheduler saves and
loads at every switch, a new thread that starts with clean registers, and three programs that prove it: `float`,
`fputest` and `xmmpeek`. Part VI continues.
**Code:** [`course/24-fpu/`](https://github.com/FreakySneaky787/yak-kernel/tree/main/course/24-fpu)
(chapter 23 plus `fpu.rs` and `programs/float.S`, `fputest.S`, `xmmpeek.S`; `task.rs`, `smp.rs` and `main.rs` change)
**What changed:** `diff -ru course/23-demand-paging course/24-fpu` (in the repository) shows every line this chapter adds.

## Background: registers that nobody lent you
A CPU has two more sets of registers than the integer ones we used so far: the eight 80-bit registers of the old x87 FPU,
and the sixteen 128-bit registers `xmm0`–`xmm15` of SSE. A compiler uses the latter for every `f32` and `f64`
operation on x86-64 – and for plenty of things that have nothing to do with floating point, such as copying a block of
memory. A program uses them without knowing: a `memcpy` may keep half a structure in `xmm3` across a system call.

Our kernel does not touch them. It is compiled *soft-float* (the target `x86_64-unknown-none` has no SSE), so it uses
no `xmm` register in any function – including the interrupt handlers. Until now that was enough, because only one
program at a time could use them. Now threads take turns on a CPU, and these registers belong to the *CPU*, not to a
thread: whatever the thread that ran before left in `xmm0` is in `xmm0` for the next one. Two things go wrong:
- **Correctness:** a program's `f64` calculation is changed by another program's – the results are wrong, and wrong
  *sometimes*, which is the worst kind.
- **Secrets:** the next program can read what the previous one had in the registers – a hash, a key part of a
  cryptographic routine, a piece of a file.

The cure is what the integer registers already got in chapter 13: every thread has its own copy, in memory, while it does
not run; the scheduler stores the registers of the thread it takes off a CPU and loads those of the one it puts on. For
the floating point registers there are two instructions that do it in one go, `FXSAVE` and `FXRSTOR`, with a memory
image of 512 bytes (Intel SDM Vol. 1, section 10.5.1).

There is a choice when to do it. **Eager** switching does it at every switch, whether the next thread uses the FPU or not.
**Lazy** switching sets a bit in `CR0` (TS, "task switched") instead, so that the first FPU instruction of the next thread
raises the exception #NM, and only then does the kernel switch the registers – a saving for threads that never use them.
It also has its own bugs (the state of the *previous* owner may be on another CPU, then), and the cost of 512 bytes per
switch is small, so this kernel is eager and keeps `CR0.TS` clear. (The reference kernel does the same.)

## Step 1: turn it on (`fpu.rs`)
Each CPU has to be told, for itself, that the operating system knows about SSE – the bits are in its own control registers:

```rust,file=kernel/src/fpu.rs
    pub fn initial() -> FpuState {
        DEFAULT_STATE.get().expect("fpu::init ran").clone()
    }
```

`CR0.EM` must be clear (set, every FPU instruction raises #NM: "emulate me"), `CR0.MP` and `NE` say that x87 errors are
reported in the modern way, and `CR4.OSFXSR` is the key: it says "the OS saves SSE state with `FXSAVE`", and *without
it every SSE instruction is an invalid opcode*. `CR4.OSXMMEXCPT` lets SSE arithmetic errors raise their own exception
(#XM) instead of #UD. `fninit` and `ldmxcsr` bring the x87 and the SSE control register MXCSR to the state a program
expects: all exceptions masked, round to nearest.

The first call also keeps the clean state – `FXSAVE` of the CPU just after `fninit`, with `xmm0`–`xmm15` set to zero (the
firmware may have used them) – in `DEFAULT_STATE`: it is what every new thread starts with. The kernel calls `init` once on
the first CPU in `kmain`, and every other CPU in `ap_main`, before it takes part in scheduling:

```rust,file=kernel/src/smp.rs
    fpu::init(); // the floating point registers of this CPU (chapter 24): every CPU switches its own on
    lapic::init_local();
    interrupts::start_timer_here();
    ONLINE[cpu].store(true, Ordering::Release);
    task::join_cpu(cpu)
}

/// Runs the job in this CPU's mailbox, if there is one - called by the wake-up interrupt's handler.
pub fn run_job() {
    let job = JOBS[cpu()].lock().take();
    if let Some(job) = job {
        job();
    }
```

## Step 2: a state per thread (`task.rs`)
The 512 bytes live in the `Thread`, which is in a `Box` – `FXSAVE` wants its area aligned to 16 bytes, and the type
`FpuState` says so (`#[repr(C, align(16))]`):

```rust,file=kernel/src/fpu.rs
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
```

and the scheduler does the switch right next to the others (RSP0, CR3 – chapters 20 and 21):

```rust,file=kernel/src/task.rs
    // The floating point registers are the thread's own too (chapter 24): the old thread's are stored - unless it is
    // dead, nobody needs them - and the new thread's loaded. Always, whether either uses them or not: eager switching.
    if s.thread(current).state != State::Dead {
        unsafe { fpu::save(&mut s.thread(current).fpu) };
    }
    unsafe { fpu::restore(&s.thread(next).fpu) };
```

The old thread's registers are stored unless it is dead – nobody needs them any more. Everything between `save` and
`restore` is kernel code, which does not touch these registers: that is why the kernel's own soft-float build matters. A
kernel compiled with SSE would use `xmm0` in its handlers and would have to save the user's registers *on every interrupt*,
not only on a switch.

## Step 3: three programs
`programs/float.S` calculates 1.5 × 4.0 + 2.25 with SSE2 instructions and compares the result with 8.25 (all of them exact
in binary):

```text
# Chapter 24: floating point in ring 3 - 1.5 * 4.0 + 2.25, compared with 8.25 (all three are exact in binary).
# `movsd`, `mulsd`, `addsd` and `ucomisd` are SSE2 instructions on the `xmm` registers. Without the kernel's `fpu::init`
# the first of them is an invalid opcode (CR4.OSFXSR is off); without a state of its own per thread, any other program
# could change xmm0 under this one's feet. Exit code 0 if the result is 8.25, 1 if not.
        .intel_syntax noprefix
        .text
        .globl  _start
_start:
        movsd   xmm0, [rip + one_and_a_half]
        mulsd   xmm0, [rip + four]
        addsd   xmm0, [rip + two_and_a_quarter]
        ucomisd xmm0, [rip + wanted]
        jne     failed
        jp      failed                  # unordered: a NaN
        mov     eax, 1                  # write(1, message, length)
        mov     edi, 1
        lea     rsi, [rip + message]
        mov     edx, offset length
        int     0x80
        xor     edi, edi
        jmp     leave
failed:
        mov     edi, 1
leave:
        mov     eax, 2
        int     0x80
        ud2
```

`programs/xmmpeek.S` looks at the registers the moment it starts and counts those that are not zero – the exit code. And
`programs/fputest.S` fills all sixteen registers and the rounding mode of MXCSR with values of its own, derived from the
time stamp counter (`rdtsc`) so that two copies running at the same time have *different* ones, and then checks 400 000
times that they are all still there. The timer interrupts it many times meanwhile; if the scheduler lets anything of another
thread through, the check fails with exit code 1 (a register) or 2 (MXCSR).

## The tests
`make test` runs 198 tests in the kernel (chapter 23: 190; both counts include the tests for bugs #34 and #35, see chapters 21 and 23). New, all in `fpu.rs`:
- the FPU and SSE bits are right on every CPU (asked with `smp::run_on`: each CPU has its own control registers);
- a new thread starts with `FCW = 0x037F`, `MXCSR = 0x1F80` and sixteen clean registers;
- `save` and `restore` keep `xmm3` and the MXCSR rounding mode, and give them back after somebody else changed them;
- **four kernel threads give up the CPU 300 times each** (and the timer takes it away too), each with registers of its own
  – none finds a change;
- `/bin/float` prints its line and exits with 0 – SSE works in ring 3;
- **four copies of `fputest` at once** – 400 000 checks each – all exit with 0;
- **a new program starts with clean registers**: four copies of `fputest` run first (so every CPU holds somebody's values),
  then eight of `xmmpeek` – none sees a register that is not zero;
- the same in the kernel: a thread that fills its registers, then starts a new one, which finds sixteen clean ones.

`make test` ends, as always, with the unit tests with 1, 2 and 4 CPUs (`KERNEL_SMP=1 cargo test`) passing. The boot check
runs `/bin/float` and types `run /bin/float`. Three counter-checks, one run each:
- **the scheduler stores but does not load:** every program now starts with whatever the CPU held – `a_new_program_starts_with_clean_registers`
  fails: *sixteen* of the sixteen registers of `xmmpeek` were not zero (exit code 16), the values of `fputest`;
- **a new thread starts with a copy of the registers of the thread that created it:** `the_registers_of_a_thread_do_not_leak_into_a_new_one` finds sixteen
  non-zero registers where there must be none;
- **no `fpu::init` on the other CPUs:** a program that happens to run on one of them dies with
  `Killed("invalid opcode")` – the first SSE instruction, `CR4.OSFXSR` off (`four_programs_keep_their_registers_apart`).

## Run it
```sh
cd course/24-fpu
make run
```
After the disk lines:

```text
float: 1.5 * 4.0 + 2.25 = 8.25
Ring 3: /bin/float ended with Code(0)
```

and in the shell: `run /bin/float` prints the line again and `/bin/float: Code(0)`.

## What can go wrong
- **No `OSFXSR`:** SSE instructions raise #UD – "invalid opcode" – in programs *and* in `FXSAVE` itself. The third
  counter-check shows it.
- **A state that was not made by `save`:** `restore` is only safe with a state from `save` or `FpuState::initial`. A zeroed
  `FpuState` would load `FCW = 0` and `MXCSR = 0`: every exception unmasked, so that a calculation that was fine raises
  #XM or #MF. (The tests use zeroed areas only as buffers for `save`.) And reserved bits in MXCSR make `FXRSTOR` itself fault,
  which the manual says; this chapter never tries it.
- **The kernel with SSE:** compile the kernel with SSE, and any function can use `xmm` registers – interrupt handlers
  included, so a timer tick would damage a program's registers. The soft-float build is not a quirk; it is what makes
  "save at the switch" enough.
- **Signals later:** a handler that runs on a thread's stack in the middle of its code must not change what that code
  keeps in its registers. That needs the interrupted state saved and restored around the handler – a problem for chapter 28.
- **XSAVE and AVX:** newer CPUs have wider registers (`ymm`, 256 bits). Their state is saved with `XSAVE`, which needs
  `CR4.OSXSAVE` and a mask in `XCR0`; the CPU of the course (`qemu64`) has neither. The reference kernel's `fpu.rs` does
  it – chapter 34 of the plan.

## Experiments
1. Change the number of rounds in `fputest.S` from 400 000 to 400. Does the test still prove anything? How would you know –
   what would you have to measure about the timer and the switches?
2. Set `CR0.TS` in `init` as well – the first step towards lazy switching. Which exception arrives, in which test, and
   which handler answers it? (Chapter 5's handler for #NM panics.)
3. Give `FpuState::initial` a MXCSR of `0x1F80 | 3 << 13` (round toward zero). Which test notices? What does `float` print now?
4. Find `fpu.rs` in the reference kernel (`kernel/src/arch/x86_64/fpu.rs`) and the lines with `xsave64`. What does the
   `STATE_SIZE` of 1024 bytes have to be at least, and where does the program learn that?

## Next
Programs can compute, use files and memory. What they cannot do yet is start *other* programs: a program is started by the
kernel and ends – nothing more. Chapter 25 makes a **process** of it: a pid, a parent, `spawn` and `wait`.
