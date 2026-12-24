# Bug log

Format: number · date · title, then symptom → cause → fix → test.

### #1 · 2026-10-24 · Passing test reported as failure
- **Symptom:** `make test` prints "All tests passed.", but cargo reports `exit status: 33`.
- **Cause:** `run-qemu.sh` detected test binaries by the path `*/deps/*`. Current cargo nightly (1.101) places them under
  `target/<triple>/debug/build/<pkg>/<hash>/out/` instead, so the runner used run mode and passed the raw exit status 33 through.
- **Fix:** detect test mode by the hash suffix in the file name (`-[0-9a-f]{16}$`), which works with both layouts.
- **Test:** `make test` → 3× PASS, exit status 0. Counter-check with a deliberately wrong assert → FAIL, exit status 35.

### #2 · 2026-10-24 · Timer interrupt never arrives (test hangs in `sleep_ms`)
- **Symptom:** `sleep_ms` never returns, test timeout. `-d int` shows not a single vector 0x20 although RFLAGS.IF = 1.
- **Diagnosis:** QEMU monitor `info pic` → `pic0: irr=01 imr=fe irq_base=20`, so the PIC correctly has the IRQ pending.
  `info lapic` → `LVT0 0x00018700 … masked ExtINT`: Limine masks LINT0 of the local APIC, which is exactly where PIC interrupts enter.
