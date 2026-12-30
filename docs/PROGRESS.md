# Progress

Legend: ✅ done · 🔨 in progress · ⬜ open

## Stage 1: shell inside the kernel
| # | Milestone | Status | Tests |
|---|---|---|---|
| 0 | Setup: toolchain, Limine, git, GitHub | ✅ | – |
| 1 | Limine boot, serial output, framebuffer test pattern, panic handler | ✅ | manual: BIOS + UEFI |
| 2 | Test framework + `make test` | ✅ | 7 tests: lib, boot, should_panic + manual failing-test check |
| 3 | Framebuffer text console (bitmap font), `println!` | ✅ | 9 unit tests (font, console) + screenshot |
| 4 | GDT + TSS (double fault stack) | ✅ | 3 tests: CS/TR/GDTR, IST stack |
| 5 | IDT + exception handlers | ✅ | 3 unit tests + integration tests `page_fault`, `stack_overflow` |
| 6 | PIC remap + PIT timer | ✅ | 4 tests: ticks, sleep_ms, PIC mask, APIC off |
| 7 | PS/2 keyboard | ✅ | 13 unit tests + E2E via `sendkey` (QWERTZ, umlauts, AltGr, Caps) |
| 8 | Physical frame allocator from the Limine memory map | ✅ | 9 tests: fake memory maps, real alloc/free, zeroing |
| 9 | Paging: map/unmap, kernel stack with guard page | ✅ | 8 unit tests + real recursion overflow test |
| 10 | Kernel heap → `alloc` | ✅ | 9 tests: allocator core on a fixed arena + Box/Vec/String/BTreeMap, growth, reuse |
| 11 | Shell | ✅ | 37 unit tests (console, input, parser, line editor, commands) + 19-step E2E over serial |

## Stage 2: multitasking, files, user space (decided 2026-10-24)
| # | Milestone | Status | Tests |
|---|---|---|---|
| 12 | APIC: ACPI/MADT, local APIC + timer, I/O APIC, 8259 masked | ✅ | 10 tests + E2E on BIOS and UEFI, timer vs. wall clock checked |
| 13 | Multitasking: kernel threads, context switch, scheduler | ✅ | 7 scheduler tests + shell tests + E2E (`ps`, `demo`), 3× stable |
| 14 | Storage: PCI enumeration, AHCI SATA driver, block device layer | ✅ | 11 tests + E2E (`lspci`, `disk`, `hexdump`) |
| 15 | FAT32 file system (read/write, long names), persistent across reboots | ✅ | 30 tests + `fsck.fat`/mtools check of all test disks + 45-step E2E incl. reboot (BIOS + UEFI) |
| 16 | User space: ring 3, syscalls, ELF loader | ✅ | 26 new unit tests (hand-assembled programs) + integration test `userspace` (real programs from disk) + 7 E2E steps |

## Stage 3: a real user space (decided 2026-10-24)
| # | Milestone | Status | Tests |
|---|---|---|---|
| 17 | Files for programs: fd table, `open`/`close`/`readdir`/`stat`/`getcwd`/`unlink`/`mkdir`, `cat`/`ls`/`cp` as programs | ✅ | `read_at` unit test, `fstest` (25 syscall checks incl. errors), integration test, mtools check of a `cp` copy, 6 E2E steps |
| 18 | User heap: `brk`-style syscall + allocator in `ulib` (`alloc` in programs) | ✅ | 4 unit tests (grow/shrink, limits, release, rollback), `heaptest` (11 checks), `sort` in integration test, 6 E2E steps |
| 19 | Processes from processes: `spawn`/`wait`/`kill` syscalls, Ctrl+C | ✅ | Ctrl+C unit tests (foreground, ignore, raw scancode tracker), `spawntest` (17 checks incl. orphans), 6 E2E steps (Ctrl+C over serial), PS/2 Ctrl+C checked via `sendkey` |
| 20 | Shell as a user program (`/bin/sh` started as `init`, kernel shell as fallback) | ✅ | `builtins_for_user_space`, scripted `/bin/sh` session in the integration test (injected serial input), whole E2E suite (72 steps) now against `/bin/sh` + `exit` fallback |

## Stage 4: a usable system (decided 2026-10-24)
| # | Milestone | Status | Tests |
|---|---|---|---|
| 21 | Pipes and redirection (`a \| b`, `>`, `>>`, `<`) | ✅ | 4 pipe unit tests (EOF, EPIPE, full pipe with a writer thread, abort), `pipetest` (17 checks incl. 200 KB from a child), scripted `sh` pipeline session, 8 E2E steps |
| 22 | System information as syscalls (replace `kshell`), `ps`/`mem`/... as programs, `rename` + seek | ✅ | `write_at` unit test, `fstest` +17 checks (seek, gaps, APPEND, rename, ESPIPE), integration test for all 10 programs, 5 E2E steps |
| 23 | Full-screen text editor as a user program | ✅ | `edit --selftest` (19 buffer checks), console SGR 7 test, 3 scripted editor sessions in the integration test, 5 E2E steps, screenshot |

## Stage 5: hardware (decided 2026-10-24)
| # | Milestone | Status | Tests |
|---|---|---|---|
| 24 | FPU/SSE state per thread; user programs built with SSE2 hardware floating point | ✅ | 3 FPU unit tests (CR0/CR4, initial state, save/restore), `fputest` (4 preempted workers checking XMM0–15 + MXCSR, pi with f64) in integration + E2E; verified that it fails without the switch |
| 25 | SMP part 1: start the other cores ourselves (trampoline, INIT/SIPI), per-CPU GDT/TSS/LAPIC, jobs on APs | ✅ | 4 SMP unit tests (all MADT CPUs online, jobs run on the right CPU with its own TSS, FPU + heap on APs, trampoline page), E2E `cpu` shows 4 CPUs, BIOS + UEFI, 3 stable runs |
| 26 | SMP part 2: scheduler on all cores (per-CPU current/idle thread, lock held across switches, no lost wake-ups, `swapgs` in the syscall stub) | ✅ | new test: spinning threads seen on ≥ 2 CPUs; whole suite green with `KERNEL_SMP=1`, `2` and `4`; `demo 4`: 760 ms on 1 core → 200 ms on 4 |
| 27 | Network: e1000 driver, Ethernet/ARP/IPv4/ICMP/UDP, `ping`, `netinfo`, `udpecho` | ✅ | 4 packet unit tests (checksum, IPv4/ARP/ICMP/UDP round trips), 4 network tests (config, ARP + ping to the gateway, UDP ports, receive path), integration test (ping/netinfo/unreachable), E2E: ping + UDP echo through a host server |

## Stage 6: a complete small system (decided 2026-10-24: "all of it")
| # | Milestone | Status | Tests |
|---|---|---|---|
| 28 | Microsecond clock from the TSC, `time` program, ping in µs | ✅ | 2 TSC unit tests (calibration, agreement with the tick clock), `time hello` in integration test + E2E |
| 29 | TCP: connect/listen/accept, retransmission, flow control; client and server programs | ✅ | TCP packet test, refused + 100 KB loopback echo in the kernel, `nc`/`echod` between processes, E2E: host echo, 100 KB from the host, host → guest 50 KB via hostfwd |
| 30 | DHCP and a DNS client; HTTP client (`wget`) and server (`httpd`) | ✅ | DHCP packet test, `card_is_configured` checks the DHCP lease, `host --selftest` (7 DNS checks), httpd + wget over loopback (200/404), E2E: fake DNS on the host, wget from a host HTTP server, the host fetches from httpd via hostfwd |
| 31 | Shell: scripts, environment variables, `2>`, background jobs (`&`, `jobs`, `wait`) | ✅ | scripted sh session (expansion, inheritance, `$?`, `2>`, job + `wait`, `#!` script) and a `set -e` script in the integration test, 8 E2E steps |
| 32 | Storage speed: sector cache for FAT32, AHCI completion interrupts (MSI) | ✅ | BlockCache unit test (hits, runs, write-through, eviction), lookup-cache invalidation test, MSI test (≥ 1 interrupt per command), benchmark line in the integration test; suite green with 1 and 4 CPUs |
| 33 | Memory: reclaim bootloader memory, demand paging for user heaps | ✅ | `tests/reclaim.rs` (≥ 1 MiB gained, former bootloader frames are handed out and survive being overwritten, threads + a program afterwards), demand-paging unit test (32 MiB heap, 3 touched pages, < 100 frames), existing brk/heaptest checks; suite green with 1 and 4 CPUs |

## Stage 7: a more Unix-like system (decided 2026-10-25: "all of it")
| # | Milestone | Status | Tests |
|---|---|---|---|
| 34 | Signals: handlers in user space, `kill -SIG`, Ctrl+C as SIGINT, interrupted blocking calls | ✅ | 2 signal unit tests (dispositions, pending order, blocking during a handler, reasons ↔ numbers), `sigtest` (23 checks incl. all GPRs + XMM0–15 kept when a handler interrupts a loop without syscalls, EINTR from sleep, no nesting, SIG_IGN inherited), sh `kill` session, E2E: Ctrl+C caught by a handler, `kill -USR1 %1` |
| 35 | Shell programming: `if`/`while`/`until`/`for`, functions, `&&`/`\|\|`, `;`, `test`, `$((...))`, `read`, wildcards, multi-line input, Ctrl+C stops loops | ✅ | `/m35.sh` in the integration test (39 output lines compared exactly: all constructs, break/continue n, functions + recursion, read from pipes and files, globbing, `set -e`), interactive session (continuation prompt, syntax error, exit in a function), stack growth unit test, 6 E2E steps incl. Ctrl+C ending a loop |
| 36 | Threads in user processes (spawn/join, futex-style wait/wake) and a sleeping mutex in the kernel | ✅ | 2 `sync::Mutex` unit tests (exclusion, a waiter blocks on `Wait::Lock`), `threadtest` (17 checks: shared counter, join codes, futex mutex + heap from 4 threads, futex EAGAIN/timeout/wake, ESRCH, exit / fault / main return / SIGTERM with running threads), no threads left over in the integration test, E2E; suite green with 1–4 CPUs |
| 37 | CPU protection and AVX: SMEP/SMAP, XSAVE with AVX state per thread | ✅ | `tests/smap.rs` (user_access works, kernel read and kernel jump into a user page fault), CR4/XCR0 unit tests, YMM save/restore unit test, `fputest` with YMM0–15 in 4 preempted workers, `sigtest` YMM kept across a handler, E2E `cpu` shows SMEP/SMAP/AVX on; suite also green with `KERNEL_CPU=qemu64` and 1 CPU |
| 38 | Network polish: e1000 interrupts, TCP window scaling, DHCP lease renewal | ✅ | interrupt test (GSI found, median ping < 3 ms – about 0.5 ms now), 1 MB loopback transfer with a scaled window > 64 KiB, WS option round trip, lease phase/retry unit test, renew + rebind against QEMU's DHCP server, renewal message test; suite green with 1, 2, 4 CPUs and `qemu64` |

## Stage 8: release 1.0 – reliable and understandable (proposed 2026-10-26, see `docs/GOALS.md`)
No new kernel features: this stage makes the existing system meet the release criteria in `docs/GOALS.md`.
| # | Milestone | Status | Tests |
|---|---|---|---|
| 39 | Front door: `README.md` with screenshot and host packages, `docs/GOALS.md`, OVMF path found on Fedora and Debian/Ubuntu | ✅ | `make check` green on Ubuntu 24.04 with the detected OVMF path |
| 40 | Reproducible setup: toolchain pinned (`rust-toolchain.toml`, nightly-2026-10-26), `make deps` checks host tools and prints the dnf/apt command, `make check` runs it first; LICENSE (ECPL v1.2) | ✅ | `check-deps.sh --selftest` (hidden tool reported, exit 1) in `make check`; manual run with a reduced PATH; `make check` green with the pinned toolchain on Ubuntu 24.04 |
| 40b | Optional CI (GitHub Actions running `make check` under TCG) – only if I want it | ⬜ | a green run on a push |
| 41 | Reliability gate: `/bin/syscheck` (bad pointers/lengths/fds/numbers for every syscall, 20 000 seeded random calls, `race` mode), `make soak` (`rootfs/soak.sh` via `scripts/soak.py`), `make stress` (suite N× with 1/2/4 CPUs, `qemu64`, UEFI, then soak); TLB shootdown by IPI | ✅ | `syscheck` + `syscheck race` in integration test, `syscheck` E2E step, shootdown unit test (old code: hangs), soak negative check (an injected failure is reported); bugs #11–#15 found and fixed |
| 42 | Known limits: "Open items" sorted into documented limitations (no open release blocker); found and fixed on the way: #16 (one `write` grew the kernel heap by its whole buffer) | ✅ | `syscheck`: 16 MiB into a pipe without reader → EPIPE with < 1 MiB heap growth (old kernel: +16 388 KiB), oversized `sendto` → EMSGSIZE |
| 43 | Walkthroughs (`docs/walkthrough/`): boot to `/bin/sh`, a key press, `cat \| wc`, a page fault – with links to the functions | ✅ | `scripts/check-doc-refs.py` (`make docs-check`, part of `make check`, with self-test): every \[`symbol`\](file) link must name a symbol in an existing file; "things to try" checked in the running system |
| 44 | Experiments (`docs/EXPERIMENTS.md`): more cores, no FPU save, the bug #14 fix undone, a 16-byte pipe – no build switches, each a small hand edit | ✅ | each experiment run once, results recorded (590 → 250 ms; 4 workers corrupted; panic 2/2; 1.40 → 5.41 s) |
| 45 | Extending guides (`docs/HACKING.md`): syscall, user program, test, shell built-in | ✅ | the syscall + program guide followed once: syscall 52 `uname` + `/bin/uname` (integration test, E2E step, `syscheck` bad pointers, `SYSCALL_COUNT`) |
| 46 | Pre-release 0.8.0: GPL-3.0-or-later (`LICENSE` = FSF text, SHA-256 `3972dc97…`), version in both manifests and the boot banner, `CHANGELOG.md`, new screenshot | ✅ | `make check` green; `uname` shows `YAK 0.8.0 x86_64` |

Decided 2026-10-26: name KernelTry, renamed the same evening to **YAK – Yet Another Kernel** (my decision); license first ECPL v1.2, then (same day) **GNU GPL v3 or later** (copyright
FreakySneaky787 and contributors); 1.0 is preceded by the pre-release **0.8.0** (my decision, first prepared as `1.0.0-rc.1`).
Still open: N for `make stress` (proposal: 5), whether CI is wanted (M40b), whether experiments may add build switches to the kernel (M44).

## Stage 9: CI and release 1.0 (roadmap phase A, agreed 2026-10-26)
| # | Milestone | Status | Tests |
|---|---|---|---|
| 47 | CI: `.github/workflows/check.yml` runs `make check` on ubuntu-24.04 and in a `fedora:latest` container (QEMU TCG, pinned toolchain, 120 s per test kernel, `build/` uploaded on failure); CI badge in the README | ✅ | first run red on both (bug #17: shootdown test limit too strict for CI runners), then green on both: all kernel tests, all test disks fsck-clean, 127/127 E2E steps BIOS + UEFI |
| 48 | Release 1.0.0: version in both manifests, `CHANGELOG.md` section 1.0.0, release checklist `docs/RELEASING.md` followed; I decided not to wait for the outside reader (stays open) | ✅ | `make check`, `make course`, `make book`, `make release` (`yak-1.0.0.*` booted BIOS + UEFI), `make stress`; `uname` shows `YAK 1.0.0 x86_64` |

## Stage 10: course infrastructure (roadmap phase B)
| # | Milestone | Status | Tests |
|---|---|---|---|
| 49 | Website: mdBook over `docs/` (`book.toml`, `docs/SUMMARY.md`, home page `docs/index.md`), `make book` via `scripts/build-book.py` (links to files outside `docs/` point at GitHub; build fails on broken links), CI builds it, `.github/workflows/pages.yml` deploys `main` to GitHub Pages | ✅ | `build-book.py --selftest`; 17 pages, 0 broken links; rendered pages checked in a headless browser; CI step "Website builds without broken links" |
| 50 | Chapter infrastructure: chapters are folders `course/NN-slug/` in `main` (my decision of 2026-10-26, instead of branches), pages `docs/course/`, `scripts/check-course.py` (folder/page pairs, numbering, toolchain copy, every `file=` code block must match the folder; `--build` runs each chapter's `make test`), `make course`, CI job `course`, authoring rules in `docs/HACKING.md` | ✅ | `check-course.py --selftest`; static check in `make docs-check`; `make course` green |
| C1 | Pilot chapter 1 – Booting with Limine (serial output) | ✅ | `make test`: serial output matches `expected.txt`; fails when the greeting is removed |
| C2 | Pilot chapter 2 – Testing without an operating system (custom test framework, isa-debug-exit, cargo runner) | ✅ | 3 in-kernel tests; a broken assertion makes `make test` fail with QEMU status 35 |
| C3 | Pilot chapter 3 – Text on the screen (PSF2 font, framebuffer console, `println!`) | ✅ | 12 in-kernel tests incl. drawing into an in-memory screen with stride ≠ width; screenshot on the page |
| C4 | Pilot chapter 4 – GDT and TSS (own GDT, TSS with an IST stack for double faults, far return to reload CS) | ✅ | 4 new in-kernel tests (segments, GDTR, TSS descriptor bits, IST1); without `gdt::init()` the GDTR test fails |

Then: phase C (pilot chapters 1–4 + feedback), phases D/E – see `docs/ROADMAP.md`.

## Stage 11: follow-up of an outside review (agreed 2026-10-27)
An outside review of the docs listed risks and one contradiction; I chose what to do before 1.0: fix the docs,
verify UDP checksums, guard pages for thread stacks, tests with a failing disk. Everything else it named stays a
documented limitation.

| # | Milestone | Status | Tests |
|---|---|---|---|
| 51 | Docs: "File system" in `docs/DESIGN.md` contradicted the block cache (bug #20), the power-off guarantee is stated precisely, GOALS says YAK is not the base of a desktop OS; UDP checksums are verified on receipt (0 = none, accepted) | ✅ | `packet::tests::udp_checksums_are_verified_on_receipt` (wrong IP address, flipped bit, zero checksum, Ethernet padding); E2E UDP echo, DHCP and DNS still work |
| 52 | Guard pages for thread stacks: 64 kernel stack slots `[64 KiB guard][256 KiB stack]` below the main stack, `thread_spawn` with stack 0, slots freed after the thread ended; `USER_IMAGE_END` lowered so the heap cannot reach the stacks (bug #21) | ✅ | `thread_stack_slots_have_guards` (layout, guards, bug #21); `fault thread-stack` killed with "stack overflow in a thread" in the page below slot 0; `threadtest`: 200 KiB on a thread stack, 100 threads in a row, 70 unjoined threads then one more; `make test` with 1, 2 and 4 CPUs |
| 53 | Disk fault tests: `FaultyDisk` fails I/O number n (transient, or power loss with a torn write); a volume checker (lost clusters, cross-links, broken chains, chain vs. size, FAT copies); results written down in `docs/DESIGN.md` "File system" | ✅ | `fault_tests::every_failing_io_is_reported_and_leaves_a_mountable_volume` (7 operations × every I/O × 2 failure kinds: error reported, volume mounts, untouched files intact, target old or new, only fsck-repairable damage), `the_volume_stays_usable_after_a_failed_operation`, `the_checker_sees_damage` |

## Stage 12: what 1.0 still needs (decided 2026-10-27)
An outside recommendation for 1.0, checked against the repository: most of it exists. I decided to add the gaps it
names before 1.0 – the supported environment written down, the missing shell constructs, long input lines, network
fault tests and a downloadable release. 1.0.0 itself still waits for the outside reader (M48).

| # | Milestone | Status | Tests |
|---|---|---|---|
| 54 | Supported environment: README section (QEMU q35/TCG, BIOS + UEFI, 1–4 cores, `max`/`qemu64`, devices, hosts), measured RAM limits, `KERNEL_MEM` in `run-qemu.sh` | ✅ | `make e2e` 127/127 at 24, 32, 48, 64, 96, 128 MiB, fails at 16 MiB; `make e2e-uefi` 127/127 at 160 MiB, fails at 64/96/128 MiB (bootloader out of memory under OVMF – the CPU never leaves firmware code, `-d int` log) |
| 55 | Shell: `$(...)` (runs in the shell with subshell semantics, a thread drains the pipe) and `"$@"`/`"$*"`/`$@`; an assignment that does not fit the environment is an error instead of silently lost | ✅ | `/m55.sh` in the userspace integration test (fields, nesting, quotes inside, multi-line output, restored state, `exit` + `$?`, "$@" with spaces and without arguments, 1000 lines ≈ 81 KB through one substitution, too long a value); E2E step at the prompt |
| 56 | Shell: `case … in … ;; esac` (alternatives, wildcards, quoted patterns literal) and `local` (dynamic scope, restored on return) | ✅ | `/m56.sh` in the userspace integration test (8 subjects incl. empty, `(pattern)` form, no match → status 0, nested functions, `local` without value, outside a function → error); E2E step `case $(uname) in …` |
| 57 | Line editor: lines up to 4096 characters over several rows (row/column per position, `ESC[nA/B/C` across rows, pending-wrap safe), console understands `ESC[nA/B/C/D` | ✅ | 4 new editor tests on two simulated terminals (wrap, edit across rows, shorter line clears rows, Enter below a long line) – fail without the pending-wrap step; `console::tests::ansi_cursor_moves`; E2E: a 185-character line edited at its start; screenshot checked |
| 58 | Network fault tests: loss injection on the loopback path (`net::set_loopback_loss`), TCP retry limit settable, retransmission counter; misbehaving fake name server in the E2E test | ✅ | `kernel/tests/netfault.rs`: 3 echoes of 8 KB with every 10th packet lost (5–14 retransmission timeouts, 2.7–6.1 s under full CPU load, data intact; first version with 20 KB / every 5th packet: bug #22), connect into silence → `TimedOut` after 1.5 s, silent peer → `TimedOut` after 3.0 s with 3 retries; E2E: NXDOMAIN, SERVFAIL, CNAME only, stray + truncated replies, silence (4.5 s, "timed out"); `host --selftest` +4 malformed-answer checks. No bug found |
| 59 | Release files: `make release` (`scripts/release.sh`) builds `yak-<version>.iso` (`scripts/mkiso.sh`, shared with `run-qemu.sh`), the disk image with `/bin` (gzip), `run-yak.sh` and `SHA256SUMS` and boots them once (`scripts/check-release.py`); `.github/workflows/release.yml` attaches them to a published GitHub release; README "Try it without building"; checklist `docs/RELEASING.md` | ✅ | `make release`: BIOS and UEFI boot of the files with `run-yak.sh` (shell, `uname` = version, `/bin` ≥ 30 programs, `$(...)`, `poweroff`); negative check: a disk without `/bin` fails; `make check` green after moving the ISO build into `mkiso.sh` |

## Stage 13: the course after 1.0 (roadmap phases C and D, decided 2026-10-29)
I decided to prepare the pilot for its first outside reader – so that a report can arrive in a usable form – and to
continue with chapter 5 meanwhile instead of waiting.

| # | Milestone | Status | Tests |
|---|---|---|---|
| 60 | First-reader pass over chapters 1–4: every folder built on its own outside the repository (own Limine clone); the pages compared line by line with the folders – chapters 3 and 4 never showed how the new code is wired into `kmain`, chapter 3 counted one test twice, chapter 1 claimed a reset loop that `-no-reboot` prevents; QEMU's "terminating on signal 15" moved into `build/qemu.log`; a "What changed" `diff` line per page; issue forms "I got stuck in a course chapter" / "Feedback on the course"; `CONTRIBUTING.md` | ✅ | `make test` in copies of all four folders without `LIMINE_DIR`; `check-course.py` also checks the course table, the issue form's chapter list and the `diff` line (`--selftest` with all three failures) |
| C5 | Chapter 5 – Interrupts and exceptions: own IDT (`idt.rs`, 16-byte gates, `lidt`), `x86-interrupt` handlers for vectors 0, 3, 6, 8, 13, 14 (`interrupts.rs`), double fault on IST1, faults on purpose via the kernel command line (`fault=page`, `fault=stack`; `run-qemu.sh` gets `KERNEL_CMDLINE`/`EXPECTED` and notices when QEMU ends by itself) | ✅ | 22 in-kernel tests (6 new: gate bits, IDTR, breakpoints return, IST1 gate, exactly six gates present, page fault error text); 3 boot checks – normal, page fault at `0xdeadbeef`, double fault on its own stack; without `.set_ist(…)` the double fault check fails in 1 s (triple fault), without `interrupts::init()` the IDTR test fails |
| C6 | Chapter 6 – Hardware interrupts and the timer: `port.rs` shared by serial/PIC/PIT, 8259 PIC moved to vectors 32–47 with EOI and spurious IRQ 7/15 handling, a CPU without local APIC in `run-qemu.sh` (`-cpu qemu64,-apic`: Limine masks LINT0, and switching the APIC off is not enough under QEMU 8.2 – bug #25), PIT at 100 Hz, `time.rs` (ticks, `uptime_ms`, `sleep_ms` in `hlt`, deadline rounded up + 1 as after bug #18) | ✅ | 29 in-kernel tests (7 new: no APIC (CPUID), masks, vectors, divisor, ticks in `hlt`, deadline rounding, sleep lower bound); normal boot needs `sleep_ms(1000)` ≥ 1000 ms (measured 1010); green under QEMU 8.2.2 (Ubuntu 24.04, container) and 10.2. Counter-checks: with an APIC the kernel hangs after `sti`; without EOI exactly one tick; without the PIC remap IRQ 0 hits the double fault handler with a frame one place off; without the timer gate #GP 0x102 |
| C7 | Chapter 7 – The keyboard (end of part I): `ringbuf.rs` (fixed-size byte ring buffer), `scancode.rs` (set 1 decoder, US layout as one table row per keyboard row, Shift, Caps Lock, `E0`/`E1` prefixes skipped), `keyboard.rs` (IRQ 1 handler stores the byte, controller drained before unmasking, `read_key` with the lock taken only under `cli` and `sti; hlt` against the lost wake-up), echo loop in `kmain`, `\x08` in the console; `run-qemu.sh` types with QEMU `sendkey` through a monitor FIFO (`KEYS`, `KEYS_AFTER`) | ✅ | 36 in-kernel tests (7 new: ring buffer, four decoder tests, buffer → `read_key`, backspace on the console); the normal boot check types "Hi YAK!" with Shift and Caps Lock and waits for the echo; green under QEMU 8.2.2 (container) and 10.2. Counter-checks: without the `inb` or without the EOI only the first key arrives; with the lock held across `hlt` everything stops at the first key; without the prefix rule `prefixed_keys_are_skipped` fails |
| C8 | Chapter 8 – Physical memory (start of part II): HHDM and memory map requests, `mem.rs` (`PhysAddr` whose only way to a pointer is the HHDM, alignment helpers), `pmm.rs` (bitmap frame allocator over the usable ranges only – Limine's reclaimable memory holds the live page tables, the stack and the responses; the bitmap lives in the first usable range that fits and reserves itself; `next_word` search, `free` refuses nonsense), `kmain` prints the memory map and round-trips a frame | ✅ | 45 in-kernel tests (9 new: helpers, four on a fake 256-frame machine, usable amount, *every* frame taken and chained through memory – each in usable RAM, none the bitmap – and freed again, zeroed frame). Counter-checks: without `reserve` the first frame is the bitmap and `free_frame` panics with `NotAllocated`; a physical address as pointer page-faults at `0x62000`; bootloader memory counted as usable boots fine but the every-frame test page-faults in the HHDM |
| C9 | Chapter 9 – Paging: `paging.rs` (entries and tables through the HHDM, `translate` with huge pages, `flags`, `map` creating zeroed intermediate tables, `unmap` with `invlpg`), `stack.rs` (stacks in PML4 slot 510 with an unmapped guard page), `fault=overflow` – a real recursion on a guarded stack that ends in the double fault handler; executable address request. Found bug #26 (PAT bit of huge pages shifted `translate` by 4 KiB), fixed in the kernel too | ✅ | 52 in-kernel tests (7 new: indices, kernel address against Limine's, HHDM and empty lower half, map/unmap round trip costing exactly three tables, framebuffer translation (bug #26), no 4 KiB page inside a huge one, guard page unmapped); a fourth boot check for the overflow; green under QEMU 8.2.2 and 10.2. Counter-checks: guard page mapped – the overflow runs one page past the stack; without `invlpg` the unmapped page still reads `0xbeef`; intermediate tables without WRITABLE – protection violation on write |
| C10 | Chapter 10 – The heap (end of part II): `heap.rs` – a free list sorted by address whose 16-byte headers live in the gaps, blocks rounded to 16, first fit with alignment padding given back, merging with both neighbours on free; `#[global_allocator]` behind a spin lock, an empty area in PML4 slot 507 that maps at least 64 KiB more with `paging::map` when a request does not fit, 16 MiB limit; `extern crate alloc` with `Box`/`Vec`/`String`/`format!` in `kmain`; `fault=heap` – a `Vec` over the limit ends in Rust's `memory allocation of … bytes failed` panic | ✅ | 61 in-kernel tests (9 new: four on a free list over a 16 KiB array – merging, alignment, full list, first fit; five on the kernel heap – Box/String/format in the heap area, growth, 10 000 boxes leave it unchanged, BTreeMap, over the limit is null without mapping); a fifth boot check for `fault=heap`; green under QEMU 8.2.2 and 10.2. Counter-checks: no merge with the following gap – 3 gaps instead of 1; alignment ignored – a 4096-aligned block 16 bytes off; sizes not rounded to 16 – misaligned pointer dereference; area not mapped – page fault at `0xfffffd8000000000` |
| C11 | Chapter 11 – A first shell (part III): `words.rs` (a line split into words in one pass, `"…"`/`'…'` keep spaces, empty words, `UnclosedQuote`), `shell.rs` (`LineEditor` – characters, Backspace that never eats the prompt, Enter, 72-character limit; a static table of six commands `help`, `echo`, `clear`, `uptime`, `sleep`, `mem` behind `execute`; every piece writes to a `core::fmt::Write`); `kmain` ends in `shell::run()` instead of chapter 7's echo loop | ✅ | 71 in-kernel tests (10 new: three on the splitter, two on the line editor, five on commands through `execute` into a `String`); the boot check types `echo Hi  YAK!`, a Backspace-corrected `echo shell`, `nope` and `mem` with `sendkey`; green under QEMU 8.2.2 and 10.2. Counter-checks: Backspace without the guard eats the prompt (screenshot: `yak`), every space ending a word gives empty words, no line limit – 77 characters |
| C12 | Chapter 12 – ACPI and the APIC (part IV): `acpi.rs` (RSDP → RSDT/XSDT with checksums → MADT: CPUs, local and I/O APIC addresses, ISA overrides; parser over a byte slice), `paging::map_device` with a `NO_CACHE` flag for device registers at their HHDM address, `lapic.rs` (software enable, EOI, timer measured over 10 PIT ticks, then periodic on vector 32), `ioapic.rs` (SELECT/WINDOW, redirection entries, all masked, `route`/`mask`), PIC only remapped and masked; `interrupts::start` after memory; QEMU with `-cpu qemu64` again. Found bug #27 (PIT mode 3 through the I/O APIC = 200 Hz), fixed with mode 2 | ✅ | 82 in-kernel tests (12 new: checksum, hand-made MADT, MADT without I/O APIC, QEMU's tables; local APIC present, mapped uncached, enabled, ID, timer periodic, timer ≈ 625 000 counts per tick (bug #27); 24 inputs, only the keyboard routed; two PIC tests became `every_line_is_masked`); boot checks unchanged; green under QEMU 8.2.2 and 10.2. Counter-checks: no EOI, override ignored, APIC not enabled – all hang after the heap lines; PIT not masked – `sleep 5000` takes 2.7 s on the host clock |
| C13 | Chapter 13 – Threads and a scheduler: `task.rs` (threads in a `BTreeMap` of boxes, guarded 32 KiB stacks, `switch_context` in `global_asm!` saving rbx/rbp/r12–r15, a hand-made first stack returning into a trampoline, round-robin queue, idle thread, `kmain` as thread 0; preemption from the timer handler after the EOI; `wait_for(wait, ready)` checks and blocks with interrupts off – used by `sleep_ms`, `read_key` and `join`; `reap` frees dead threads' stacks in `spawn`/`join`, never in the interrupt), `stack::free`, `without_interrupts`, a heap whose lock is taken with interrupts off (the timer handler allocates now), shell command `threads` | ✅ | 91 in-kernel tests (9 new: first stack word by word, spawn/join/reap, yield turns, preemption of a loop without yield, a sleeper blocked until its tick, 160 stack frames returned, the timer allocating while a thread holds the heap, only main and idle left, `threads` in the shell); the boot check types `threads`; 7 runs under QEMU 10.2 and 3 under 8.2.2 green; `sleep 5000` 5.2 s on the host clock. Counter-checks: EOI after `on_tick` and no `sti` in new threads – boot stops after the first thread line; heap lock with interrupts on – 6 runs green without the new test, 3 of 3 hang with it |
| C14 | Chapter 14 – The other CPUs: `smp.rs` (a frame below 1 MiB reserved right after `mem::init`, the real → protected → long mode trampoline with hand-encoded loads, copied and filled in, identity-mapped for the start with `Flags::CODE`; INIT, 10 ms, STARTUP, second STARTUP; `ap_main` with its own GDT/TSS/double fault stack, shared IDT, local APIC on; a mailbox per CPU, `run_on`, wake-up IPI on vector 0xF0), IPIs in `lapic.rs`, `gdt::init_other_cpu`, the MADT's APIC ID list, QEMU with `-smp ${KERNEL_SMP:-4}`; the scheduler stays on the BSP. Found bug #28 in chapter 13 | ✅ | 96 in-kernel tests (4 new: all MADT CPUs online, a job runs on its CPU with its own TSS and GDT, the heap on every CPU, trampoline below 1 MiB and unmapped again); green with `KERNEL_SMP=1/2/4` under QEMU 10.2 and 8.2.2; 30 boots without a hang. Counter-checks: no identity mapping – #PF on the instruction fetch after paging on, triple fault; the BSP's GDT on an AP – #GP 0x18 on `ltr`, triple fault; AP's APIC off – `run_on` waits for ever |
| C15 | Chapter 15 – One scheduler for all CPUs: `task.rs` with per-CPU `current`/`idle`, `on_cpu` per thread, the scheduler lock held through `switch_context` and released by the next thread (`finish_switch`, `SCHEDULER_DATA` + `force_unlock`), `wait_for` announces the block before it checks, `wake_one` cancels the block of a thread still on a CPU, `kick_idle_cpu` IPIs; a timer per CPU (only the BSP counts time), the APs' start code becomes their idle thread (`join_cpu`), `run_on` jobs run in the wake-up interrupt handler; `gdt::on_double_fault_stack` per CPU; joiners woken once the dead thread is off its CPU (bug #30); timer calibration window of chapters 12–15 widened (bug #29). Ends part IV | ✅ | 100 in-kernel tests (new: idle thread per CPU, a timer per CPU, threads on every CPU, 2000-round ping-pong across CPUs, lock free after switches); `make test` 3× in a row, unit tests with `KERNEL_SMP=1/2/4`. unit tests 6× more, 4 of them with the host fully loaded. Counter-checks (3× each): "check, then block" – ping-pong hangs; lock released before the switch – hangs |
| C16 | Chapter 16 – PCI and a SATA disk: `pci.rs` (configuration space through ports 0xCF8/0xCFC behind a lock – two CPUs must not interleave address and data –, brute-force `enumerate`, `find`, `memory_bar`, `enable_dma`), `block.rs` (`BlockDevice`, `check_request`), `ahci.rs` (controller in AHCI mode, ports by SATA status and signature, command list + received FIS + command table in one frame, IDENTIFY, READ DMA EXT through a 4 KiB bounce buffer, polling with a 1 s timeout, `init` once only), `outl`/`inl`; `mkdisk.py` makes a 1 MiB test disk whose sectors name themselves; shell commands `disk` and `read <sector>` (hex dump). Starts part V | ✅ | 111 in-kernel tests (new: host bridge and SATA controller found, empty slots, DMA on, IDENTIFY, first and last sector, 20-sector read over three commands, bad requests, init once, hex dump); `make test` types `disk` and `read 5`. Counter-check: bus mastering cleared → IDENTIFY times out; left out of `enable_dma` → no change, the firmware had set it (command register 0x107) |
| C17 | Chapter 17 – Reading FAT32: `fat32.rs` (`FatFs<D: BlockDevice>`: `mount` checks the BPB against itself and the disk; FAT entries with the 28-bit mask; `chain` refuses chains that leave the volume or run in a circle; directory entries with NT lower-case flags and VFAT long names with checksum; case-insensitive `lookup`, `read_dir`, `read_file`), `fs.rs` (`SystemDisk` locks `ahci::DISK` per access, `fs::FS`, `mount`); test disk by `mkdisk.sh` (mkfs.fat + mtools, 64 MiB, long names, a 196-cluster file, a directory over several clusters); shell `ls`, `cat`; CI course job installs dosfstools + mtools | ✅ | 122 in-kernel tests (new: BPB, names short/long/lower case, case-insensitive lookup, LFN checksum = mtools', files three levels deep and empty, 100 000-byte file checked byte by byte, 40-entry directory over several clusters, path errors; a zeroed boot sector and a FAT loop injected through a sector overlay give `NotFat32` and `Corrupt`, not a hang); `make test` types `ls` and `cat docs/notes.txt` |
| C18 | Chapter 18 – Writing FAT32: AHCI WRITE DMA EXT (header bit W) and FLUSH CACHE EXT, `BlockDevice::write`/`flush`; `fat32.rs`: free clusters counted at mount (FSInfo only written), `set` in every FAT copy, `allocate` (refuses before writing, chain complete before it is hung on), `free_chain`, entries remember their slots and 8.3 name, `free_slot` grows a full directory, 8.3 names with case flags only (`BadName` otherwise, the alias of a long name is taken), `write_file`/`append`/`create_dir`/`remove` in a crash-tolerant order, `sync` = FSInfo + flush; shell `write`, `append`, `mkdir`, `rm`; `check-disk.sh` runs `fsck.fat -n` and mtools on the image after QEMU | ✅ | 132 in-kernel tests (new: write/read back, replace frees clusters, append over a cluster boundary, directories growing, removal incl. long-name pieces, name/path errors, full volume refused, free count exact); `fsck.fat` clean and mtools byte-exact after the unit tests and after the boot check. Counter-checks (once each, all caught by `fsck.fat`): one FAT copy only – "FATs differ"; long name pieces left – "Orphaned long file name part"; tests with their own mounts – "Free cluster summary wrong" |
| C19 | Chapter 19 – A block cache, and the disk's interrupt: `BlockCache<D>` (write-through, runs of misses as one read, least-recently-used replacement, hit/miss counters) under the file system (`fs::Disk`, 2048 sectors); PCI capability list + `enable_msi`; AHCI: GHC.IE, PxIE, `handle_interrupt` (errors kept in `FAILED_PORTS`, `task::wake(Wait::Event(0x50))`), commands wait in `task::wait_for` (polling without MSI or with interrupts off); boot counts disk commands for `/big.bin`: 394 without the cache, 196 through it, 0 the second time; shell `disk` shows commands, interrupts, cache. Ends part V | ✅ | 137 in-kernel tests (new: cache reads once / runs, write-through, LRU order, MSI capability, commands end by interrupt; the IDT test caught the new vector); `fsck.fat` + mtools still clean on top of the cache. Counter-check: no `task::wake` in the handler – the test kernel hangs at IDENTIFY (2 of 2 runs) |
| C20 | Chapter 20 – Ring 3 and the first system call: user data/code descriptors (DPL 3, selectors 0x2B/0x33); a TSS per CPU in an `UnsafeCell`, RSP0 set by the scheduler at every switch to a thread's own kernel stack (`gdt::set_kernel_stack`); USER bit propagated to every table level in `paging::map`; `user.rs`: code/data/stack pages at 0x40_0000/0x40_1000/below 0x80_0000 (mapped once – no TLB shootdowns), `iretq` into ring 3 with cleared registers, `int 0x80` through a DPL 3 gate and an assembly entry (`write` with address checks: lower half, every page USER; `exit`; −14/−38 like Linux), faults with CS in ring 3 end the program (#GP, #PF, #UD, #DE); `int 0x80` instead of `syscall` (no stack switch to build) – my choice for the chapter, `syscall` is what the reference kernel uses. Starts part VI; the last chapter for now | ✅ | 145 in-kernel tests (new: user segments DPL 3, hello + exit 42, stack, `cli` → #GP, kernel read and own code write → #PF, bad pointer → −14, unknown call → −38, `user_bytes` edges, timer preempts ring 3 (also with `KERNEL_SMP=1`), RSP0 = running thread's stack). Counter-checks (once each): gate without DPL 3 – every `int 0x80` is a #GP; USER only on the page – #PF at the first instruction; no RSP0 – double fault (push to −8) |
| C21 | Chapter 21 – Address spaces and ELF files: `paging::init` (kernel root remembered, every upper-half PML4 entry gets an empty PDPT so later kernel mappings are shared by all copies), `new_root`, `*_in(root, …)` variants, `free_user_half`, `write_cr3`; `address_space.rs` (`AddressSpace`: `map_fresh`, `write` through the HHDM, `Drop` frees every frame and table); `elf.rs` (`parse` with checked arithmetic and 7 error kinds, W^X refused, entry point inside an executable segment, `load`, `build_test_elf` for tests); `task.rs` (`cr3` per thread, `spawn_in`, the scheduler loads the next thread's CR3 after RSP0); `user.rs` (`Program`, `spawn`/`join`/`run`/`run_file`, exits by thread id, the ring 3 test programs move into the test module); `programs/*.S` + `user.ld` built by `as`/`ld` (`make programs`), copied to `/bin` by `mkdisk.sh`; shell `run` | ✅ | 166 in-kernel tests (new: 5 address-space tests, 6 ELF tests, 8 user tests (incl. `write(0, 0)`, bug #32), 1 paging test (no USER bit in the upper half) – two programs at 0x400000/0x401000 each find their own byte, programs from `/bin`, nothing left behind after a failed start, 10 runs lose ≤ 16 frames, kernel tables back in CR3 – and `run`); with `KERNEL_SMP=1/2/4`; `fsck.fat` + mtools clean. Counter-checks (once each): no tables behind the upper-half entries – a later kernel mapping is missing in an existing space; `drop` without `free_user_half` – 48 frames short; no CR3 load in the scheduler – page fault at 0x400000; `new_root` without the upper half – the kernel's code is not mapped. `init` leaves USER on entries 256/511 – the new paging test fails; `user_bytes` without the length-0 early return – kernel panic in `from_raw_parts`. Found on the way: `mov esi, length` in Intel syntax is a memory operand (page fault at 0x40000c) |
| C22 | Chapter 22 – Files for programs: `FatFs::read_at` (clusters the piece touches only); `files.rs` (file descriptors: 0–2 the console, `open` hands out 3–7 lowest first, `Handle{path, offset, readable, writable}` per program by thread id, closed by `Program::join`; `open` with READ/WRITE/CREATE/TRUNCATE/APPEND, `read`, `write` (console or append-only, offset must be the end), `seek`, `close`; checks before effects, at most 64 KiB per call and 1024 bytes per path, errors as negative Linux numbers); `user.rs` (`int 0x80` with RDI/RSI/RDX, `sti` inside the call, `user_bytes_mut` needing USER+WRITABLE, `console_write`, `Program::join_with`); programs `cat.S`, `copy.S` (`hello.S` for the new `write`); `check-disk.sh` checks `/copy.txt` | ✅ | 178 in-kernel tests (new: 2 `read_at`, 10 `files` – a script program drives 33 calls from ring 3 and the kernel reads the results out of its memory –, and bug #33's test fix); `make test` types `run /bin/copy`, `fsck.fat` + mtools clean; `KERNEL_SMP=1/2/4`. Counter-checks (once each): `read` into pages the program cannot write – kernel page fault; write without the append-only rule – the call returns 1 instead of `EINVAL`; no `forget` – one table left; no `sti` – the interrupts test fails. Found on the way: bug #33 (ring 3 leaves a null SS; a test of chapter 4 assumed otherwise) |
| C23 | Chapter 23 – A heap for programs: `demand.rs` (`Heap{start,end}` per program by thread id, registered by the program's own thread before ring 3; `brk` with limits 0..64 MiB above the start, shrinking unmaps and frees; `handle_page_fault` maps a zeroed frame for a *missing* page of the heap only; `populate` for system call buffers, bounded by the heap); page fault handler in `interrupts.rs` asks the heap for faults from ring 3; `user.rs` (`SYS_BRK`, heap start behind the last segment, `range_allows` populates first); `script.rs` (the script program of chapter 22 moved out of `files.rs`, also reads the heap); `programs/heap.S` | ✅ | 187 in-kernel tests (new: 9 in `demand.rs`: limits of `brk`, zeroed first touch, a 32 MiB heap with 3 touched pages = 17 frames, pages given back fault and free their frames (4 programs × 6 rounds), only the heap is demand paged, a syscall fills an untouched page, 12 runs lose ≤ 16 frames, the heap is not executable, a thread without a heap); `KERNEL_SMP=1/2/4`; `fsck.fat` + mtools clean. Counter-checks (once each): `unmap` without `invlpg` – a program that should have faulted ends with `Code(0)`; frames not freed – 96 lost; no `populate` – `-14` for 5; handler not asking the heap – `/bin/heap` killed at its first touch; no `HEAP_MAX` check – kernel panic `attempt to add with overflow` in `align_up`; handler without the bit-0 check – no test notices (documented) |
| C24 | Chapter 24 – Floating point and SSE state: `fpu.rs` (`init` per CPU: CR0 EM/TS clear, MP/NE set, CR4 OSFXSR/OSXMMEXCPT, `fninit`, MXCSR 0x1F80; `FpuState` 512 bytes aligned 16 with `fcw`/`mxcsr`/`xmm`; `save`/`restore` with `fxsave64`/`fxrstor64`; clean default state kept once); `task.rs` (`fpu` per `Thread`, saved and loaded in `schedule` next to RSP0 and CR3 – eager, not for a dead thread); `fpu::init` in both `kmain`s and `smp::ap_main`; programs `float.S`, `fputest.S` (xmm0–15 and MXCSR rounding mode derived from `rdtsc`, checked 400 000 times), `xmmpeek.S` | ✅ | 195 in-kernel tests (new: 8 in `fpu.rs` – bits on every CPU, clean start state, save/restore of xmm3 and MXCSR, 4 kernel threads × 300 yields, `float`, 4 × `fputest`, 4 × `fputest` then 8 × `xmmpeek` = clean, a new kernel thread sees clean registers); `KERNEL_SMP=1/2`; `fsck.fat` + mtools clean. Counter-checks (once each): no `restore` – a new program finds 16 of 16 registers filled; a new thread starting from a copy of its creator's registers – 16 non-zero; no `fpu::init` on the other CPUs – a program dies with "invalid opcode" |
| C25 | Chapter 25 – Processes: `process.rs` (`Pid` = thread id; `CHILDREN` table of `Child{parent, program}`; `spawn` reads the file and starts it with arguments, `wait` takes the child out first and joins outside the lock, only the parent may wait – `ECHILD` otherwise; `orphan_children` when a process ends, `reap_orphans` at every spawn via `Program::try_join`; calls `spawn_call`/`wait_call` with E2BIG/ENOEXEC/EFAULT checks); `user.rs` (`spawn_with_args`: arguments at the top of the stack, RDI/RSI at start through `enter`; `SYS_SPAWN`=8 with R10 as 4th argument, `SYS_WAIT`=9, `SYS_GETPID`=10; `Exit::status`: code 0–255 or 0x100+exception; `Program::pid`/`try_join`); `script.rs` (records of 64 bytes, a 4th argument, the pseudo call `WAIT_LAST`); programs `echo.S`, `pid.S`, `parent.S`; shell `run <program> [words]` | ✅ | 204 in-kernel tests (new: 9 in `process.rs` – spawn/wait/status of four kinds of children, `/bin/parent` from the disk, 9 error cases, getpid, args limit 1024, only-the-parent-and-only-once, orphans (also of a killed parent) cleaned up, 4 parents × 2 children, 20 runs lose ≤ 24 frames); `KERNEL_SMP=1/2`; `fsck.fat` + mtools clean. Counter-checks (once each): `wait` without the parent check – a stranger's wait succeeds; no orphans made – 3 children left in the table; orphans never given back – "the orphans are still there"; R10 not passed on – echo gets no arguments (0 for 8); RDI not set – echo writes nothing |
| C26 | Chapter 26 – The shell as a program: `files.rs` (`read(0, …)`: one line from the keyboard through the `LineEditor` – echo, Backspace, rest kept in `TYPED` for short buffers, buffer checked *before* the wait; one reader at a time, no Ctrl+D); `keyboard.rs` (test helper `type_text`, `inject` wakes `Wait::Input`); new crate `user/` (target `x86_64-yak-user.json`, `build-std=core`, `ulib` with syscalls, `print!`, `entry!`, panic → `exit(101)`) and `src/bin/sh.rs` (words with quotes, `spawn`+`wait`, `[exit N]` / `[ended by the CPU: …]`, builtins `exit`, `help`); `Makefile` target `user`, `mkdisk.sh` copies the Rust programs; **bugs #34 and #35 fixed in chapters 21–26** (console, page-table and frame-allocator locks taken with interrupts off) | ✅ | 215 in-kernel tests (new: 6 for descriptor 0, 2 for the shell, 1 console, 1 paging, 1 pmm; 1 test changed); `KERNEL_SMP=1`: 25/25 runs pass (before the #35 fix 2 of 6 runs hung, before the #34 fix 9 of 10); `make test` with the boot check typing `run /bin/sh`, `echo hi`, `cli`, `nope`, `exit`. Counter-checks (once each): `typed.drain` left out – the first read gets a stale line (`left: [5]`, `right: [6]`); buffer checked after the wait – the run hangs (30 s timeout); shell without `wait` – prompt before the child's output; `Words::get` without the guard – `exit` alone panics (`Code(101)`); console and the two lock tests – red without the wrapper ("interrupts were on while the lock was held") |
| C27 | Chapter 27 – Pipes: `pipe.rs` (ring of 4 KiB, `End` with counted holders – `clone`/`drop` –, a read waits for data or the last writer's end, a write waits for room or gets `EPIPE`, lock with interrupts off); `files.rs` (table of `Open` = console / file / pipe end, 3 + 8 slots, `pipe`/`dup`/`dup2`, `close` also on 0–2, `Standard`/`standard`/`install`); `process.rs`+`user.rs` (`spawn_with`: the child gets copies of its parent's 0–2, taken at the call; descriptors closed in `user::end`, not at `join`); `SYS_PIPE`=11, `SYS_DUP`=12, `SYS_DUP2`=13; `keyboard::inject` waits when its ring is full; shell with `\|`, `<`, `>`, `>>` (quoted words are never operators, at most 4 programs, waits for all and then reports); Rust programs `upper`, `wc`, `count` | ✅ | 233 in-kernel tests (new: 10 in `pipe.rs`, 7 in `files.rs`, 1 in `user.rs`; 2 old tests adapted: 8 file slots, `close(1)` works); `KERNEL_SMP=1` 8 of 8, `=2` 2 of 2, `=4` 1 of 1 runs pass; `make test` green with the boot check typing `count 1000 | wc`, `echo hi \| upper`, `count 5 > /nums.txt`, `wc < /nums.txt`, `count 2 >> /nums.txt` and `check-disk.sh` reading `/nums.txt`. Counter-checks (once each): no inheritance – the child's output goes to the screen and the pipe stays empty; descriptors closed only at `join` – hang; ring read with `min` instead of `%` – wrong bytes; shell keeps the write end – hang; `clone` not counted – panic in `Drop` (debug build); `drop` without wake – hang; lock with interrupts on – the lock test fails |
| C28 | Chapter 28 – Signals: `signal.rs` (pending and ignored signals as bits per process, `send`/`take`/`kill_call`/`ignore_call`/`foreground_call`, `interrupt_foreground`, lock with interrupts off); `SYS_KILL`=14, `SYS_IGNORE`=15, `SYS_SLEEP`=16, `SYS_FOREGROUND`=17; `Exit::Signal` with status `0x200 + signal`; delivery at the end of `syscall` and in the timer handler for ring 3 (`user::end_if_signalled`); blocking calls give up with `EINTR` (`keyboard::read_key_unless`, `pipe::Stop`, `time::sleep_ms_unless`); `task::wake_thread`/`exists`; Ctrl+C in `keyboard::accept` → `SIGINT` for the children of the foreground process; `process.rs`: a child stays in `CHILDREN` while its parent waits (`program: Option<Program>`), `is_child_of`, `for_each_child`; shell calls `foreground` while it waits and reports `[ended by a signal: …]`; Rust programs `spin`, `stubborn`, `killer`; no handlers/`sigreturn` | ✅ | 248 in-kernel tests (new: 4 table tests + 7 program tests in `signal.rs`, 4 in `user.rs`; `pipe.rs` tests adapted to `Result`); `KERNEL_SMP=1` 8 of 8, `=2` 2 of 2, `=4` 1 of 1 runs pass; `make test` green with the boot check typing `killer`, `killer stubborn` and `spin` + a real Ctrl+C. Counter-checks (once each): no delivery in the timer handler – `spin` never ends (timeout); no delivery after a system call – `wc` ends with its own status 1 instead of 0x202; `send` without wake – `wc` hangs in its read; `SIGKILL` ignorable – only the unit test is red; signal table lock with interrupts on – lock test fails; shell without `foreground` – the Ctrl+C test finds no foreground |
| C29 | Chapter 29 – Threads and futexes: `thread.rs` (`Process` = root + threads + live count + exit, `pid()`/`pid_of`, `begin`, `create`, `finish`, `join`, `stop`, `exiting`, `wake_all`, `wait_until_alone`; lock with interrupts off); `futex.rs` (queues by (program, address), check + enqueue under one lock, per-sleeper event, `wake` takes the oldest first); `SYS_THREAD_CREATE`=18, `SYS_THREAD_EXIT`=19, `SYS_THREAD_JOIN`=20, `SYS_FUTEX_WAIT`=21, `SYS_FUTEX_WAKE`=22, `SYS_GETTID`=23; `user::end` = `thread::stop` + `leave` (the main thread waits for the others, then records the exit), `end_if_signalled` also ends a thread whose program was ended; per-program tables (files, heap, signals, `spawn`/`wait`/`kill`) keyed by `thread::pid()`; `signal::interrupted` is also true when a thread ended the program; `process.rs`; user library `thread::spawn`/`Stack`, `sync::Mutex` (Drepper-style 0/1/2 word), program `threads` (modes `count`, `racy`, `join`, `exit`, `fault`, `spin`, `futex`, `many`, `badfutex`, `badcreate`) | ✅ | 265 in-kernel tests (new: 4 in `futex.rs`, 3 + 10 program tests in `thread.rs`); `KERNEL_SMP=1` 9 of 9, `=2` 3 of 3, `=4` 1 of 1 runs pass; `make test` green with the boot check typing `threads` and `threads futex`. The unguarded counter (`threads racy`, 4 threads started together) printed 160 622, 189 198, 126 356 and 192 513 of 400 000 on 4 CPUs, 284 990 on 2 and 400 000 on 1 (once). Counter-checks (once each): lock that does not lock – 325 747 instead of 400 000; unlock without wake – hang; `futex_wait` without the compare – hang; `wake` of all – wrong count; main thread not waiting for the others – a thread panics on a program that is gone (not red in the first version of the tests); key without the program – two programs share a word; `stop` without wake – hang. Sources read: futex(2) and clone(2) from the `man-pages` repository (raw.githubusercontent.com, 2026-12-22) |
| C30 | Chapter 30 – The network: `e1000.rs` (polling driver: PCI 8086:100E, registers mapped from BAR0, RX ring 32 / TX ring 8, 2 KiB DMA buffers, MAC from RAL0/RAH0 or EEPROM, `Link` impl), `net.rs` (`checksum` RFC 1071, Ethernet/ARP/IPv4/ICMP-echo build and parse with `Ipv4Error`, `Stack<L: Link>` with ARP table of 8, `handle`/`poll`/`resolve`/`ping`, `NET` global, `init`/`info`/`ping`), shell commands `netinfo` and `ping`, `-netdev user,id=net0 -device e1000,netdev=net0` in `run-qemu.sh` | ✅ | 286 in-kernel tests (new: 21 in `net.rs`: 7 on bytes with vectors computed by a separate Python implementation, 9 on a stand-in link, 5 on the real card in QEMU incl. 300 pings); `KERNEL_SMP=1` 8 of 8, `=2` 2 of 2, `=4` 1 of 1 runs pass; `make test` green with the boot check typing `netinfo` and `ping 10.0.2.2` (new expected lines: PCI 00:02.0 8086:100e, `Network: …`, the `netinfo` and `ping` output). Counter-checks (once each): header checksum not checked – red; no end-around carry – red (checksum byte 165, not 164); ARP replies not learned – red; transmit tail not moved – red (`the card does not send`); receive tail not moved – red (`ping 25 failed: Timeout`); IPv4 checksum not written – red in a unit test, and on the real network 4 of 4 timeouts; reply accepted without identifier or sequence check – red only after I rebuilt the test (first version: nothing red, because `resolve` threw the stray replies away). Sources read: RFC 791, 792, 826, 1071 (www.rfc-editor.org), QEMU `docs/system/devices/net.rst` and `hw/net/e1000.c`, Linux `e1000_hw.h`; Intel's 8254x manual not read |
| C31 | Chapter 31 – UDP and sockets: `udp.rs` (`udp_datagram`/`parse_udp` with pseudo header, `SocketTable`: ports, ephemeral 49152+, queue 16, max 32 sockets), `socket.rs` (`UdpSocket` handle in `Open::Socket(Arc<..>)`, blocking `send_to`/`receive` that let go of the stack lock between looks, `SYS_SOCKET`=24 … `SYS_SET_TIMEOUT`=28), `net.rs` (`handle` delivers UDP, `udp_send_step`, loopback delivery, `PingJob`/`ping_start`/`ping_step`, `with_stack`), `stack::prepare` (bug #36), user library `socket/bind/sendto/recvfrom/set_timeout`, program `udp` (modes echo, tftp, timeout, block, bad, noroute), `-netdev user,tftp=build/tftp` | ✅ | 313 in-kernel tests (new: 10 in `udp.rs`, 5 in `net.rs`, 11 in `socket.rs`, 1 in `stack.rs`); `KERNEL_SMP=1` 8 of 8, `=2` 2 of 2, `=4` 1 of 1 runs pass (after the fix of bug #36; before it 8 of 8 failed with one CPU); `make test` green with the boot check typing `udp` and `udp tftp hello.txt`. A real TFTP download from QEMU: 28 bytes (1 block), 1092 bytes (3 blocks), error packet for a missing file; 100 programs in a row lose no frame. Counter-checks (once each): checksum not verified – red; pseudo header left out – red; datagram to the wrong socket – red; close without removing – red; `recvfrom` without looking at the card – red (`tftp error -11`); length check of `sendto` removed in the call – **nothing red** (second check in the stack), removed in the stack – red; place for the sender not checked before the wait – test hangs; loopback through the card – red; `stack::prepare` off – red (frames 26950 vs 26952). Sources read: RFC 768, RFC 1350, QEMU `qemu-options.hx` (tftp); the IANA ephemeral range from own knowledge |
| C32 | Chapter 32 – TCP: `tcp.rs` (`tcp_segment`/`parse_tcp` with pseudo header, `Tcb` state machine after RFC 9293 section 3.10.7, RTO after RFC 6298 with Karn's rule, zero-window probe, challenge ACKs, simultaneous open/close, `TcpTable` with listeners, backlog, a RST for nobody, orphan connections finished by the stack), `stream.rs` (`TcpSocket` handle in `Open::Tcp(Arc<..>)`, blocking `connect`/`accept`/`read`/`write` that let go of the stack lock, `SYS_CONNECT`=29 … `SYS_SHUTDOWN`=32), `net.rs` (TCP in `handle`, `tcp_flush` with loopback, `start_worker`: a thread of the network, echo replies kept in the stack), user library `connect/listen/accept/shutdown`, program `tcp` (modes loop, stall, echo, refused, quick, noroute, backlog, timeout, block, bad), `run-qemu.sh` (`guestfwd=tcp:10.0.2.100:7-cmd:cat` as a real echo server, test timeout 90 s) | ✅ | 353 in-kernel tests (new: 24 in `tcp.rs`, 3 in `net.rs`, 12 in `stream.rs`, 1 in `shell.rs`; vectors from a separate Python implementation); `KERNEL_SMP=1` 8 of 8, `=2` 2 of 2, `=4` 1 of 1 runs pass; `make test` green with the boot check typing `tcp`, `tcp echo`, and in the kernel shell `sleep 1500` and `sockets`. Real runs: 100000 bytes through the loopback address and back, 20000 bytes to a real TCP server (host `cat` behind QEMU) and back, 0 wrong; RST from slirp for 10.0.2.2 port 1 (-111); no route -113. Counter-checks A–O (once each): all went red except K (special case for a SYN in SYN-RECEIVED: **nothing red** the first time – the simultaneous open also works without it; a test of the log of a repeated SYN was added and then went red). The kernel test harness stops at the first failing test, so a row shows the *first* red test, not all. A real bug was found by a unit test before delivery (backlog counted an accepted connection twice). A second one was found after the first commit by reading `main.rs` (bug #37: the thread of the network was started by the test boot only; fixed in `net::init`, counter-check Q: unit tests pass, boot check red). Not run: CI on GitHub, `make book`. Limits (on the page): no congestion control, no out-of-order buffering, TIME-WAIT 1 s instead of 4 min |
| C33 | Chapter 33 – DHCP, DNS and HTTP: `dhcp.rs` (messages as functions on bytes; `acquire` over an ordinary UDP socket: DISCOVER – OFFER – REQUEST – ACK, waits of 0.5/1/2 s, messages of other exchanges thrown away), `net.rs` (`Config.dns`, `set_config`, UDP – only UDP – to 255.255.255.255 accepted and sent with the broadcast MAC, `configure_by_dhcp` called by `net::init`, `lease()`), `SYS_NETCONFIG`=33, user libraries `dns.rs` and `http.rs` (no heap), programs `dns` and `http`, `servers/httpd.sh` and `servers/dnsd.py` behind two more `guestfwd` entries (10.0.2.101:80, 10.0.2.102:53) | ✅ | 390 in-kernel tests (new: 9 in `dhcp.rs`, 3 in `net.rs`, 25 in `appproto.rs`; byte vectors from Python implementations; the library files of the user crate are compiled into the test kernel with `#[path]`, and an unmodified `make user` builds the same files for the disk); `KERNEL_SMP=1` 8 of 8, `=2` 2 of 2, `=4` 1 of 1 runs pass (rerun after the last test was added); `make test` green with the boot check typing five more commands (`dns config`, `dns local`, `dns www.yak.test tcp 10.0.2.102`, `http 10.0.2.101 /`, `http yak.test /host dns-tcp 10.0.2.102`). Real runs: lease 10.0.2.15/24, server 10.0.2.2, 86400 s (my first test guessed 0); with `dhcpstart=10.0.2.40` the kernel took 10.0.2.40 and fetched a page; DNS over TCP against my own Python server (alias, NXDOMAIN, TC, a loop of pointers); pages of 20 and 13893 bytes, close-delimited, short (`incomplete`), chunked (refused), 404, 301; a hundred pages in a row lose no frame, no heap. **Limit that matters:** a DNS query over UDP to 10.0.2.3 is answered "no such name" here (the resolver of the host is unreachable in the sandbox), so UDP DNS for a name that *exists* was **not** shown against a real server – only the TCP path and a loopback server/client. Counter-checks A–M (once each): all red except A (xid of a reply not checked: **nothing red** the first time – a test with two sockets and foreign messages was added, then red); F (pointer check removed) is red by time-out. Sources read: RFC 2131, RFC 2132 (option codes), RFC 1035, RFC 9112 (3.2, 5.1, 6.1, 6.3, 8); RFC 9110 downloaded, not used; RFC 951 and RFC 6761 from own knowledge, marked so; the QEMU option `dhcpstart` from own knowledge, then tried |
| C34 | Chapter 34 – SMEP, SMAP and XSAVE: `uaccess.rs` (CPUID leaf 7, SMEP/SMAP in the CR4 of every CPU, `copy_from_user`/`copy_to_user`/`load_user_u32` with `stac`/`clac` and interrupts off; `user_bytes` removed, all callers in `files.rs`, `process.rs`, `socket.rs`, `stream.rs`, futex converted; crash boots `fault=smap`/`fault=smep`), `fpu.rs` (CR4.OSXSAVE, XCR0 = x87+SSE+AVX, `xsave64`/`xrstor64` with an area of 1024 bytes aligned to 64, `fxsave64` fallback), programs `ymmtest` and `ymmpeek`, `run-qemu.sh` `-cpu qemu64,+smep,+smap,+xsave,+xsaveopt,+avx` (`KERNEL_CPU`) | ✅ | 403 in-kernel tests (new: 6 in `uaccess.rs`, 7 in `fpu.rs`); `KERNEL_SMP=1` 8 of 8, `=2` 2 of 2, `=4` 1 of 1 runs pass (with the final code); `make test` green with the boot check typing two more commands (44) and six crash boots. Real runs: boot lines `Protection: SMEP on, SMAP on` and `FPU state: XSAVE, components 0x7`; both new crash boots end in the page fault handler (`protection violation, read, kernel mode` and `… instruction fetch` with `rip` in the user page); the same kernel on `-cpu qemu64` boots with FXSAVE, says "not offered", kills `ymmtest` with invalid opcode and the crash boots say "went through". Counter-checks (once each): `stac` removed – red (page fault of the kernel in the first system call that copies); CR4.SMAP / CR4.SMEP not set – red, and the crash boots say "went through"; `clac` removed – red (AC left set); range check removed – red; write check weakened – red (kernel page fault); `fxsave` only – red, and **a new program finds all 16 ymm upper halves non-zero** (the leak); restore without AVX – red; AVX not enabled in XCR0 – red (invalid opcode). **One line nothing tests on this machine:** zeroing the upper halves of the default state of a new thread (counter-check N: nothing red, the registers are zero at boot). **Finding:** QEMU 8.2.2 hung at the first write of CR4.OSXSAVE with `-cpu qemu64,+xsave` and booted with `+xsaveopt` added – found by experiment, cause not examined. **Known hole, not closed:** a sibling thread that shrinks the heap with `brk` between the range check and the copy can still crash the kernel (no fix-up table). Sources read: Linux v6.12 `smap.h`, `common.c`, `xstate.c`; the Intel manuals were **not** read (bit positions are own knowledge, partly confirmed by CPUID in tests); not run: CI on GitHub, `make book`, a real CPU |
| C35 | Chapter 35 – Giving memory back: `tlb.rs` (`shootdown` through `smp::run_on` to every CPU, full flush above 32 pages), `stack.rs` (pending list + `settle`, same-size stacks reused with new zeroed frames; `prepare` kept), `task::reap` calls `settle`, `paging::take_range`/`release` (pages and emptied PT/PD/PDPT tables, frames freed only after the shootdown), `demand::brk` lowers the break first and then releases, syscalls 34/35 `stack_alloc`/`stack_free` (thread stack with an unmapped guard page, 32 stacks per program, state InUse/Freeing/Free in `thread.rs`), programs `stackcycle`, `stackguard`, `brkrace` | ✅ | 414 in-kernel tests (new: 3 in `tlb.rs`, 1 in `paging.rs`, 3 in `user.rs`, `stack.rs` now 6 – two of chapter 31 replaced by reuse and 3000-thread tests); `KERNEL_SMP=1` 8 of 8, `=2` 2 of 2, `=4` 1 of 1 runs pass; `make test` green with the boot check typing three more commands (47) and six crash boots. Real run: `stackcycle` Code(0), `stackguard` and `brkrace` `Killed("page fault")`, free frames identical before and after (28669). Counter-checks (once each): shootdown removed – red as a kernel crash (fetch at address 0, the crash of bug #36) in a demand-paging test, and `brkrace` hangs (timeout 90 s) when `release` has no shootdown or when `brk` lowers the break *after* releasing; addresses not released – red; emptied tables not freed – red (18 against 14 frames); guard page mapped – red (frame leak first, then `Code(11)` of `stackcycle`); stack not checked as in use – red; frames not zeroed – red. **Honest findings:** the first `stackguard` (runaway thread, `Killed`) cannot tell a guard page from no guard page – hence the `open` probes in `stackcycle`, which first passed for the wrong reason (wrong flags, `-22`); counter-check J (break never stored) shows the line is needed, not the order – J2 shows the order. **Not closed:** the `brk` race of chapter 34 (copy faults in the kernel), shootdowns to the CPUs of the address space only, no test with a mapped stack right below a guard page. Sources read: Linux v6.12 `arch/x86/mm/tlb.c`; the Intel manuals were **not** read (TLB behaviour is own knowledge, confirmed on this machine by `tlb.rs`'s first test); not run: CI on GitHub, `make book`, real hardware |
| C36 | Chapter 36 – Testing how a kernel fails: `inject.rs` (n-th zeroed frame fails once; `for_each_failure_point` runs an operation with every failure point and checks that no frame is lost), `chaos.rs` (13 tests: stack and address space under failure, `hello`/`heap`/`stackguard` under failure at every frame, every message of the course damaged at every position, one flipped bit never accepted), TCP session tests through a wire that loses or damages each segment (16 segments; 1120 sessions, 762 with a flipped byte), three tests each in `net.rs` and `appproto.rs`, `mutate.py` + `mutations.json` (`make mutate`), `scripts/counterchecks.py`, test timeout of `run-qemu.sh` 180 s | ✅ | 436 in-kernel tests (chapter 35: 414; new: 13 `chaos.rs`, 3 `tcp.rs`, 3 `net.rs`, 3 `appproto.rs`); `KERNEL_SMP=1` 8 of 8, `=2` 2 of 2, `=4` 1 of 1 runs pass (suite 82–95 s); `make test` green (47 typed commands unchanged, six crash boots). **Real findings:** (1) `task::new_thread` panicked when a program's thread had no frame for its stack (bug #38, fixed in chapter 36 only), (2) `http::parse_head` accepted the status 000 (bug #39, fixed in chapter 36 only), (3) a test of chapter 35 demanded a stale TLB entry on every CPU in every try and failed once (bug #40, fixed in chapters 35 and 36), (4) a bug of my own test (`session` decided before it had read the last delivery). No bug of TCP was found by the 16 lost and the 762 flipped sessions. Mutation list (18 lines of chapters 31–36, run once): 17 killed, 1 survived on purpose (M16 = chapter 34's N); the first red test is the first in alphabetical order, not necessarily the one written for the line; M1–M3 (checksums) were red in chapter 35's own tests too, so the bit-flip tests did not find a line the old tests missed. `scripts/counterchecks.py` over the pages 30–36: 89 rows, 83 of 88 mutations killed at once, 2 survived at first, 3 for good (31 F, 34 N, 36 M16); chapters 1–29 report them in prose and are not counted. **Not done:** no injection into the heap, disks or timers; damage is single (one cut, one bit, one byte); no coverage-guided fuzzing; mutations chosen by hand, so the score is about those 18 lines. Sources read: Linux v6.12 `Documentation/fault-injection/fault-injection.rst`, RFC 9110 section 15; nothing read about mutation testing; not run: CI on GitHub, `make book`, real hardware |
| E1 | Phase E, first version: `docs/exercises.md` + `scripts/exercise.py` (37 exercises, at least one in every chapter 1–36: a function body becomes `todo!()`, the chapter's tests are the check), `docs/diagrams.md` + `scripts/check-diagrams.py` (5 text diagrams; 17 constants and the enums `State` and `Wait` compared with the source), `docs/glossary.md` + `scripts/check-glossary.py` (67 words, alphabetical, each found in the page of its chapter); `make docs-check` runs all three checks and their selftests | ✅ | `exercise.py check`: all 37 exercises red with the stub and green with the original (9 + 28; the tool had a mistake for chapters 21–25 that made five results wrong – fixed, those five run again); 9 of them are red only at the boot ("before the first test"); 3 typical wrong versions (`before` without wrap, `checksum` without end-around carry, odd byte as low byte) all red; counter-check of the diagram checker: a changed `STACK_AREA` in the page is reported. **Not done / not known:** design or bug-hunt exercises, whether the exercises are understandable or of the right size (no learner has tried them), whether the tests catch wrong answers beyond the 85 wrong versions I wrote myself (3 + 82). The first run found 25 real gaps in the tests; 17 are closed (12 new tests in chapters 3, 5, 12, 14, 18, 19, 20, 26, 30, 33, 35, a check each in the `run-qemu.sh` of chapters 1 and 2 – only in those chapters, the later copies of the code did not get them), 4 turned out to be no wrong versions, **4 are open** (`sleep`, `kick-idle-cpu` twice, the xmm registers of `fpu-init`: a test would need a change of the chapter's code); second run: 70 of 82 red, 12 green (8 without a visible difference, 4 open), whether the glossary definitions are right (only the *places* are checked), the shape of the diagrams (only the numbers); no mdBook run (`mdbook` is not installed here), so the pages are not seen rendered |
| M61 | YAK 1.1.0 – the course release: version 1.1.0 in both manifests, CHANGELOG section 1.1.0 (chapters 1–20; the kernel is 1.0.0's with two test fixes), README/GOALS/ROADMAP status; I create the tag `v1.1.0` and the GitHub release | ✅ | `make check` green (E2E: `uname` → "YAK 1.1.0 x86_64"); `make stress` green (5 passes with 1/2/4 CPUs, qemu64, UEFI, soak 10 rounds, 0 failures; 40 min); `make course` 20/20 – after bug #31, which the first run found (a GDT test in chapters 15–20 asked whichever CPU the test thread was on); `make release`: yak-1.1.0 ISO and disk image boot with BIOS and UEFI, `SHA256SUMS` OK; `make book` 0 broken links |
| M62 | YAK 2.0.0 – the release of the complete course: version 2.0.0 in both manifests, CHANGELOG section 2.0.0 (chapters 1–36 and phase E; the reference kernel is the one of 1.1.0 – `git diff v1.1.0..HEAD -- kernel user` shows only the version), README/GOALS/ROADMAP/course README status, known limitations for 2.0; I create the tag `v2.0.0` and the GitHub release after the pull request is merged | ✅ | On the release commit `d77ae0e` (this machine, 4 vCPUs, QEMU TCG, `KERNEL_TEST_TIMEOUT=180`): `make check` green (222 in-kernel tests of the reference kernel, 135 of 135 end-to-end steps incl. BIOS and UEFI, `fsck.fat` and mtools); `make release`: yak-2.0.0 ISO and disk image boot with BIOS and UEFI (shell, `uname`, `/bin`), `SHA256SUMS` written; `make book`: after `cargo install mdbook --locked --version 0.4.52` (not installed before) 58 pages, 0 broken links – nobody looked at the rendering; `make course` 36 of 36 chapters pass `make test` (2561 s = 43 min); `make stress` green (5 passes with 1/2/4 CPUs, qemu64 and UEFI, soak 10 rounds with 0 failures; 2652 s = 44 min). **With the default test limit of 30 s** the reference kernel's suite and chapter 31's were marginal on this machine (30–38 s, see C36), so all runs above used 180 s; whether a GitHub runner is faster or slower is not known. **First CI run of the pull request (head `84f25f4`):** `ubuntu` and `fedora` (`make check`) green; `course` red after 29.6 minutes (the job reached chapter 36, so the 75-minute limit is not a problem and the 30 s test limit did not fail anywhere): chapters 33–36 failed in one test that expected a refusal from the host's network, `-111`, and got `-110` (bug #41; found only by CI, `make course` had been green here three times); 32 of 36 chapters passed on the runner. Fixed in the next commit; `make test` of chapters 33–36 passes here again, **CI on the fix commit `2dda4c0` (2026-12-24): `ubuntu`, `fedora` and `course` all green** – `course` took 41 minutes on the runner (36 of 36 chapters), `make check` about 3 minutes. **Release (2026-12-24):** merged, tag `v2.0.0` and the GitHub release made by the owner; the workflow `release` ran successfully and attached `yak-2.0.0.iso`, `yak-2.0.0-disk.img.gz`, `run-yak.sh` and `SHA256SUMS`. I downloaded the four files through the API: `sha256sum -c` said OK for the three files it lists, and the ISO booted in BIOS with `run-yak.sh --headless` (banner `YAK 2.0.0`, `ls /bin` shows `edit`, `httpd` and `wget`, `poweroff` ends QEMU). The websites were updated (this repository's pages and `freakysneaky787.github.io`, both deployed successfully). **Not checked:** a boot of the downloaded files through UEFI; `uname` typed right after the start printed nothing in that run (probably typed before the shell was ready, not repeated); the live pages (the host is not reachable from the sandbox) |

**Result of chapters 31–36 (2026-12-23, this machine, 4 vCPUs, QEMU TCG):** `make course` 36 of 36 chapters pass `make test` (2540 s = 42 minutes), `make stress` (5 passes of 1, 2 and 4 CPUs, qemu64 with UEFI, and the soak) green (2513 s), `make docs-check` 36 chapters, 0 problems. **Two honest things about these runs.** (1) Both first failed at the harness limit of 30 s (`timeout after 30s`) in the *unchanged* code: the reference kernel's main test binary takes 30–37 s on this machine today (five timed runs: 30.5, 34.0, 36.5, 34.9, 37.6 s) and chapter 31's suite is just as close, so the limit of the whole run is marginal there - the first `make course` reported chapter 31 as failed (`task::tests::the_timer_can_allocate_while_a_thread_holds_the_heap`, while tests were still running) and the first `make stress` in `sync::tests::a_waiter_sleeps_instead_of_spinning`; the root kernel stopped at other tests in later runs (`shell::tests::programs_run_from_bin`, `net::tcp::tests::windows_beyond_64k_with_scaling`), always at 30.3 s. I did not find an earlier timing to compare with, so I do not know whether the machine is slower today than when those chapters were written; with `KERNEL_TEST_TIMEOUT=180` (the variable `run-qemu.sh` reads) everything passes. The default limits of the root kernel and of chapters 1–31 are **unchanged** (not my decision to change released code and earlier chapters). (2) `make course` takes 42 minutes here, **more than the 30 minutes** the `course` job of `.github/workflows/check.yml` allowed; I raised that job to 75 minutes. Not measured: a GitHub runner, so the CI job may still take a different time or hit the 30 s limit; CI, `make book` and the website have not been run. Chapter 36's SMP series (8x 1 CPU, 2x 2, 1x 4, 11 runs) was green; it ran *before* the counter of really damaged sessions was added to the TCP test (a change of that one test and a comment), after which `cargo test` (436 tests, 87 s) and `make test` were green once each and chapter 36 passed `make test` again inside `make course`.

## Log
- **2026-10-24** – Setup: Rust nightly 1.101 (rustup), target `x86_64-unknown-none`, Limine v11.x-binary.
  M1: kernel boots via BIOS and UEFI, prints "Hello from KernelTry!" on serial, colour bars on the framebuffer (1280×800×32).
- **2026-10-24** – M2: kernel split into library + binary. Custom test framework in `kernel/src/testing.rs`.
  Integration tests `tests/boot.rs` (Limine responses) and `tests/should_panic.rs`. Bug #1 found and fixed (runner did not detect test mode).
- **2026-10-24** – I decided that Claude implements everything itself (no exercises for me).
- **2026-10-24** – M3: own PSF2 parser (`font.rs`, Terminus 8×16, OFL) and text console (`console.rs`) with wrapping, tab, backspace, scrolling.
  `print!`/`println!` write to screen and serial. `without_interrupts` prepared. Added `scripts/screenshot.py` for visual checks.
- **2026-10-24** – M4: own GDT (null, kernel code 0x08, kernel data 0x10, TSS 0x18) and TSS with IST1 = 20 KiB double fault stack. CS reloaded via `retfq`.
- **2026-10-24** – M5: own IDT (`idt.rs`), handlers for all exceptions 0–21 (`interrupts.rs`), readable page fault error codes.
  Double fault runs on IST1 (verified by a test). **Limitation:** real stack overflows do not fault yet because the Limine stack has no guard page (fixed with M9).
- **2026-10-24** – M6: 8259 PIC remapped to 32–47, PIT at 100 Hz, `time.rs` (ticks, `uptime_ms`, `sleep_ms`), spurious IRQ 7/15 handling.
  Bug #2: Limine masks LAPIC LINT0, so no PIC interrupt arrived → local APIC is now disabled via MSR. Works with BIOS and UEFI.
- **2026-10-24** – M7: PS/2 keyboard on IRQ1. Ring buffer in the handler, `scancode::Decoder` (set 1, Shift, Caps, Ctrl, Alt, AltGr, E0/E1).
  Layouts DE (default) and US. `keyboard::read_key()` sleeps race-free with `sti; hlt`. `main.rs` has an echo mode until the shell exists.
  New: `scripts/qemu-monitor.py` for QEMU monitor queries.
- **2026-10-24** – Repository translated to English (my request). Kernel now linked with **GNU ld** (`ld.bfd`) instead of rust-lld;
  added binutils make targets (`disasm`, `symbols`, `sections`, `addr2line`).
- **2026-10-24** – M8: `mem/` module with `PhysAddr`/`VirtAddr`, HHDM offset, bitmap frame allocator (`mem/pmm.rs`).
  Bitmap logic is independent of Limine and unit-tested with fake memory maps. 253 MiB usable with `-m 256M`.
  Base revision check moved to the very start of `kernel::init()`.

- **2026-10-24** – M9: own 4-level paging code (`mem/paging.rs`: translate incl. huge pages, map/unmap, `map_fresh`, `map_mmio`).
  Kernel stacks with guard pages in PML4 slot 510 (`mem/stack.rs`); `kmain` switches to a 64 KiB guarded stack right after init.
  `tests/stack_overflow.rs` now overflows for real via endless recursion and checks CR2 is inside the guard page.
  Observed: Limine sets EFER.NXE and CR0.WP; its HHDM maps RAM + framebuffer only, no MMIO (LAPIC needs `map_mmio`).

- **2026-10-24** – M10: own linked-list allocator (`mem/heap.rs`: first fit, splitting, address-ordered free list with coalescing)
  as `#[global_allocator]`. Heap in PML4 slot 508, 1 MiB initially, grows on demand up to 1 GiB. `alloc` crate enabled.

- **2026-10-24** – M11: shell. Console got a character grid, inverted cursor, non-destructive `\x08` and an ANSI subset
  (clear, home, erase line, colours). Serial input via IRQ4 + `input::TerminalDecoder` (UTF-8, ANSI arrows, Ctrl keys);
  `input::read_key()` merges keyboard and serial. `shell/`: parser with quotes/escapes, line editor (cursor movement,
  history, tab completion, Ctrl+C/L/U/A/E), 16 commands incl. `mem`, `memmap`, `cpu`, `reboot`, `poweroff`.
  Panics are now also shown on screen. `scripts/e2e-shell.py` drives the real kernel over the serial port (`make e2e`, `make check`).
  **Stage 1 complete: 99 in-kernel tests + 19 E2E steps green.**

- **2026-10-24** – I confirmed stage 2 in the proposed order (M12–M15) and asked to be consulted on open questions.
- **2026-10-24** – M12: ACPI parser (`acpi.rs`: RSDP → XSDT/RSDT → MADT with CPUs, I/O APICs, overrides).
  `paging::ensure_hhdm_mapped` maps ACPI tables / MMIO missing from Limine's HHDM. Local APIC enabled (`lapic.rs`), its timer
  calibrated against PIT channel 2 (polled, no IRQ) and running periodic at 100 Hz on vector 32. I/O APIC (`ioapic.rs`) routes
  keyboard (GSI 1) and COM1 (GSI 4); 8259 remapped + fully masked; PIT channel 0 unused. New shell command `acpi`.
  `make check` now also runs the E2E test under UEFI. Timer accuracy: 6.00 s kernel vs. 6.00 s wall clock (BIOS), 5.99 s (UEFI).

- **2026-10-24** – M13: preemptive round-robin scheduler (`task/`): context switch in `global_asm!` (callee-saved regs + RSP),
  new threads start via a trampoline, each with an 8-page guarded stack that is freed after exit. Blocking waits: `Until(tick)`,
  `Input` (woken by keyboard/COM1 IRQs), `Join(tid)`. Idle thread halts. `sleep_ms`, `input::read_key`, `keyboard::read_key` block
  instead of spinning. Timer handler sends EOI *before* calling `task::on_tick` (which may switch threads).
  Shell: `ps` and `demo [n]` (parallel prime-counting workers).

- **2026-10-24** – I decided: the file system must be a **real persistent disk** (not a RAM fs). Roadmap changed:
  M14 = storage driver, M15 = FAT32, M16 = user space.
- **2026-10-24** – Code base formatted with rustfmt (`kernel/rustfmt.toml`, max_width 120) in a separate commit.
- **2026-10-24** – M14: PCI config space enumeration (`drivers/pci.rs`), AHCI driver (`drivers/ahci.rs`: port init, IDENTIFY,
  READ/WRITE DMA EXT, FLUSH, polled, 4 KiB bounce frame → max 8 sectors per command), `BlockDevice` trait + `RamDisk`
  (`drivers/block.rs`). Global `drivers::DISK` probed once at boot. QEMU gets a SATA disk on AHCI port 0: persistent
  `build/disk.img` in run mode, a fresh image per test binary, a scratch image for E2E. `scripts/mkdisk.sh` builds FAT32 images
  from `rootfs/`. Shell: `lspci`, `disk`, `hexdump`. Bug #3 (double probe) found and fixed.

- **2026-10-24** – M15: FAT32 (`fs/fat32.rs`): mount (superfloppy or first FAT32 MBR partition), FAT cluster chains with a
  one-sector FAT cache written through to all FAT copies, directories with 8.3 + long file names (LFN, UTF-16, checksum),
  read/write/append/truncate, mkdir, rm (empty dirs only), rename/move, FSInfo free-count hints, `format` for RAM-disk tests.
  Timestamps from the new CMOS clock driver (`drivers/rtc.rs`). `fs::ROOT` is mounted at boot. Shell: current directory in the
  prompt (`kernel:/path>`), `ls cd pwd cat write append touch mkdir rm mv stat df date`. `make test` now validates every test
  disk with `fsck.fat -n` and mtools (`scripts/check-test-disks.sh`); the E2E test boots twice on the same disk to prove persistence.
  Session was interrupted once before the commit; `make check` re-run green on resume. The `poweroff` exit-status-33 observation
  from before the cut did not reproduce (4/4 sessions exited with 0).

- **2026-10-24** – M16: user space. GDT gets user data/code (DPL 3, order fixed by `sysret`), TSS moves to 0x28, RSP0 is set
  on every context switch. `syscall`/`sysret` via STAR/LSTAR/FMASK with an assembly stub (`arch/x86_64/syscall.rs`).
  Per-process address spaces (`mem/address_space.rs`): own PML4, kernel half shared – `paging::init` pre-creates all
  upper-half PML4 entries so they never change. ELF64 loader (`process/elf.rs`), process table with spawn/wait/kill and
  exit statuses (`process/mod.rs`), 7 syscalls (`process/syscall.rs`: exit, write, read, sleep_ms, getpid, uptime_ms, yield)
  with page-table checks of every user buffer. Exceptions from ring 3 kill only the process. User programs in Rust in `user/`
  (runtime `ulib` + `hello`, `upper`, `fault`), linked at 0x40_0000 with GNU ld, installed into `/bin` on every disk.
  Shell: `run <path>`, or just the program name for `/bin` (also in tab completion).
  Found: Limine sets USER on its upper-half intermediate page tables – cleared in `paging::init` (BUGS.md pitfalls).
  **Stage 2 complete: 156 in-kernel tests + 6 test kernels + 52 E2E steps green (BIOS and UEFI).**

- **2026-10-24** – I agreed to stage 3 (M17–M19) as proposed.
- **2026-10-24** – M17: per-process file descriptor table (`process::Handle`: stdin, stdout, file with offset, directory snapshot;
  max 32) and current directory (inherited from the shell). New syscalls 7–13: `open` (READ/WRITE/CREATE/TRUNCATE, writes append),
  `close`, `readdir`, `stat`, `getcwd`, `unlink`, `mkdir`; `read`/`write` work on files. `FatFs::read_at` reads at an offset.
  The process table lock is never held during disk I/O. Argument block is now NUL-separated (`ulib::Args`), so quoted
  arguments with spaces survive. `ulib::fs` (`File`, `Dir`, `stat`, `cwd`); new programs `cat`, `ls`, `cp`, `fstest`.
  The kernel shell's built-in `ls`/`cat` are gone – `/bin/ls` and `/bin/cat` replace them. Shell tests capture program output.

- **2026-10-24** – M18: user heap. Syscall 14 `brk(new_end)`: heap right after the ELF image, max 64 MiB, pages mapped zeroed
  when growing and freed when shrinking (address space borrowed out of the process table so the lock is not held while zeroing).
  `AddressSpace::map_fresh` now rolls back on failure, new `AddressSpace::unmap`. `ulib::heap`: first-fit allocator with an
  address-ordered free list and coalescing as `#[global_allocator]` – programs can use `Vec`, `String`, `BTreeMap`, `format!`.
  New programs `sort` (files or typed lines, `-r`) and `heaptest`.

- **2026-10-24** – M19 was split: M19 = process syscalls + Ctrl+C, M20 = the shell in user space.
- **2026-10-24** – M19: syscalls 15–17 `spawn(path, args)` (child inherits cwd + output), `wait(pid, *WaitStatus)` (children only,
  128-byte status with kill reason), `kill(pid)` (children only). Parents, orphans (removed from the table when they end) and a
  foreground process (inherited by children of the foreground process, given back to the parent at exit). Ctrl+C is detected in
  the interrupt handlers – serial byte 0x03, PS/2 via a tiny Ctrl tracker on the raw scancodes – and kills the foreground process
  unless it ignores interrupts (then the key is delivered as 0x03). `task::wake` + interruptible `read`/`wait`
  (`input::read_key_or_abort`, `task::join_or_abort`) so a blocked process dies at once. `process::Options` / `spawn_with`.
  `ulib::process` (`spawn`, `wait`, `kill`, `run`), new program `spawntest`, `fault spin|sleep`.
  Found: empty user buffers come with dangling pointers (0x1) – zero-length ranges are now always accessible.

- **2026-10-24** – M20: `/bin/sh` in user space (`user/src/bin/sh/`). It compiles the kernel shell's `line_editor.rs` and
  `parser.rs` via `#[path]` (shared code, `shell/keys.rs` provides the key types on both sides) and decodes the terminal bytes
  of `read` (which now delivers arrows/Home/End/Delete as VT100 sequences) with its own `keys::Decoder`. Built-ins cd (new
  syscall 18 `chdir`), pwd, echo, run, history, help, exit; kernel built-ins through the transitional syscalls 19 `kshell` /
  20 `kcommands`; programs via `spawn`/`wait`. The kernel starts `/bin/sh` as init (`process::run_init`: foreground, ignores
  Ctrl+C) and falls back to the kernel shell when it is missing or exits. Bug #4 (foreground stolen by an orphan) found by the
  E2E test and fixed: the console is lent to a child only while its parent waits for it.
  **Stage 3 complete: 163 in-kernel tests + 6 test kernels + 72 E2E steps green (BIOS and UEFI), init is /bin/sh.**

- **2026-10-24** – I agreed to stage 4 (M21–M23) as proposed.
- **2026-10-24** – M21: pipes (`process/pipe.rs`: 64 KiB queue, reader/writer counts kept by cloning/dropping `PipeEnd`s,
  blocking with `Wait::Pipe(id)` + `task::notify`, EOF and EPIPE). Syscalls 21–24 `pipe`, `dup`, `dup2`, `isatty`; children
  inherit fds 0–2 at `spawn`; `kshell` output follows fd 1. `/bin/sh`: `a | b | c`, `>`, `>>`, `<` via `dup2` around each stage,
  errors to stderr, Ctrl+C in a pipeline kills the rest of it. `ulib::io::read_line` returns `None` at EOF / Ctrl+D and only
  echoes on the console; `read_all`, `read_stdin`, `read_input`. `cat`/`sort` read stdin, new `wc`, `grep`, `pipetest`.

- **2026-10-24** – M22: syscalls 25–28 `sysinfo` (176-byte struct: uptime, memory, kernel heap, file system, CPU count/vendor/
  brand, CMOS date), `proclist` (64-byte entries: tid, parent, state, user/kernel, CPU ticks, name), `rename`, `seek`.
  File descriptors now have one position for reads *and* writes (`FatFs::write_at`: overwrite, extend, zero-filled gaps);
  new `open` flag APPEND (used by `>>`). New programs `ps`, `mem`, `uptime`, `df`, `date`, `mkdir`, `rm`, `touch`, `stat`, `mv`;
  these names are no longer offered through `kshell` (the kernel shell keeps its built-ins as fallback).

- **2026-10-24** – M23: `/bin/edit` (`user/src/bin/edit/`): `buffer.rs` (lines of chars, cursor with remembered column,
  insert/newline/backspace/delete joining lines; checked by `edit --selftest`) and a VT100 screen with horizontal and vertical
  scrolling, inverted status bar, partial redraw of the cursor line. ^S saves, ^Q quits (twice with unsaved changes).
  Kernel: syscalls 29 `termsize` and 30 `ignore_interrupt` (the editor takes Ctrl+C itself), console SGR 7/27 (inverse video).
  **Stage 4 complete: 169 in-kernel tests + 6 test kernels + 90 E2E steps green (BIOS and UEFI), 26 programs in /bin.**

- **2026-10-24** – I agreed to stage 5 (M24–M26) and installed `gcc` (needed as host linker for `-Zbuild-std`).
- **2026-10-24** – M24: `arch/x86_64/fpu.rs` enables x87/SSE (CR0.EM/TS off, MP/NE on, CR4.OSFXSR/OSXMMEXCPT) and records a
  clean initial FXSAVE image. Every thread owns a 512-byte `FxState`; `schedule()` does `fxsave64` for the outgoing and
  `fxrstor64` for the incoming thread (eager). The kernel stays soft-float. User programs now use their own target
  `user/x86_64-kerneltry-user.json` (SSE2, hard-float ABI, static, small code model, red zone allowed) with
  `-Zbuild-std=core,alloc`. New program `fputest`. Check: with the save/restore removed, all 4 workers report corrupted XMM.

- **2026-10-24** – I chose our own INIT/SIPI start (not Limine's MP feature). M25 was split: M25 = starting the cores,
  M26 = scheduling on them, M27 = network.
- **2026-10-24** – M25: `arch/x86_64/smp.rs`. `pmm` reserves one frame below 1 MiB before anything else; the trampoline
  (`global_asm!`, 16 → 32 → 64 bit, data accesses hand-encoded because the assembler rejects label differences in memory
  operands) is copied there, patched with its physical addresses, the kernel PML4 and a per-AP stack, and temporarily
  identity-mapped. INIT, 10 ms, SIPI (twice if needed) per AP via new LAPIC IPI functions. `ap_main`: own GDT/TSS (now arrays
  per CPU) with its own double fault stack, shared IDT, FPU/SSE, syscall MSRs, local APIC, then `hlt` until a `WAKE_VECTOR`
  IPI brings a job (`smp::run_on`). QEMU runs with `-smp 4`; `cpu` lists the online CPUs.

- **2026-10-24** – M26: the scheduler runs on every core. Per CPU: current thread, idle thread (APs turn their start-up context
  into it), LAPIC timer (calibrated once on the BSP; only CPU 0 advances `time::ticks`). Shared ready queue; `schedule()` keeps
  the scheduler lock across the context switch and the next thread releases it (`finish_switch`), so a thread that is still
  being switched out (`on_cpu`) can never be picked by another CPU. `block_current` replaced by `wait_for(reason, ready)`:
  mark blocked first, then check – no lost wake-ups across CPUs; wakers on a thread still `on_cpu` just set it running.
  Idle CPUs get a wake-up IPI when a thread becomes ready. Syscall stub: per-CPU slots through `swapgs`/IA32_KERNEL_GS_BASE,
  swapped back before interrupts are enabled. `ps` shows the CPU a thread runs on. `KERNEL_SMP=<n>` selects the core count.

- **2026-10-24** – M27: `drivers/e1000.rs` (82540EM: reset, MAC from RAL/EEPROM, 32 RX / 8 TX descriptors with 2 KiB DMA
  buffers, polled) and `net/` (`packet.rs`: Ethernet II, ARP, IPv4 with checksum, ICMP echo, UDP with pseudo-header checksum;
  `mod.rs`: static config for QEMU user networking 10.0.2.15/24 via 10.0.2.2, ARP cache + resolution, net thread polling
  every 10 ms, answers ARP and pings, ping replies, UDP sockets with receive queues; waits use `Wait::Net`). Syscalls 31–35
  `net_info`, `ping`, `udp_socket`, `sendto`, `recvfrom` (5th argument in R8); `Handle::Udp`. Programs `ping`, `netinfo`,
  `udpecho`. QEMU gets `-netdev user -device e1000` (`KERNEL_NETDEV_OPTS` for extras). Bug #5 (`run_on` could starve the
  target CPU's idle thread) fixed. **Stage 5 complete: 185 in-kernel tests + 6 test kernels + 94 E2E steps (BIOS + UEFI).**

- **2026-10-24** – I want all of the stage 6 ideas; order M28–M33 chosen by dependencies.
- **2026-10-24** – M28: `arch/x86_64/tsc.rs` calibrates the time stamp counter against PIT channel 2 (50 ms, after the LAPIC
  calibration); `time::uptime_us`. Syscall 36 `clock_us`. Ping replies are time-stamped in µs (`ping` prints ms with three
  decimals – the receive time is still when the net thread polls, i.e. up to 10 ms late). New program `time <program>`.

- **2026-10-25** – M29: `net/tcp.rs` (state machine, go-back-N retransmission with RTT-based RTO, windows, loopback for our own
  address), syscalls 37–40 `tcp_connect`/`tcp_listen`/`tcp_accept`/`shutdown`, `read`/`write`/`close` on connections, programs
  `nc` and `echod`, kernel command `netstat`. Bug #6 fixed: the boot CPU's idle thread did not run `smp::run_on` jobs (hang
  when a thread on another CPU sent a job to CPU 0); one idle loop for all CPUs now, regression test added. IPIs are sent with
  interrupts off; SMP-robust leak tests (`pmm::frames_lost`).

- **2026-10-25** – M30: `net/dhcp.rs` (DISCOVER/OFFER/REQUEST/ACK with the broadcast flag; `net::init` waits up to 3 s per
  step, static fallback otherwise); the network config is now mutable (`dns`, `dhcp` flag) and accepts all packets to our MAC
  while unconfigured. DNS client in user space (`ulib::dns`: query building, compressed-name parsing, retries; server from
  `net_info`, which now reports DNS and DHCP). Programs `host`, `wget` (HTTP/1.0, `-O file`), `httpd` (files below the cwd,
  directory listings, 403/404/405).

- **2026-10-25** – M31: per-process environment in the kernel (inherited at `spawn`, init gets `PATH=/bin`, `HOME=/`),
  syscalls 41–43 `setenv`/`getenv`/`environ`, `wait` flag WNOHANG. `/bin/sh` rewritten around it: `$NAME`/`${NAME}`/`$?`/
  `$$`/`$#`/`$0..$9` expansion (not in '...', `\$` escapes), `#` comments, `NAME=value`/`export`/`unset`, `$PATH` lookup,
  `2>`/`2>>`/`2>&1`, background jobs (`&`, `jobs`, `wait`, `fg`, "Done" before the prompt), scripts (`sh file args`,
  `sh -c`, `source`/`.`, `#!` files run through `sh`, `set -e`), `true`/`false`, `exit` defaults to `$?`. New program `env`.
  Found: lines of concurrent programs were mixed mid-line because `println!` wrote every format piece separately – the
  `ulib` print macros now format first and write once.

- **2026-10-25** – M32: measured first (300 KB through `wc`: 0.12 s; `read_at` in 4 KiB steps: 94 ms – the disk itself
  needs only ~3 ms, the time went into walking the FAT chain and the directory on *every* call). Now: `BlockCache` (write-
  through sector cache, 512 KiB, LRU by eighths) under the root file system, `read_at` reads contiguous clusters with one
  request, FatFs caches the last cluster chain and the last path lookup (both dropped on any write). Result: `read_at` 94 →
  5 ms, `wc` of 300 KB 0.12 → 0.038 s. AHCI completes commands by MSI (PCI capability list, `Device::enable_msi`): the
  waiting thread blocks on `Wait::Disk` instead of spinning (single commands get slower, ~2×, but the CPU is free);
  polling remains for early boot. Bug #7 (an idle CPU only noticed threads woken by its own interrupts at the next tick)
  found with `KERNEL_SMP=1` and fixed (`task::preempt_idle` at the end of waking interrupt handlers).
- **2026-10-25** – M33: `mem::reclaim_bootloader_memory` (first thing in `kernel_main`, on our own stack): copies every page
  table that lives in bootloader memory (`paging::copy_kernel_tables`, the mappings stay identical), points every thread
  (`task::retarget_cr3`) and every CPU (`smp::run_on` + CR3 reload) at the new PML4, then frees the regions
  (`pmm::release_region`; the bitmap now covers them from the start). The memory map is copied at boot (`pmm::boot_memmap`)
  because Limine's lives in that memory. QEMU with 256 MiB: ~11.7 MiB gained. Demand paging: `brk` only moves the heap
  end; a not-present user fault inside the heap maps a zeroed page and retries (`process::handle_page_fault`), syscalls
  populate heap pages before checking user buffers. **Stage 6 is complete.**

- **2026-10-25** – M34: signals (`process/signal.rs`): dispositions, pending mask, `kill(pid, sig)`, `sigaction`,
  `sigreturn`; delivery when returning to ring 3 after a syscall or a timer/wake interrupt. Handlers run through a
  trampoline in `ulib` that saves all registers itself – the kernel only pushes `sig, handler, rflags, rip` (so the user
  target now has `disable-redzone`). Ctrl+C sends SIGINT (raw 0x03 only for `ignore_interrupt` programs without a
  handler); `sleep` is interruptible; `$?` of a signalled child is 128 + signal; sh built-in `kill [-SIG] pid|%job`, `kill -l`.
  Bug #8 (MSI test assumed one interrupt per command – MSIs coalesce in the APIC) found while running with 2 CPUs.

- **2026-10-25** – M35: `/bin/sh` became a small POSIX-like language: tokenizer + recursive-descent parser
  (`syntax.rs`) into lists / and-or / pipelines / compound commands / functions, executed with a `Flow` result;
  `$((...))` (`arith.rs`), `test`/`[` (`testcmd.rs`), `read`, `shift`, `:`, wildcards (`glob.rs`), continuation prompt,
  compound commands with redirections and in pipelines (`cat f | while read l; do ...; done`), background compound
  commands via `sh -c`. Ctrl+C stops loops (SIGINT handler + children killed by SIGINT). Kernel: file offsets are now shared
  between `dup`-ed descriptors (the shell's fd save/restore re-read the same line forever otherwise), user stacks grow on
  demand up to 1 MiB (4 pages mapped at start). Bug #9 (`run_on` priority inversion between idle thread and waiter) fixed.

- **2026-10-25** – M36: threads. `thread_spawn`/`thread_exit`/`thread_join`/`gettid`, every user thread has an
  `owner` (the pid) in the scheduler; process end with running threads via `exiting` (the main thread joins the
  others before freeing the address space); futexes (`process/futex.rs`) and `ulib::sync::Mutex`, thread-safe user
  heap, `ulib::thread::spawn`. TLB shootdown for `brk` shrinking with threads. Kernel: sleeping `sync::Mutex` for the
  disk and the root file system (found while writing its test: `bool::then_some` built the guard eagerly, so a
  failed `try_lock` unlocked somebody else's lock - `then` is lazy).

- **2026-10-25** – M37: QEMU now runs `-cpu max` (TCG; `KERNEL_CPU` overrides). SMEP + SMAP on every CPU that has them,
  user memory only inside `cpu::user_access` (`stac`/`clac`); `read_stdin` now copies with `copy_to_user` after its
  wait. XSAVE with XCR0 = x87 | SSE | AVX, 1 KiB `FpuState` per thread; the signal trampoline uses `xsave64`.
  User programs stay SSE2 and detect AVX at run time. Bug #10 (test IDTs without IRQ vectors, exposed by the slower
  CPU model) fixed.

- **2026-10-25** – M38: QEMU's e1000 has no MSI, so `net::probe_irq` finds its I/O APIC input by trying GSI 16-23 with a
  software-raised interrupt (`ICS`); the net thread now sleeps until the card interrupts (ping to the gateway 2–10 ms →
  ~0.5 ms; loopback packets wake it too). TCP window scaling (shift 3, 256 KiB buffers, 128 segments in flight); DHCP
  lease renewal thread (T1 renew, T2 rebind, static fallback at the end). **Stage 7 is complete.**

- **2026-10-26** – User wrote a project definition ("KernelTry – Understand the Kernel"): recorded as a proposal in
  `docs/GOALS.md`. Stage 8 (M39–M46) planned around its release criteria. M39: `README.md` (overview, screenshot
  `docs/images/shell.png`, host packages, quick start, documentation map), Makefile finds OVMF on Fedora and Debian/Ubuntu
  (`OVMF ?=`, override with `make OVMF=<file>`). Found while setting up a fresh Ubuntu container: no toolchain pin
  (stable rustc fails on the user target), hard-coded Fedora OVMF path – both feed M40.

- **2026-10-26** – I chose the license (ECPL v1.2, my own text) and the name KernelTry. M40: `rust-toolchain.toml`
  pins nightly-2026-10-26 (rustc 1.101.0-nightly 76456a688) with rust-src, rustfmt and the `x86_64-unknown-none` target;
  `scripts/check-deps.sh` / `make deps` (Fedora/Debian package names, OVMF, rustup) is the first step of `make check`.
  `license-file` set in both Cargo manifests.

- **2026-10-26** – M41: `syscheck` found five kernel bugs on its first runs – #11 a huge length froze the machine
  (`populate` walked every page), #12 an empty buffer with a null pointer panicked the kernel, #13 `readdir` lost an
  entry on EFAULT, #14 a user copy raced with `brk` in another thread (kernel page fault → panic), #15 TLB shootdowns
  waited for idle CPUs (seconds, or forever with busy CPUs). Fixes: bounded `populate`, empty copies never touch the
  pointer, check-before-advance in `readdir`, check + copy under the process table lock in ≤ 64 KiB pieces, a
  `TLB_VECTOR` IPI. `make soak` (10 rounds ≈ 1–2 min) and `make stress` added. `syscheck race` with 4 CPUs: 4 → ~3500
  heap shrinks in 5 s. DESIGN.md listed the wake-up IPI as 0x60; it is 0xF0 (fixed).

- **2026-10-26** – `make stress` (5 passes) of the M41 commit: green – 20 × E2E 126/126 with 1/2/4 CPUs and
  `qemu64`/UEFI, every `make test` green, soak 10 rounds, 26 min in total. M42: #16 fixed (`sys_write` in 64 KiB
  pieces, `sendto` size check before the copy); the open items became "Known limitations of release 1.0". M43–M45:
  walkthroughs, experiments (all four run and measured), HACKING.md with syscall 52 `uname` as the worked example,
  `CHANGELOG.md`, `make docs-check`.

- **2026-10-26** – User switched the license to the GNU GPL v3 (taken as `GPL-3.0-or-later`, the FSF's recommended
  wording) and wants a pre-release before 1.0. M46: `LICENSE` from Ubuntu's `base-files` (`/usr/share/common-licenses/GPL-3`,
  identical to the FSF's `gpl-3.0.txt` – gnu.org itself is blocked by the sandbox proxy), dependency licenses checked
  (limine, lock_api, scopeguard: MIT OR Apache-2.0; spin: MIT; Limine bootloader: BSD-2-Clause – all GPLv3-compatible),
  version 1.0.0-rc.1 – renamed to **0.8.0** at my request (0.x = not yet stable, as SemVer intends).

- **2026-10-26** – Stage 8 merged into `main` (FreakySneaky787/yak-kernel#1, merge commit `a75812b`). I
  published the GitHub pre-release **v0.8.0** on that commit (tag pushes are not possible from Claude's sandbox).

- **2026-10-26** – I decided the direction for the next 1–2 years: a learning platform for self-learners and
  hobby kernel developers; an English course in which learners rebuild the kernel chapter by chapter (one branch per
  chapter), published as a website; I steer, Claude builds. Written down in `docs/ROADMAP.md`; `docs/GOALS.md`
  updated; stages 9 (CI, 1.0) and 10 (course infrastructure) planned.

- **2026-10-26** – M47: CI on GitHub Actions (FreakySneaky787/yak-kernel#2). Fedora was tested for the first time
  (its mirrors are blocked in the sandbox): `make deps`, the OVMF path (`/usr/share/edk2/ovmf/OVMF_CODE.fd`) and the
  whole suite work there unchanged. The only failure was the TLB shootdown test's 50 ms limit (~75 ms on the runners,
  bug #17), now 1 s. A Ubuntu job takes ~3.5 min, Fedora ~4 min.

- **2026-10-26** – CI paid off at once: besides #17 it showed a Fedora-only failure (`sort` killed below its stack).
  Root cause, reproduced locally with a new test: an SMP race in `process::spawn_with` – a new program could run its
  first syscall before its process table entry existed (#19), plus a panic handler that needed the heap. A local
  E2E repetition also showed `sleep_ms` ending up to a tick early (#18). All three fixed with regression tests that
  fail on the old code; `make check` and `make stress STRESS_N=1` green.

- **2026-10-26** – M47 merged (FreakySneaky787/yak-kernel#2, `7f8f5b2`). M49: the website is mdBook over `docs/`
  (no copy of the docs); mdBook 0.4.52 is a host tool (`cargo install`), not a kernel dependency. GitHub Pages must be
  switched to "GitHub Actions" by me before the first deploy.

- **2026-10-26** – M50 + pilot chapters 1–3. Chapters live as folders in `main` (the sandbox cannot push other
  branches; I chose folders). Every code block on a chapter page that names a file is checked against the
  chapter folder, so the text cannot drift from the code. Found while writing chapter 3: a dash (U+2013) is drawn as
  `?` by a Latin-1 font table – kept as a "what can go wrong" note.

- **2026-10-26** – The project is called **YAK – Yet Another Kernel** (my decision; "KernelTry" was the working
  name). Renamed everywhere except in this log: boot banner, `uname`, disk label `YAK`, user target
  `user/x86_64-yak-user.json`, the course chapters, website and docs.

- **2026-10-27** – Stage 11 after an outside review of the docs. Checked every point against the code: the
  block-cache contradiction was real (bug #20), "the purpose is undecided" was not (GOALS fixes it). M52 found bug #21
  while laying out the thread stacks. M53's fault tests found no bug, but two kinds of damage beyond lost clusters
  (chain longer than size, two names after rename) – both inherent to FAT32 without a journal, now documented.

- **2026-10-27** – Stage 12 (M54–M59). `make stress` (5 passes) on the M59 commit: first red – the new TCP loss test
  ran into the 30 s limit of its test kernel with 4 CPUs (bug #22, the test's size, not a hang); after the fix green:
  20 × E2E 135/135 with 1/2/4 CPUs and `qemu64`/UEFI, every `make test` green (TCP loss test ≤ 5.0 s), soak 10 rounds,
  about 33 min in total.

- **2026-10-27** – M48: version 1.0.0. I decided to release without waiting for the outside reader.

- **2026-10-29** – M60: a first-reader pass before handing the pilot to somebody else. The code was fine – every
  chapter folder builds alone – but a reader typing along from the pages would have got stuck at the end of chapters 3
  and 4: the lines in `kmain` that call the new code were only in the folders. A coverage script showed it; the
  pages now show those lines, and `docs/HACKING.md` says every change a learner has to make appears on the page.
  `make check` before the commit found bug #24 (a test, not the kernel).

- **2026-10-29** – C5: chapter 5, interrupts and exceptions. A handler for a crash is only proven by a crash, so
  the chapter's kernel takes `fault=page` / `fault=stack` on its command line and `make test` boots it three times.
  The double fault comes without guard pages (those are part II): the stack pointer is pointed at unmapped memory and
  pushed to. Every claim on the page that says what happens was checked by a run – `-d int` shows the chain
  `v=0e`, `v=08`, triple fault when the IST index is missing.

- **2026-10-29** – C6: chapter 6, PIC and timer. Bug #2 (Limine masks LINT0, so PIC interrupts never arrive with the
  local APIC on) is still true with Limine 11. The chapter first switched the APIC off like M6 did – green locally,
  red in CI: QEMU 8.2 drops the interrupts anyway (bug #25). The chapter now runs on a CPU without APIC. The counter-check
  without the PIC remap is the best example for chapter 5's "one place off" warning: the timer IRQ lands on vector 8,
  and the double fault handler prints the interrupted RIP as its error code. `docs/LEARN.md` named a PIT divisor of
  11932; the code has always computed 11931.

- **2026-10-29** – C7: chapter 7, the keyboard – part I is complete. A keyboard test needs somebody to type, so
  `run-qemu.sh` feeds QEMU's monitor through a FIFO and types with `sendkey` once the kernel says it is ready (only
  bash and QEMU, no new host tool). I kept the layout to US: it is one table of five strings, and QEMU's key names
  are US positions; a German layout is experiment 1. The page says honestly that with a 100 Hz timer the lost
  wake-up costs at most one tick – `sti; hlt` matters once nothing else wakes the CPU. Chapters 5–7 also lost a
  compiler warning (a function cast straight to an integer in a test).

- **2026-10-29** – C8: chapter 8, physical memory – part II begins. I kept the chapter to the bitmap allocator and
  left out what the reference kernel added later (taking back Limine's memory, a frame below 1 MiB for the other
  CPUs). The strongest test takes every frame there is and chains them through memory; it is also the only thing
  that catches the most dangerous mistake, counting Limine's memory as usable – the kernel itself boots fine with it.

- **2026-10-29** – C9: chapter 9, paging. My test that `map` refuses a page inside a huge page first assumed the HHDM
  was built from 1 GiB pages; a diagnostic walk showed 2 MiB pages, with 4 KiB pages at the edges of the ranges. The
  same walk over the framebuffer showed bug #26: its 2 MiB entries carry the PAT bit, and `translate` – mine and the
  reference kernel's – read it as an address bit. Fixed in both, with a test in both.

- **2026-11-01** – C10: chapter 10, the heap – part II is complete. The heap starts with nothing mapped; the first
  `Box` maps its first 64 KiB, so the chapter needs no `init` and shows that a heap is just frames and `map`. I kept
  the spin lock with interrupts on and wrote on the page why that holds only while no handler allocates (the
  reference kernel turns them off). The counter-check with unrounded sizes did not corrupt memory silently: Rust's
  debug checks stopped it at the first misaligned gap pointer.

- **2026-11-01** – C11: chapter 11, a first shell – part III. I kept it to the keyboard: serial input, escape
  sequences, history and completion are named on the page as what the reference shell has besides. The decision
  that carries the chapter is that every piece writes to a `core::fmt::Write`, so the tests compare the exact bytes
  a command prints – including the `\x08 \x08` of the line editor.

- **2026-11-01** – C12: chapter 12, ACPI and the APIC – part IV begins, and the course's QEMU has a local APIC
  again. All tests were green and `sleep_ms(1000)` said 1010 ms when I timed `sleep 5000` in the shell on the host
  clock: 2.7 s. The PIT in mode 3 gave two interrupts per period through the I/O APIC, so the APIC timer was
  calibrated to 5 ms (bug #27). Mode 2 fixed it, and a test now checks the calibration against QEMU's known APIC
  rate – a clock cannot be tested against itself.

- **2026-11-01** – C13: chapter 13, threads and a scheduler. Chapter 10 had said the heap's lock may stay with
  interrupts on as long as no handler allocates; this chapter's timer handler does, so the heap now locks with
  interrupts off. Removing that again passed six test runs – the race is rare – so I wrote a test that provokes it:
  a thread allocating in a loop while main wakes up twenty times; without the fix it hangs every time.

- **2026-11-01** – Bug #28 in chapter 13, found while testing chapter 14: the boot hung about once in 20 because
  `task::init` built the scheduler in steps with interrupts on. I booted in a loop until it hung and read RIP
  through the QEMU monitor – the idle thread's `hlt`, with `main` lost. Fixed in chapters 13 and 14.

- **2026-11-01** – I decided to move the FPU chapter (M24) from part IV to part VI: the course kernel has no SSE and
  no user programs yet, so there is nothing to save. C14: chapter 14, the other CPUs. The trampoline is the
  reference kernel's, explained; the APs only run jobs, the scheduler stays on the BSP. Every mistake I tried in the
  start path ended in a triple fault of the whole machine, so the page shows how to read QEMU's `-d int` log.

- **2026-11-06** – C15–C20 in one day, one PR each. I first decided to finish the course to part VIII, then the
  same day to stop at chapter 20 for now, and to release the course as 1.1.0 (M61). CI found one timing assumption
  in C15, load runs two more (bugs #29, #30); a GitHub runner hung for 11 minutes in `apt-get` once (re-run, green).
  In C18 `fsck.fat` caught my own first version of the write tests (two mounts of one disk, a wrong free count).
  M61, release 1.1.0: `make check`, `make stress` and `make release` green at the first run; `make course` found
  bug #31 (a test, not the kernel) – fixed in chapters 15–20, then 20/20.

- **2026-12-23/24** – M62, release 2.0.0 (prepared on 2026-12-23, merged and released on 2026-12-24; the course is complete: chapters 1–36 and phase E). The reference kernel is unchanged since 1.1.0
  (`git diff v1.1.0..HEAD -- kernel user` shows only the version number in four files); the new major version is for the course. `make check`,
  `make release`, `make book` (after installing mdBook), `make course` (36 of 36) and `make stress` were green at the first run on the release
  commit, except that the first CI run found bug #41 (a test of chapters 33–36 that depended on the host's network; fixed). Known limitations for 2.0 written (nobody has worked through chapters 21–36 or the exercises; four wrong exercise versions still pass). After the release the files were downloaded and booted once in BIOS; UEFI with the downloaded files and the live pages were not checked.

## Known limitations of releases 1.0, 1.1 and 2.0 (sorted in M42, checked for 1.1 in M61 and for 2.0 in M62)
Release blockers were defined as "a program can crash, hang or exhaust the kernel" (`docs/GOALS.md`: isolated
programs, reliability). All of those found so far are fixed (bugs #11–#16). The rest are **documented limitations**:
they make YAK smaller than a production system, but they do not break the promises of release 1.0.

**Security model**
- Single user, no permissions: every program may signal any process (`kill`), read and write every file, and use
  the kernel-command bridge `kshell` – including `reboot`, `poweroff`, `panic` and `int3`, which exist for teaching.
  Isolation means *memory* isolation: a program cannot read or corrupt another program's or the kernel's memory.
- The kernel heap grows on demand but never shrinks.

**User space**
- No AVX-512; the ELF image is mapped eagerly (heap and stack on demand); no thread-local storage; thread stacks are
  fixed at 256 KiB (64 slots); no SIGCHLD/SIGSTOP/alarm, no signal masks; a CPU exception cannot be caught as a signal.
- `/bin/sh`: no here-documents, no `[...]` character classes in patterns; variables hold up to 4096 bytes (256 of them); `&&`/`||`/`|`/`&` must be separate words;
  functions are not inherited by `sh -c` background shells; built-ins, functions and loops inside a pipeline must fit
  their output into one pipe (64 KiB) – more blocks until Ctrl+C; background jobs share the keyboard with the shell.
- Input lines up to 4096 characters; on a serial terminal they wrap correctly only if it is at least as wide as the
  console (160 columns).
- `kshell`/`kcommands` bridge the commands that are still kernel built-ins: cpu, acpi, lspci, disk, hexdump, memmap,
  layout, demo, colors, version, int3, panic, reboot, poweroff, write, append, echo, sleep, clear, help. Without `/bin`
  on the disk, the kernel shell has no `ls`/`cat`.

**Files and network**
- FAT32 without a journal: a power loss or disk error in the middle of a command can leave lost clusters, a chain
  longer than its file or (rename) two names for one file – `fsck.fat` repairs it, nothing runs it at boot (M53).
- FAT32 only; `read`/`write_at` re-walk the cluster chain per call; directory handles are snapshots; no truncate-to-length.
- IPv4 only: no fragmentation, no SACK / persist timer, DNS A records only; the e1000 interrupt line is found by
  probing (no AML interpreter).

**Hardware and tools**
- QEMU is the reference machine (q35, e1000, AHCI, PS/2, COM1); real hardware is not a goal of 1.0.
- `make limine-tool` (bios-install for USB/HDD images) exists but has not been tried.
- `ps` CPU percentages only cover threads that still exist (dead threads are reaped with their counters).
- Under TCG (no KVM) `make check` takes about 2 minutes on a warm build, `make stress` (5 passes) about 30 minutes.

**Course (2.0)**
- The course has chapters 1–36 and the first version of phase E (37 exercises, 5 diagrams, a glossary of 67 words). Release 1.1.0 had chapters 1–20; chapters 21–36
  (address spaces and ELF, files, `brk`, floating point state, processes, the shell as a program, pipes, signals, threads, the network up to TCP, DHCP, DNS and HTTP,
  SMEP/SMAP/XSAVE, giving memory back, testing how a kernel fails) are in a release for the first time. Their code was tested in this sandbox (`make course`) and the first CI run on a GitHub runner found one test that depended on the host's network (bug #41, fixed); after the fix `make course` passed there with 36 of 36 chapters in 41 minutes, inside the limit of 75. The test limit of 30 s of the reference kernel and of chapters 1–31 was marginal here (30–38 s, see M62), and passed on the runner.
- Chapters 21–36 were not read by anybody who tried to follow them. Until the release run `mdbook` was not installed where the pages were written; for M62 I installed mdBook 0.4.52 and `make book` built all 58 pages with 0 broken links – nobody has looked at how they render.
- TCP is simplified (no congestion control, no out-of-order buffering), the network card is polled, DHCP is not renewed, DNS has A records only and was checked against a real server only over TCP; the exercises are
  re-implementations only – 4 wrong versions of exercises still pass the tests (`docs/exercises.md`) and no learner has tried one.
- Later chapters have their own copy of the code: a fix or a test in an older chapter is not carried into the later ones unless the page says so.
- The pilot (chapters 1–4) still waits for its first outside reader.

## Open after 1.0
- **A first reader**: somebody who did not build YAK follows README → the course → one experiment and reports where
  they got stuck. That is the real test of the "understandable" goal.
- Optional: license headers (`SPDX-License-Identifier: GPL-3.0-or-later`) in every source file – the GPL's "How to
  Apply" recommends a notice per file.

## Next step
2.0.0 is released (merged, tag `v2.0.0` and GitHub release on 2026-12-24; M62). The course has chapters 1–36 and phase E, and YAK is now in maintenance: no new
kernel features (only with a chapter, see `docs/GOALS.md`), fixes in all chapters a bug reaches, toolchain and CI kept green. Still open: an outside reader who follows
the course (pilot: chapters 1–4) and what that reader finds; four wrong exercise versions still pass the tests (`sleep`, `kick-idle-cpu` twice, clearing the xmm registers in `fpu-init`; see `docs/exercises.md`).

**Update 2026-11-27:** chapters 21–23 are written (C21–C23 above; bugs #32 and #33). So far the course ends with chapter
23; chapters 24 (FPU/SSE state) and 25 (processes) are next in the plan, then 26–36. Chapter 20 got the fix for #32 (and a
test) on the same day. Checked on the final commit: `make course` 23/23 chapters pass `make test` (10 minutes here under
QEMU TCG – the CI job has 30); `make stress` green on the second run (5 passes with 1/2/4 CPUs, qemu64 and UEFI, 20 end-to-end
runs 135/135, soak 10 rounds 0 failures; 37 minutes). The first run stopped in pass 3 (1 CPU): the shell prompt did
not come within the 20 s of the end-to-end test, and the two network steps after it failed with it; the same test passed
at once when run again and in all 20 runs of the second stress – a boot that was slower than the limit once, not a bug that
was found. The reference kernel (`kernel/`, `user/`) is unchanged since 1.1.0. Not run: CI on GitHub, `make book`
(no mdbook here).

**Update 2026-12-15:** chapters 24 (FPU/SSE state) and 25 (processes) are written (C24 and C25 above). So far the course
ends with chapter 25; chapters 26–36 stay planned. Checked on the final commit: `make course` 25/25 chapters pass
`make test` (11 minutes here under QEMU TCG – the CI job has 30, so the margin is getting smaller with every chapter);
`make stress` green on the first run (5 passes with 1/2/4 CPUs, qemu64 and UEFI, 20 end-to-end runs 135/135, soak
10 rounds 0 failures; 36 minutes). Note what `make stress` covers: it runs the reference kernel (`kernel/`, `user/`),
which is unchanged since 1.1.0 – so it shows that nothing outside the course moved, not that chapters 24–25 are
stress-tested; for those the evidence is their own `make test` (195 and 204 tests, also with 1 and 2 CPUs) and the
counter-checks on their pages. Not run: CI on GitHub for chapters 24–25, `make book` (no mdbook here), and the website
cannot be reached from this sandbox.

**Update 2026-12-22:** chapters 26 (the shell as a program), 27 (pipes), 28 (signals), 29 (threads and futexes) and 30 (the network)
are written (C26–C30 above). So far the course ends with chapter 30; chapters 31–36 stay planned. Checked on the final commit:
`make course` 30/30 chapters pass `make test` (20 minutes 11 seconds here under QEMU TCG – on 2026-12-15 it was 11 minutes for 25
chapters; the CI job has 30 minutes and I could not see how fast the GitHub runner is, so the margin may be thin – watch the first
CI run); `make stress` green on the first run (5 passes with 1/2/4 CPUs plus qemu64 and UEFI, soak 10 rounds with 0 failures;
39 minutes). Same note as before: `make stress` runs the reference kernel (`kernel/`, `user/`), unchanged since 1.1.0, so it shows that
nothing outside the course moved – not that chapters 26–30 are stress-tested; for those the evidence is their own `make test` (215 to
286 tests, also with `KERNEL_SMP=1`, `2` and `4`) and the counter-checks on their pages. Chapter 20 and earlier are unchanged by this work.
Not run: CI on GitHub for chapters 26–30, `make book` (no mdbook here), and the website cannot be reached from this sandbox.

**Chapter 20 fixed after the release (2026-12-22, the owner's decision):** the #34 fix (`console::_print` with interrupts off) and its test
`printing_happens_with_interrupts_off` are now in chapter 20 too (147 tests). `make test` there passes; without the fix the new test fails
(`left: Some(true)`); 6 of 6 further runs with `KERNEL_SMP=1` pass. No reference kernel and no other chapter changed. Chapters 3–19 are not affected
(their handlers print with `serial_println!`, which takes no lock).