- **Fix:** `lapic::disable()` clears bit 11 (global enable) in MSR `IA32_APIC_BASE`, so PIC interrupts go directly to the CPU's INTR pin.
- **Test:** `irq::tests::local_apic_disabled_for_pic_mode`, `timer_ticks_advance`, `sleep_waits_roughly`. Verified with BIOS and UEFI.
- **Update (M12):** superseded – the kernel now uses the local APIC + I/O APIC and masks LINT0 on purpose; the 8259 is fully masked.
- **Update (C6):** the fix depends on the QEMU version – QEMU 8.2 drops PIC interrupts at the masked LINT0 even with
  the APIC disabled (bug #25).
- **Remember:** when interrupts do not arrive, look at `info pic` / `info lapic` first:
  `python3 -I scripts/qemu-monitor.py <elf> [s] -- "info pic" "info lapic"`.

### #3 · 2026-10-24 · `hexdump 0` shows IDENTIFY data instead of the boot sector
- **Symptom:** in the test run, reading sector 0 through the global disk returned the drive's IDENTIFY data ("QM0000 1" serial number).
- **Cause:** AHCI unit tests called `ahci::probe()` again. Re-initializing port 0 pointed its command-list/FIS registers at the
  test's new frames; the global `AhciDisk` kept filling its old (now ignored) command list, so the HBA executed stale commands and
  the data landed in another bounce buffer.
- **Fix:** `probe()` refuses to run twice (`PROBED` flag); tests use the global `drivers::DISK`.
- **Test:** `ahci::tests::probing_twice_is_refused`, `shell::tests::hexdump_shows_boot_signature`.
- **Remember:** hardware state is global – a device must have exactly one driver instance.

### #4 · 2026-10-24 · Ctrl+C stops working in /bin/sh after `spawntest`
- **Symptom:** E2E step `fault spin` + Ctrl+C hung under `/bin/sh` – the spinner was never killed.
- **Cause:** children of the foreground process inherited the foreground *at spawn*. `spawntest` starts an orphan (`hello`)
  that nobody waits for; it took the foreground, and when it ended the foreground fell back to its dead parent → 0.
  From then on nobody owned the console, so `sh`'s children were not foreground either and Ctrl+C arrived as a plain byte.
- **Fix:** the console is *lent* only while a foreground process waits for a child (`process::wait_child`) and returned when
  the wait ends – like a real shell's `tcsetpgrp`. `spawn` never changes the foreground.
- **Test:** E2E `spawntest` followed by `fault spin<pause>^C`, `fault sleep<pause>^C`, `upper<pause>^C` (all under `/bin/sh`).
- **Remember:** "who owns the console" must follow who is *waiting*, not who was started.

### #5 · 2026-10-24 · `smp::run_on` hangs once more threads exist
- **Symptom:** after the network thread was added, the unit test `jobs_run_on_their_cpu` timed out.
- **Cause:** `run_on` waited for the job with `yield_now()` in a loop. If the waiting thread happened to run on the target
  CPU itself, it was always ready there, so that CPU's idle thread – the one that executes jobs – was never scheduled.
  On an otherwise idle system the thread rarely ended up there; more scheduling activity made it likely.
- **Fix:** wait by *blocking* (`time::sleep_ms(1)`), which lets the target CPU's idle thread run.
- **Test:** `smp::tests::jobs_run_on_their_cpu` (now stable with the net thread running).
- **Remember:** a busy-yield loop is not waiting – a ready thread starves the idle thread of its CPU.

### #6 · 2026-10-25 · `run_on(0, …)` hangs sometimes (about 1 in 15 test runs)
- **Symptom:** `jobs_run_on_their_cpu` timed out now and then; all CPUs were idle in `hlt`.
- **Cause:** only the APs' idle loop ran jobs. Since M26 the calling thread may run on an AP, and a job for CPU 0 then waited
  forever in the mailbox: the boot CPU's idle thread (`task::idle_loop`) never looked into it. Found with a temporary scheduler
  dump after 25 s plus `info registers` of all CPUs through the QEMU monitor.
- **Fix:** one `smp::idle_loop(cpu)` for every CPU; running inline on the own CPU happens with interrupts off.
- **Test:** `smp::tests::jobs_for_every_cpu_from_every_cpu` (4 threads send jobs to all CPUs; hangs reliably with the old code).
- **Remember:** with SMP every per-CPU duty must exist on *every* CPU, including the boot CPU.

### #7 · 2026-10-25 · With one CPU, every disk command took 10 ms
- **Symptom:** after switching AHCI to MSI, `KERNEL_SMP=1 make test` timed out; `time hello` took 0.38 s instead of 0.1 s.
- **Cause:** the reading thread blocked, the CPU went to its idle thread and `hlt`. The completion interrupt made the thread
  ready, but the CPU returned into the idle thread and only switched at the next timer tick. With more CPUs `make_ready`
  sends a wake-up IPI to *another* idle CPU, which hid the problem; nothing kicks the CPU that handles the interrupt itself.
- **Fix:** `task::preempt_idle()` at the end of interrupt handlers that wake threads (AHCI, keyboard, COM1): an idling CPU
  switches to the woken thread at once.
- **Test:** the integration test with `KERNEL_SMP=1` (timing of `time hello` and the whole run under 30 s).
- **Remember:** run the suite with one CPU after scheduler or interrupt changes – some paths only exist there.

### #8 · 2026-10-25 · MSI test flaky: "only 12 interrupts for 16 commands"
- **Symptom:** `ahci::tests::commands_complete_by_msi_interrupt` failed in about 1 of 10 runs with `KERNEL_SMP=2`.
- **Cause:** the test's assumption was wrong, not the driver. QEMU often completes a command before the waiter blocks
  (`wait_for` checks PxCI first), so the thread goes on without needing the interrupt. The MSI for it is still sent to the
  boot CPU; when that CPU runs with interrupts off for a moment, the next command's MSI arrives while the first one is
  still pending in the local APIC's IRR – both set the same bit and become *one* interrupt.
- **Fix:** the test only requires that completion interrupts arrive at all (waiting up to 100 ms for the first).
- **Test:** the test itself (repeated runs with 2 CPUs).
- **Remember:** interrupts with the same vector coalesce while pending – never count interrupts to count events; the
  handler must look at the device's status registers (ours does).

### #9 · 2026-10-25 · `run_on` test hung once with 2 CPUs
- **Symptom:** `smp::tests::jobs_for_every_cpu_from_every_cpu` hung once in `KERNEL_SMP=2 make test` (not again in 160
  hunted runs).
- **Cause (by analysis):** a priority inversion. The idle thread ran jobs with interrupts *enabled*, so it could be
  preempted while the job held the result lock (`*slot.lock() = ...`). An idle thread only runs when nothing else is
  ready – but the thread waiting for the result spun on that very lock, stayed ready and occupied the CPU forever. The
  waiter could likewise be preempted holding the lock while the job spun on it.
- **Fix:** jobs run with interrupts disabled; the waiter takes the result lock with interrupts disabled too. A spin lock
  that an idle thread shares with normal threads must never be held across a preemption point.
- **Test:** `jobs_for_every_cpu_from_every_cpu` with `KERNEL_SMP=2` and `4` (rare – the race needs a timer tick inside
  a few instructions).
- **Remember:** idle threads have the lowest priority by construction; anything they hold can starve.

### #10 · 2026-10-25 · `stack_overflow` test: #GP with error code 0x102 after `-cpu max`
- **Symptom:** after switching QEMU to `-cpu max`, `tests/stack_overflow.rs` died with a general protection fault
  (code 0x102) instead of the expected double fault.
- **Cause:** error code 0x102 = "IDT entry 0x20": the timer interrupt. The test loads its own IDT with only exception
  handlers, but interrupts were still enabled; the recursion used to finish before the next tick, and with the slower
  emulated CPU model a tick arrived first.
- **Fix:** test kernels with their own IDT disable interrupts before loading it (`stack_overflow.rs`, `page_fault.rs`).
- **Test:** both tests, with `-cpu max`.
- **Remember:** a #GP with bit 1 of the error code set points at an IDT vector (index = code >> 3) – usually an
  interrupt without a handler.

### #11 · 2026-10-26 · A syscall with a huge length freezes the system
- **Symptom:** found by `syscheck` (M41): `write(1, 0, 1 << 47)` never returned, the whole machine stopped responding.
- **Cause:** before checking a user buffer, `Process::populate` walked *every* page of `[addr, addr + len)` to map
  demand-paged heap/stack pages – 2^35 iterations here, under the process table lock with interrupts off.
- **Fix:** the walk stops at the first page that is neither mapped for user mode nor demand-paged (the access check fails
  there anyway). A request now costs at most the size of the mapped area it touches.
- **Test:** `syscheck` calls every pointer-taking syscall with lengths up to `u64::MAX` (integration test `userspace`, E2E).
- **Remember:** every loop over a user-supplied range must be bounded by something the kernel owns, not by the user's length.

### #12 · 2026-10-26 · Kernel panic from ring 3: empty buffer with a null pointer
- **Symptom:** `KERNEL PANIC: unsafe precondition(s) violated: slice::from_raw_parts requires the pointer to be aligned
  and non-null` in `copy_from_user`, triggered by the random phase of `syscheck`.
- **Cause:** zero-length ranges are always "accessible" (see pitfalls: empty slices have dangling pointers), but
  `copy_from_user` / `copy_to_user` still built a slice / called `copy_nonoverlapping` with that pointer. With a null
  pointer that is undefined behaviour, which the debug build checks – any program could panic the kernel.
- **Fix:** both return immediately for empty buffers, without touching the pointer.
- **Test:** `syscheck`: `write`/`read` with length 0 and pointers 0, 1, `u64::MAX` must return 0.
- **Remember:** an "accessible" empty range is no licence to dereference its pointer.

### #13 · 2026-10-26 · `readdir` with a bad buffer skipped a directory entry
- **Symptom:** `syscheck` saw `readdir(fd, bad pointer)` return 0 (end of directory) after a few calls – the failed
  calls had used up the entries.
- **Cause:** `sys_readdir` advanced the directory position before copying the entry out; the copy then failed with EFAULT.
- **Fix:** the buffer is checked first; the position only moves when the entry can be delivered.
- **Test:** `syscheck`: `readdir` into null → EFAULT, then the first real `readdir` returns the same entry as on a fresh handle.
- **Remember:** check, then change state – a syscall that fails should leave nothing behind.

### #14 · 2026-10-26 · Kernel panic: user copy raced against `brk` in another thread
- **Symptom:** `syscheck race` with `KERNEL_SMP=1`: `KERNEL PANIC ... EXCEPTION: PAGE FAULT at address 0x44b000` within
  a second – a kernel-mode page fault on a user heap address.
- **Cause:** `copy_from_user` / `copy_to_user` checked the buffer (under the process table lock) and copied it *after*
  releasing the lock. A timer interrupt between the two let another thread of the process shrink the heap; the copy then
  touched an unmapped page in ring 0, which is fatal.
- **Fix:** check and copy happen together under the process table lock (`locked_user_copy`), in pieces of at most
  64 KiB to keep the time with interrupts off short. `brk` changes the page tables under the same lock.
- **Test:** `syscheck race 1000` in the integration test (fails within a second on the old code with 1 CPU).
- **Remember:** a check of user memory is only valid while nothing can change the mapping – hold the lock until the copy is done.

### #15 · 2026-10-26 · TLB shootdown waited for idle CPUs (seconds, or forever)
- **Symptom:** `syscheck race` with 4 CPUs: only 4 heap shrinks in 5 s (~1 s per `brk`). The new unit test with a
  spinning thread on every CPU never finished.
- **Cause:** `paging::shoot_down` sent the CR3 reload as an `smp::run_on` job to every CPU. Jobs run in a CPU's idle
  thread, which only gets the CPU when no other thread is ready – a busy CPU answered late or never.
- **Fix:** own IPI vector `smp::TLB_VECTOR` (0xF1): the handler reloads CR3 if that CPU runs the address space and
  counts down a pending counter the sender spins on (with interrupts on, so two shootdowns cannot deadlock).
- **Test:** `smp::tests::tlb_shootdown_is_fast_while_all_cpus_are_busy` (20 shootdowns < 50 ms with all CPUs busy;
  the old code hangs until the 30 s timeout).
- **Remember:** work that must happen *now* on another CPU belongs in an interrupt handler, not in a job queue.

### #16 · 2026-10-26 · One `write` could make the kernel heap grow by the whole buffer
- **Symptom:** found while sorting the open items (M42) and confirmed with `syscheck`: a 16 MiB `write` into a pipe
  without a reader grew the kernel heap by 16 388 KiB before failing with EPIPE. The kernel heap never shrinks, and a
  failed kernel allocation halts the system – two programs writing their 64 MiB heaps at once could take the machine down.
- **Cause:** `sys_write` (and `sys_sendto`) copied the whole user buffer into a kernel `Vec` before doing anything.
- **Fix:** `sys_write` copies and writes in pieces of at most 64 KiB (pieces end on a UTF-8 character boundary, the
  console prints each piece as text); `sendto` refuses datagrams larger than `MAX_UDP_PAYLOAD` *before* copying (EMSGSIZE).
  Programs still see one complete write – `ulib` does not expect short writes.
- **Test:** `syscheck`: 16 MiB into a pipe without a reader → EPIPE with < 1 MiB heap growth; `sendto` of 1 GiB → EMSGSIZE.
- **Remember:** the size of a kernel allocation must never be chosen by a user program.

### #17 · 2026-10-26 · Shootdown regression test too strict for CI runners
- **Symptom:** the first CI run (M47) failed on Ubuntu and Fedora alike: `tlb_shootdown_is_fast_while_all_cpus_are_busy`
  – "20 shootdowns took 72610 us" (Fedora: 74845 us) against a limit of 50 000 us. Locally the test passed.
- **Cause:** the limit was chosen from local runs. GitHub's shared runners emulate 4 CPUs with TCG on fewer real cores,
  so every IPI round trip takes longer. Not a kernel bug.
- **Fix:** limit raised to 1 s. The test still tells the two implementations apart: the old `run_on` shootdown never
  finished with all CPUs busy (30 s timeout).
- **Test:** the test itself, green in CI on Ubuntu and Fedora.
- **Remember:** a timing assertion must separate *good* from *broken* behaviour, not *fast machine* from *slow machine* –
  pick the limit from the broken case, not from the local measurement (see `docs/HACKING.md`, "Add a test").

### #18 · 2026-10-26 · `sleep_ms` could end up to one tick early
- **Symptom:** one local E2E run: `time hello` printed `real 0.095377 s` for a program that sleeps 100 ms (and itself
  reported "Slept for 100 ms", measured in ticks).
- **Cause:** the deadline was "now + ⌈ms / 10⌉ ticks". The tick that is already running counts fully, although part
  of it is over – a sleep starting just before a tick ended almost a whole tick early; `sleep_ms(10)` could return
  after a few microseconds.
- **Fix:** one tick more (`sleep_ms_or_abort`): a sleep now lasts at least `ms` and at most `ms` + 10 ms.
- **Test:** `irq::tests::sleep_never_ends_early` – 20 sleeps of 10 ms started at different points inside a tick,
  measured with the TSC clock; fails on the old code, passes on the new.
- **Remember:** a tick counter tells *which* tick it is, not *how far into it* – deadlines must round up.

### #19 · 2026-10-26 · A new process could miss its own table entry (SMP race)
- **Symptom:** CI on Fedora, E2E step `ls /bin | grep test | sort -r`: `sort` killed by a "page fault at
  0x7fffffeefff8 (page not present, write, user mode)" in `core::panicking::panic_nounwind_fmt` – 8 bytes below the
  1 MiB stack area. Not reproducible by running the pipeline 200 times locally.
- **Cause:** two bugs in a chain. (1) `process::spawn_with` made the new thread runnable (`task::spawn_user`) *before*
  inserting the process into the table. Another CPU – woken by an IPI because a thread became ready – could start the
  program at once; its first `brk` found no table entry and failed with EBADF, so the program's allocator could never
  get memory. (2) The allocation failure made Rust panic, and `ulib`'s panic handler formatted its message with
  `eprintln!`, which allocates – it panicked again, recursively, until the stack was used up.
- **Fix:** (1) `spawn_with` holds the process table lock while it creates the thread and inserts the entry – the order
  `spawn_thread` already used. (2) The panic handler formats into a 256-byte buffer on the stack and stops at a
  second panic ("panic while panicking").
- **Test:** `process::tests::first_syscall_of_a_new_process_finds_its_table_entry` (240 processes whose first syscall
  is `brk`; failed in 4 of 6 runs on the old code with "first brk returned -9", 0 of 7 on the new, also with 1 and
  2 CPUs); `fault oom` fills the heap to the last byte and must still print "panic: memory allocation of 1048576 bytes
  failed" (old handler: the same page fault below the stack as in CI).
- **Remember:** "interrupts off" protects against *this* CPU only – on SMP, anything a new thread may look at must
  exist before the thread becomes runnable.

### #20 · 2026-10-27 · DESIGN.md said there was no block cache
- **Symptom:** an outside review of the docs found two contradicting statements: "Disk caching and interrupts" says the
  root file system runs on a 1024-sector `BlockCache`, "File system" said "No block cache: data clusters are
  read/written directly".
- **Cause:** documentation only. The "File system" text was written at M15; M32 added `BlockCache` and updated its own
  section but not the older one. The code (`fs::RootDisk = BlockCache<SystemDisk>`) was right.
- **Fix:** the "File system" section now describes the caches as they are and states the limit of the power-off
  guarantee (after a command, not during one).
- **Test:** none possible for prose; `scripts/check-doc-refs.py` only checks that named symbols exist.
- **Remember:** a milestone that changes a layer must search the docs for every statement about that layer, not only
  edit its own section.

### #21 · 2026-10-27 · The heap could grow into the stack
- **Symptom:** none observed; found while placing the thread stack slots of M52 below the main stack.
- **Cause:** `USER_IMAGE_END` only kept the ELF segments 64 KiB below the stack area. The heap starts right after the
  image and may grow by `HEAP_MAX` (64 MiB) – a program whose image ended near `USER_IMAGE_END` could `brk` its heap
  into the stack range, and both would demand-page the same addresses. Only the program itself was affected (memory
  isolation between processes held), but it broke the stack guard.
- **Fix:** `USER_IMAGE_END = THREAD_STACKS_BOTTOM - STACK_GUARD - HEAP_MAX`: the largest heap behind the highest
  allowed image ends below a guard gap.
- **Test:** `process::tests::thread_stack_slots_have_guards` asserts the layout (fails with the old constant).
- **Remember:** a limit on one region (the image) is only safe together with the limits of the regions that grow out of
  it (the heap).

### #22 · 2026-10-27 · The TCP loss test needed almost the whole time limit of its test kernel
- **Symptom:** `make stress`, pass 1 with 4 CPUs: `netfault` killed by the 30 s timeout of `run-qemu.sh` while
  `every_fifth_packet_lost_the_data_still_arrives` ran. With 1 and 2 CPUs, and in 6 single runs, it passed.
- **Cause:** the test, not the kernel. 3 echoes of 20 KB with every 5th packet lost cost 36–49 retransmission timeouts of
  at least 200 ms each (go-back-N sends everything after a loss again, and every 5th of that is lost too) – 10–15 s of
  the 30 s limit. On a busy machine that was not enough. Runs with a 120 s limit never hung (6 of 6 passed in 18–22 s).
- **Fix:** 8 KB per echo and every 10th packet lost; the loss still hits the SYN, the SYN-ACK and the first ACK once
  each. The test prints its duration.
- **Test:** 6 runs with all 4 host cores busy: 2.7–6.1 s for the test, all passed; then the full `make stress`.
- **Remember:** a test that waits for timeouts must be sized against the time limit of the machine it runs on, with
  room to spare – the CI uses 120 s, a developer machine 30 s.

### #23 · 2026-10-27 · The DNS timeout E2E step expected an exact duration
- **Symptom:** `make e2e-uefi` on the 1.0.0 commit: `time host silent.yak.test …` printed `real 5.152603 s`, the step
  expected `real 4.`.
- **Cause:** the test (M58). 3 tries of 1.5 s are at least 4.5 s; how much longer depends on the machine.
- **Fix:** the step now only forbids giving up too early (`real 0.` … `real 3.`); the step's own timeout catches a hang.
- **Test:** `make e2e` and `make e2e-uefi` green.
- **Remember:** the same lesson as #22 – assert a lower bound for timeouts, never an exact time.

### #24 · 2026-10-29 · The `hello` sleep check in the userspace test allowed only one tick of delay
- **Symptom:** `make check` on a busy host: `tests/userspace.rs` failed at its first assertion – `hello` printed
  "Slept for 120 ms", the test accepted only 100 or 110 ms. Five runs right after it printed 110 ms and passed.
- **Cause:** the test, not the kernel. A sleep of 100 ms lasts at least 100 ms (bug #18); when the woken thread runs
  again depends on the timer ticks arriving on time, and under TCG on a loaded host a tick can come late.
- **Fix:** the test reads the number and checks 100 ≤ ms ≤ 300 – the lower bound stays exact, the upper one only catches a sleep
  that is far too long. `irq::tests::sleep_never_ends_early` still checks bug #18 precisely with the TSC clock.
- **Test:** `tests/userspace.rs` green in five runs in a row.
- **Remember:** the third time after #22 and #23 – an emulated machine gives lower bounds for time, never upper ones.

### #25 · 2026-10-29 · Course chapter 6: no timer interrupt under QEMU 8.2
- **Symptom:** CI job `course` on PR #9: `time::tests::sleep_never_ends_early` hung until the 120 s limit. Locally
  (Fedora, QEMU 10.2) all 29 tests passed. Reproduced with the same kernel under Ubuntu 24.04's QEMU 8.2.2 in a
  container: the normal kernel stops after "Timer: IRQ 0 on vector 32".
- **Diagnosis:** QEMU monitor under 8.2: `pic0: irr=01 imr=fe isr=00 irq_base=20` – the PIC holds the tick, moved and
  unmasked – and `LVT0 0x00018700 … masked ExtINT`, RFLAGS.IF = 1, the CPU in `hlt`. The chapter switched the local
  APIC off through `IA32_APIC_BASE` as the reference kernel did in M6 (bug #2), but QEMU 8.2 still sends the PIC's
  signal through LINT0, and Limine masked LINT0. QEMU 10.2 delivers it; where its code differs I did not find.
- **Fix:** unmasking LINT0 ("virtual wire mode") needs the APIC registers – memory-mapped at `0xFEE0_0000`, which
  Limine does not map (a read through the HHDM page-faults), or x2APIC MSRs, which QEMU 8.2's TCG does not offer.
  So from chapter 6 on the course starts QEMU with `-cpu qemu64,-apic`: no local APIC, the PIC goes straight to the
  CPU. The `IA32_APIC_BASE` code is gone from the chapter; the APIC returns in part IV.
- **Test:** `pic::tests::the_cpu_has_no_local_apic`; chapter 6's `make test` green under QEMU 8.2.2 (container) and
  10.2; with `-apic` removed the kernel hangs again. The CI job `course` (Ubuntu 24.04) runs it on every push.
- **Update (C12):** chapter 12 uses the APIC; from there on `run-qemu.sh` starts QEMU with `-cpu qemu64` again.
- **Remember:** behaviour that depends on emulator details needs a run on the oldest supported version – CI runs
  Ubuntu's QEMU, a developer machine often a much newer one.

### #26 · 2026-10-29 · `translate` was 4 KiB off inside the framebuffer's huge pages
- **Symptom:** found while writing course chapter 9, no visible effect in the kernel: the chapter's `translate`,
  written after the kernel's `translate_in`, gave `0xfd001000` instead of `0xfd000000` for the framebuffer's HHDM
  address `0xffff8000fd000000`. The kernel's function computed it the same way.
- **Cause:** Limine maps the framebuffer with 2 MiB pages and sets their PAT bit, which selects a caching type.
  In a 2 MiB or 1 GiB page entry that bit is bit 12 (`0xfd0010eb`), in a 4 KiB entry it is bit 7. `translate_in`
  took bits 12–51 as the address for every level and added the offset, so the PAT bit shifted the result by 4 KiB.
  Every caller in the kernel translates 4 KiB pages (user memory, the SMP trampoline check), which is why nothing broke.
- **Fix:** for a huge page the address is rounded down to the page size before the offset is added.
- **Test:** `mem::paging::tests::translate_ignores_the_pat_bit_of_huge_pages` (kernel) and
  `paging::tests::the_framebuffer_translates_exactly` (course chapter 9).
- **Remember:** an entry's bits mean different things on different levels – the Intel SDM's table per level, not
  one mask for all.

### #27 · 2026-11-01 · Course chapter 12: the PIT ticked twice as fast through the I/O APIC
- **Symptom:** found while writing course chapter 12, before it was published. All tests were green and
  `sleep_ms(1000)` reported 1010 ms – but `sleep 5000` in the shell returned after 2.7 s on the host clock (chapter
  11: 5.2 s). Every test measured time in the same ticks that were wrong, so none could notice.
- **Cause:** the chapter routes the PIT's IRQ 0 through the I/O APIC for a tenth of a second, to measure the local
  APIC timer against it. The PIT ran in mode 3 (square wave), as since chapter 6, and through the I/O APIC that gave
  two interrupts per period, 200 Hz: the calibration measured 312 274 APIC timer counts per tick instead of about
  625 000 (QEMU's APIC timer runs at 1 GHz, divided by 16). The PIC of chapters 6–11 gave one per period. The same
  under QEMU 8.2.2 and 10.2. In mode 2 (rate generator, one short pulse per period) the count is 624 593 and
  `sleep 5000` takes 5.2 s. The reference kernel is not affected: it measures the APIC timer with PIT channel 2,
  polled, and never routes IRQ 0.
- **Fix:** the chapter's `pit::init` uses mode 2.
- **Test:** `lapic::tests::the_timer_was_measured_against_a_100_hz_clock` (course chapter 12): 600 000–650 000
  counts per tick; with mode 3 it fails with `311689 counts per tick`.
- **Remember:** a clock cannot be checked against itself. A test of time needs a second, independent clock – here
  the APIC timer's known rate under QEMU, or the host's clock.

### #28 · 2026-11-01 · Course chapter 13: the boot hung now and then in `task::init`
- **Symptom:** found while testing chapter 14: the boot check `fault=overflow` failed 2 times in 20, and chapter 13
  (already merged) hung 1 time in 20 at the same place – after the `Keyboard:` line, before `Threads:`. Its seven
  test-kernel runs had all been green: the tests start the scheduler too, but the window is small.
- **Diagnosis:** booted in a loop until it hung, then `info registers` through the QEMU monitor: RIP in the idle
  thread's `hlt` (`task.rs:208`), interrupts on, RSP on the idle thread's stack – and `main` in no queue.
- **Cause:** `task::init` set up the scheduler in steps with interrupts on: first a scheduler whose `idle` field
  was 0 – thread 0 is `main` – then `spawn("idle")`, then the real idle id. A tick between the steps found a ready
  thread and called `yield_now`, which never queues the idle thread – and took `main` for it. `main` was never
  queued again, and the CPU halted in the idle thread for good. The reference kernel is not affected: its
  `task::init` runs entirely with interrupts off; the course chapter lost that while being made smaller.
- **Fix:** `init` builds both threads first (`new_thread`, the idle thread never queued) and installs the finished
  scheduler in one step with interrupts off. In chapters 13 and 14.
- **Test:** `task::tests::the_idle_thread_is_thread_1_and_never_queued`; 40 boots of chapter 13 without a hang
  (before: 3 of 40).
- **Remember:** a structure that an interrupt handler reads must never be visible half built – build it aside,
  then publish it in one step with interrupts off.

### #29 · 2026-11-06 · Course chapters 12–15: the timer calibration test failed on a busy host
- **Symptom:** while chapter 15 ran 6 times with all 4 host cores busy (to imitate a CI runner):
  `the_timer_was_measured_against_a_100_hz_clock` failed twice with 597 649 and 596 420 counts per tick.
- **Cause:** the test, not the kernel. The local APIC timer is measured against the PIT's interrupts; on a loaded host
  QEMU delivers them a little late, so the 10 ticks take a little longer and the count per tick comes out about 4 %
  low. The window 600 000–650 000 around the expected 625 000 left too little room.
- **Fix:** 550 000–700 000 in chapters 12 to 15. Bug #27 halved the value (about 312 000) and is still caught.
- **Test:** chapter 15's unit tests 4 times with the host fully loaded, all passed.
- **Remember:** like #22 and #23: a test that measures time needs room for a slow machine – here on both sides.

### #30 · 2026-11-06 · Course chapter 15: `join` returned while the ended thread was still on its CPU
- **Symptom:** chapter 15's unit tests, run 8 times, 4 of them with all host cores busy: `ended_threads_give_their_
  stack_back` failed twice – once 8 frames (one thread stack) were missing after all threads were joined.
- **Cause:** `exit` woke the joiners as soon as the thread was marked dead – but it was still on its CPU until the
  switch away from it had finished, so `reap` had to leave its stack alone. `join` returned, and the stack was freed
  only by a later `spawn` or `join`. On one CPU that gap was invisible: the joiner could only run after the switch.
- **Fix:** the joiners are woken in `finish_switch`, once the dead thread is off its CPU, and `join` waits for "dead
  and not on a CPU". The test's threads also wait for a signal, so that none ends before the frames are counted.
- **Test:** `ended_threads_give_their_stack_back`, 6 runs, 4 with the host loaded: all passed.
- **Remember:** on SMP, "the thread ended" and "the thread's stack is free" are two moments, not one.

### #31 · 2026-11-06 · Course chapters 15–20: a GDT test asked whichever CPU the test thread was on
- **Symptom:** `make course` for release 1.1.0: chapter 20's `gdt::tests::gdtr_points_to_our_table` failed once – the
  GDTR held a heap address, the test expected the boot CPU's static GDT. CI and all earlier runs had passed.
- **Cause:** the test, not the kernel. Since chapter 15 every CPU runs threads, so the test thread `main` may have
  moved to an AP – and each AP loads a GDT of its own (chapter 14). `sgdt` answered for the CPU the test ran on.
- **Fix:** the test asks every CPU itself with `smp::run_on`: CPU 0 has the static GDT, every CPU the right size,
  no two CPUs the same table. Changed in chapters 15–20 (chapter 14's threads stay on the BSP).
- **Test:** the fixed test, 3 runs of chapter 20 and one of each of chapters 15–19: all passed.
- **Remember:** "the CPU I run on" is a moving target once threads migrate – a per-CPU question has to be asked on
  that CPU (as chapter 15 learned for the double fault stack).

### #32 · 2026-11-27 · Course chapters 20 and 21: `write(0, 0)` panics the kernel
- **Symptom:** a ring 3 program that calls `write` with address 0 and length 0 ends the whole kernel with
  `unsafe precondition(s) violated: slice::from_raw_parts requires the pointer to be aligned and non-null` – found by
  a probe test while writing chapter 21, which copies chapter 20's `user_bytes`.
- **Cause:** the same as #12 of the reference kernel: `user_bytes` accepted an empty range (the page loop does not run)
  and then built `from_raw_parts(address as *const u8, 0)` from the unchecked address. With a null pointer that is
  undefined behaviour, which the debug build checks.
- **Fix:** `user_bytes` returns an empty slice for length 0 before it looks at the address. **Done in chapters 20 (added after release
  1.1.0, as was done for #31, with its page) and in chapters 21 and later.**
- **Test:** `writing_nothing_is_fine_whatever_the_address` (chapters 20 and 21): a program that writes 0 bytes from address 0
  exits with 0; `user_bytes(0, 0)` and `user_bytes(u64::MAX, 0)` are empty slices. Counter-check: without the early
  return the test panics in `from_raw_parts`.
- **Remember:** "an accessible empty range is no licence to dereference its pointer" (#12) – a new copy of an old
  helper needs the old tests.

### #33 · 2026-11-27 · Course chapter 22: a test expected a kernel SS that ring 3 had made null
- **Symptom:** with chapter 22's file tests, `gdt::tests::our_segments_are_loaded` (chapter 4: is SS the kernel's data
  selector?) failed with `left: 0, right: 16`.
- **Cause:** a test, not the kernel. An interrupt that comes from ring 3 (a system call, the timer) makes the CPU load a
  *null* SS, and nothing loads it again. A probe before the fix: SS 16 on all four CPUs before four programs ran,
  `[0, 0, 16, 16]` after them. In 64-bit mode a null SS is legal in ring 0 (base and limit of the stack segment are
  ignored). The test passed in chapters 20 and 21 only because it runs before the first ring 3 program there; the new
  tests of chapter 22 (`files`) sort before `gdt`.
- **Fix:** the assertion accepts the kernel's data selector *or* 0, with a comment; chapter 22 and later. Chapters 4–21
  are unchanged (their order of tests never exposes it).
- **Test:** `our_segments_are_loaded` itself, now after programs have run.
- **Remember:** a test that reads CPU state is as good as the history of that CPU. Which CPU, and what ran on it before,
  decide (see also #31).

### #34 · 2026-12-22 · Course chapters 20–30: with one CPU the kernel can hang in `println!`
- **Symptom:** `KERNEL_SMP=1 cargo test` in chapter 25 timed out after 30 s in 6 of 6 runs (and in 9 of 10 runs of the copy
  that became chapter 26), always in or right after `four_parents_with_two_children_each_at_once` (twelve processes, one
  of them stopped by a general protection fault); chapter 24 hung in 2 of 4 runs, chapters 20 to 23 in none of 4. A 90 s
  limit did not help: the test is stuck, not slow. The default of 4 CPUs (`make test`, CI) never showed it, which is why
  it went unnoticed; an earlier single run of chapter 25 with one CPU had passed.
- **Diagnosis:** QEMU with `-s`, gdb attached after the hang: the only CPU spins in `spin::Mutex<Option<Console>>::lock`
  (called from the printing code); `addr2line` resolves the return addresses to the console lock. The holder was not
  identified directly - the cause below is the one that fits and that the fix removes.
- **Cause:** `console::_print` locked the console with interrupts *on*. A thread that prints from a system call
  (`write`, `console_write`) can be taken off the CPU by the timer while it holds the lock; then a thread that prints from a
  *handler* - the message "Ring 3: general protection fault ... the program is ended" comes from the exception handler,
  which runs with interrupts off - spins on the lock, and nobody can run the holder again: with one CPU there is no other
  CPU to do it, and the spinning handler never lets the timer in. With 4 CPUs the holder is on another CPU and releases the
  lock. The reference kernel disables interrupts around its console output (`kernel/src/console.rs`), the course chapters
  did not.
- **Fix:** `_print` runs the serial write and the console write inside `interrupts::without_interrupts`. **Done in chapters 21 to
  30** (21–30 were not released; 1.1.0 has chapters 1–20) **and, on the owner's decision of 2026-12-22, in chapter 20** (released in
  1.1.0: the same code and the same hang possible in principle; the tests of chapters 20–23 did not show it in 4 runs each;
  after the fix chapter 20 passed 6 of 6 further runs with `KERNEL_SMP=1` – there is no "before" series to compare). **Chapters 3–19 are not
  affected:** their handlers print with `serial_println!` only, which takes no lock; chapter 20 is the first with a `println!` in a handler.
- **Test:** `printing_happens_with_interrupts_off` (chapters 20 to 30, in `console.rs`): the text is formatted while the
  console is locked; the test makes `Display` record whether interrupts are on at that moment (they must be off), and checks
  that they are on again afterwards. Counter-check: without `without_interrupts` the test fails
  (`left: Some(true)`). The hang itself: after the fix chapter 25 passed 6 of 6 runs with `KERNEL_SMP=1` (before: 0 of 6) and
  chapter 24 4 of 4 (before: 2 of 4).
- **Remember:** a lock that an interrupt handler may take must never be held with interrupts on - and "works with 4 CPUs"
  says nothing about it. Run the unit tests with `KERNEL_SMP=1` more than once.

### #35 · 2026-12-22 · Course chapters 23–25: with one CPU the page fault handler can wait for ever for a lock
- **Symptom:** after #34 was fixed, `KERNEL_SMP=1 cargo test` of the chapter 26 copy still timed out in 2 of 6 runs (and once in a later manual loop of 11), right after a test of `demand.rs` (`pages_given_back_are_gone_for_good`, a program that touches its heap while others run). 4 CPUs
  (`make test`, CI): never.
- **Diagnosis:** QEMU with `-s` and gdb attached after the hang, with the symbols of the test binary: the only CPU is in
  `spin::Mutex::lock` on `kernel::paging::LOCK`, called from `paging::map_in` ← `demand::map_fresh` ←
  `demand::handle_page_fault` ← `interrupts::page_fault`. The holder was not identified directly.
- **Cause:** chapter 23 made the page fault handler map a heap page on its first touch. The handler runs with interrupts
  off, and it takes `paging::LOCK` and, for the frame, the lock of the frame allocator (`pmm::PMM`). Threads took both locks
  with interrupts *on* - `paging.rs` even said "No interrupt handler maps pages, so interrupts may stay on", which stopped
  being true in chapter 23. A thread that held one when the timer took the CPU from it left the handler waiting for ever (one
  CPU: nobody else can run the holder). The reference kernel takes both locks with interrupts off.
- **Fix:** `map_in` and `unmap` run their locked part inside `interrupts::without_interrupts`; the frame allocator's
  functions go through `with_frames`, which does the same. The comments that said the opposite are corrected. **Done in
  chapters 23 to 26** (the bug cannot occur earlier: no handler maps pages there).
- **Test:** `paging::tests::the_tables_are_changed_with_interrupts_off` and `pmm::tests::the_allocator_is_locked_with_interrupts_off`: a
  flag set inside the locked section records whether interrupts were on; it must stay false. Counter-check (each on its own):
  without the wrapper the test fails with "interrupts were on while the lock was held". After the fix chapter 26 ran 25 of 25
  times with one CPU, chapters 23, 24 and 25 8 of 8 each.
- **Remember:** the same rule as #34 - *a lock that a handler may take must never be held with interrupts on* - and it
  must be checked again whenever a handler learns to do more (chapter 23: the page fault handler maps).

### #36 · 2026-12-22 · Course chapters 9–30: the page tables of the kernel stack area are made when needed, so tests that count free frames depend on where the next stack lies
- **Symptom:** in chapter 31, `KERNEL_SMP=1 cargo test` failed in 8 of 8 runs in `user::tests::...` (the test that starts `/bin/sh` and stops `count | wc` with Ctrl+C):
  `everything was given back`, one frame short (`left: 26986, right: 26987`). With 2 and 4 CPUs the same tests passed; chapter 30, without the new socket tests, passed with 1 CPU 8 of 8.
- **Diagnosis:** a test that starts `/bin/udp` 200 times and prints the free frames showed the count falling by one frame every 40–50 programs, even for `/bin/hello`
  and with no growth of the kernel heap (`heap::mapped()` constant). `stack.rs` says "virtual addresses are plentiful: they are never reused": every stack gets new addresses, and every 512 pages (2 MiB) of
  them need a new page table, which `paging::unmap` does not give back. A stack of a thread is 8 pages + a guard page: one page table per ~57 stacks. A test that counts frames across a few programs
  fails whenever such a 2 MiB border lies inside it - which depends on how many stacks all the tests before it used.
- **Cause:** the frame count of the kernel is not constant while programs run, though nothing is leaked: page tables of the stack area are taken at the moment a stack first lies in a new 2 MiB.
  I first tried to use the addresses again (a list of stacks given back): with 4 CPUs the kernel then crashed in `demand::tests::programs_give_their_heap_back` (a fetch at address 0 in kernel mode) - another CPU still had the
  old translation in its TLB, and the chapters have no TLB shootdown. That is why the addresses were never reused.
- **Fix:** **chapter 31 on:** `stack::prepare()` (after `paging::init`, in the normal and the test boot) makes the page tables of the first 64 MiB of stack addresses: it maps a page at the start of every 2 MiB and
  unmaps it again - the tables stay. 32 frames at boot; after about 1800 threads the drift starts again. **Chapters 9–30 are not changed** (their tests pass; the fragility is in them as well). Reusing the addresses with a
  TLB shootdown is planned for chapter 35 (memory reclaim).
- **Resolved in chapter 35 (2026-12-23):** `tlb::shootdown` and `stack::settle` make the addresses reusable; `stack::tests::threads_made_and_ended_over_and_over_cost_no_frames_and_the_addresses_stay_few` runs 3000 threads (more than the ~1800 that `prepare` covers) without a frame lost. Counter-check: the shootdown removed - the crash of this entry (a fetch at address 0 in kernel mode) returns in `demand::tests::the_first_touch_of_a_page_maps_it_zeroed`. Chapters 9–34 are not changed.
- **Test:** `stack::tests::stacks_made_and_given_back_over_and_over_cost_no_frames_and_no_page_tables` (800 stacks of 9 pages in a loop: not one frame) and the 100-programs test in `socket.rs` (`a_hundred_datagrams_through_the_card_and_back`: not one
  frame in 90 programs). Counter-check: `prepare` switched off - the 100-programs test fails (`26950` against `26952` with 4 CPUs, `26993` against `26994` with 1). After the fix chapter 31 passed `KERNEL_SMP=1` 8 of 8, `=2` 2 of 2, `=4` 1 of 1.
- **Remember:** "a frame count is the same before and after" is only true if nothing in between may *grow* a table that is never given back (page tables, the heap). The 100-programs test checks the heap too (`heap::mapped()`).

### #37 · 2026-12-23 · Course chapter 32: the thread of the network was started only by the test boot, not by the one that runs the shell
- **Symptom:** none that a test showed. All 352 tests of chapter 32 passed, and the programs `tcp` and `tcp echo` worked in the shell - because a program that is in a call looks at the card
  and at the timers itself. Found by reading `main.rs` while building chapter 33: `net::start_worker()` was in the `kmain` of the test build only.
- **Cause:** a *connection that nobody waits for* (a closed one, in its `TIME-WAIT` or waiting for the last ACK) is finished by the thread of the network and by nothing else. In the normal boot there was
  no such thread, so such connections stayed in the table of 32 until a later program happened to be in a call - and a program that ends leaves its connection and nobody to finish it.
  The test `a_connection_that_the_program_has_closed_is_finished_by_the_thread_of_the_network_alone` could not see it: it runs in the test boot, which had the thread.
- **Fix:** `net::init()` starts the thread itself (`start_worker`), so no boot can forget it; the call in the test `kmain` is gone. New kernel shell command `sockets` (UDP and TCP sockets that exist).
- **Test:** the boot check of `make test` now types, after the programs of the course and `exit`, `sleep 1500` and `sockets` in the kernel's shell, and `expected.txt` has the line `sockets: 0 UDP, 0 TCP`; and
  `shell::tests::sockets_counts_what_the_stack_has`. Counter-check: the call in `net::init` removed and put into the test `kmain` instead - **all 353 unit tests pass, the boot check is red** (`sockets: 0 UDP, 0 TCP` is missing).
- **Remember:** the test boot and the normal boot are two different `kmain`s. What a feature needs at start-up belongs into the function that *creates* the thing (`init`), not into the list of calls of one of the boots - and a
  feature of the normal boot needs a check in `expected.txt`, because the unit tests do not run it.

### #38 · 2026-12-23 · Course chapters 13–35: a program could panic the kernel by being unlucky with frames (`task::new_thread`)
- **Symptom:** none in any test of chapters 13–35. Found by the first run of `chaos::a_program_that_asks_for_a_stack_and_a_thread_is_told_no_when_there_is_no_frame` (chapter 36), which starts `/bin/stackguard` with the *n*-th zeroed frame failing:
  `Error: panicked at src/task.rs:347:43: frames for a thread stack: OutOfFrames`.
- **Cause:** `task::new_thread` made the kernel stack of every thread with `stack::alloc(STACK_PAGES).expect("frames for a thread stack")` (there since chapter 13). That is right for a thread the kernel starts itself, and wrong for the two places where a *program* causes a thread: `user::spawn_with` (a program is started on a thread of the kernel) and `thread_create` (chapter 29): when the 8 frames of the stack are not there, the kernel panics.
- **Fix (in chapter 36 only - chapters 13–35 stay as they were, as the earlier chapters are not changed for this):** `new_thread` returns `Result<Box<Thread>, MapError>`; new `task::try_spawn_in` returns the error; `spawn_in` (the kernel's own threads) keeps an `expect`; `user::spawn_with` answers `SpawnError::Memory`, `thread::create` answers `-ENOMEM`.
- **Test:** `chaos::a_program_that_asks_for_a_stack_and_a_thread_is_told_no_when_there_is_no_frame` and the two tests of `hello`/`heap` under failure at every frame. Counter-check M10 (`mutations.json`): the `expect` put back - red with the panic above.
- **Remember:** an `expect` on an allocation is a decision that the failure cannot happen. It is only true as long as nobody *outside* the kernel can make it happen; the day a program can ask for the thing, it becomes a hole. `inject.rs` fails the *n*-th zeroed frame - the heap is not covered (a failed `Box::new` is a panic by design).

### #39 · 2026-12-23 · Course chapter 33: the HTTP client accepted a response with the status 000
- **Symptom:** none in the tests of chapters 33–35. The fuzz test `no_damaged_http_head_makes_the_parser_panic_or_lie` (chapter 36) damages four response heads and failed in its first run: `Error: panicked at src/appproto.rs:790:17: status 0`.
- **Cause:** `http::parse_head` (`user/src/http.rs`) read three digits and took them as the status. RFC 9110 section 15 (read): "All valid status codes are within the range of 100 to 599, inclusive"; "A client that receives a response with an invalid status code SHOULD process the response as if it had a 5xx (Server Error) status code."
- **Fix (chapter 36 only):** a status outside 100..599 is refused with `HttpError::BadStatusLine` (not treated as a 5xx - my decision, noted on the page).
- **Test:** `appproto::a_status_outside_100_to_599_is_refused` (000, 001, 099, 600, 999 refused; 100, 200, 404, 599 accepted). Counter-check M9: the check removed - red (`000`).

### #40 · 2026-12-23 · Course chapter 35: a test demanded of the hardware what it does not promise
- **Symptom:** `tlb::another_cpu_goes_on_using_a_translation_that_cpu_0_has_dropped_until_it_is_shot_down` failed in one of the first full runs of chapter 36 (`CPU 1 should still hold the old translation`, left 231, right 29: it read the new value). It had passed in the 11 runs of chapter 35's SMP series.
- **Cause:** the test demanded that *every* other CPU still holds the stale translation in *every* try. A CPU may drop a translation by itself (another access pushes it out of the TLB, a switch of the tables flushes it): a stale translation is a danger, not a certainty.
- **Fix:** the test tries up to 50 times and requires that some CPU was stale in at least one try (not with one CPU), and - the half the kernel depends on - that after `shootdown` no CPU ever is, in every try. Changed in chapter 35 (own commit) and chapter 36. I do not know how often the first version would have failed: one failure in the few runs that were made.
- **Test:** the test itself; 11 runs of the SMP series of chapter 36 (8x 1 CPU, 2x 2, 1x 4) and `make test` pass.
- **Remember:** a test that shows a *danger* must not demand that the danger happens every time; demand it in at least one of many tries, and demand the *protection* in every one.

### #41 · 2026-12-24 · Course chapters 33–36: a test demanded of the host's network what it does not promise
- **Symptom:** the first CI run of pull request #27 (release 2.0.0): `make course` failed in chapters 33, 34, 35 and 36 – `kernel::appproto::a_name_is_found_by_dns_and_the_host_header_says_it` expected `http: connect to 10.0.2.101 port 81: -111` and got `-110`. The same tests had passed in the sandbox where the chapters were written (`make course` 36 of 36, three times).
- **Cause:** `10.0.2.101` is the address that `guestfwd` gives to the web server; only port 80 is forwarded. QEMU's user network tries a connection to any other port of that address on the *host's* network. In the sandbox the host answered with a reset (`-111`), on the GitHub runner the packets were dropped (`-110` after the 3 s of the connect timeout). The test checked the environment, not the kernel.
- **Fix:** the test asks `10.0.2.2` port 81 (QEMU turns it into the host's loopback, where a port without a listener is refused everywhere); the page of chapter 33 shows that call. Changed in chapters 33–36 (`appproto.rs`).
- **Test:** the test itself; `make test` of chapters 33–36 passes here, and the CI run after the fix (see `docs/PROGRESS.md`, M62). Chapter 32's test of a closed port at `10.0.2.2` had passed on the runner before.
- **Remember:** `make course` green in one environment is not proof for another. A test that goes through QEMU's user network may only demand what QEMU itself decides (the `guestfwd` services, the gateway, ARP), never what the host's network decides.

## Known pitfalls (not bugs, but worth remembering)
- **The Limine host utility (`limine bios-install`) needs a C compiler** (`gcc`). It is not required for booting the ISO
  in QEMU with `-cdrom`; it is only needed to make the ISO bootable as a hard disk / USB image.
- **`sudo` does not work through `!` in Claude Code** because there is no TTY for the password prompt. I run installs in a separate terminal.
- **`cargo fmt -- <file>` formats the whole crate**, not just the file. Format deliberately with `make fmt`, and commit pure
  formatting separately from functional changes.
- **Limine sets the USER bit on its upper-half page tables** (PML4/PDPT/PD entries; the leaf entries are supervisor-only).
  Harmless while the leaves are right, but `paging::init` clears USER in all upper-half PML4 entries so ring 3 can never
  reach kernel memory by accident (found by the test `kernel_half_is_fully_populated`).
- **`x86_64-unknown-none` defaults to `code-model=kernel`** (addresses in the top 2 GiB). User programs linked at 0x40_0000
  need `-C code-model=small`, otherwise GNU ld fails with "relocation truncated to fit".
- **LLVM may delete an unused allocation and assume it succeeded.** `alloc(huge).is_null()` was optimized to `false` in
  `heaptest`, so the "allocation must fail" check failed although the kernel refused the memory. Pass the pointer through
  `core::hint::black_box` when testing allocation failure.
- **Empty slices from Rust come with dangling pointers** (e.g. `0x1` for an empty `Vec<u8>`). The syscall pointer check
  rejected `spawn(path, [])` with `EFAULT` because page 0 is unmapped; zero-length ranges are now always accepted.
- **The serial console sends `\r\n` for every `\n`.** E2E expectations spanning several lines must contain `\r\n`.
- **rustc no longer accepts `+sse` / `-soft-float` on `x86_64-unknown-none`** ("must be disabled to ensure that the ABI of
  the current target can be implemented correctly", soon a hard error). Hard-float user programs need their own target JSON
  and `-Zbuild-std`; build scripts of `core`'s dependencies then need a host C toolchain (`gcc`, glibc headers/crt files).
- **LLVM's assembler rejects label differences inside memory operands** in `global_asm!` (Intel syntax):
  `mov eax, [ebx + (a - b)]` → "cannot use more than one symbol in memory operand". Encode such instructions with
  `.byte` and put the difference into a `.word`/`.long` (see the SMP trampoline).
- **The page allocator hands out the lowest frames first**, so memory below 1 MiB is gone after early boot. Hardware that
  needs low memory (the SMP trampoline) must reserve it at `pmm::init` time.
- **`spin` 0.12's `Mutex` has no `as_mut_ptr`.** To use the data of a lock you own without a guard (the scheduler lock is
  released by the *next* thread after a switch), keep the address of the data from a guard taken at init
  (`task::SCHEDULER_DATA`) and call `force_unlock` afterwards.
- **Limine's stack has no guard page** – a stack overflow silently corrupts memory instead of faulting (until M9 gives us our own stack).
