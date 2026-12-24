# Exercises

One exercise for **every** chapter, 37 in all – one function each. **The idea:** the chapter's code is complete and its tests are green. An exercise takes **one function out** (its body becomes
`todo!()`), the chapter's own tests go red, and you write the function again until they are green. Nothing new has to be built: the tests that prove the
function right are the ones you have already met in the chapter.

**What this is not, and what it can and cannot show.**
- The solution is the chapter's own code: look at it only after you tried. There is no other reference solution.
- "The tests are green" shows that your function does what **these tests** ask. If a test is missing, a wrong function can pass – chapter 36 is about exactly that
  – so read the contract below, not only the test names.
- Every chapter has at least one exercise (chapter 30 has two: 37 exercises in 36 chapters), and they are all *re-implementations* of something the chapter already shows. Nothing here asks you to design something, to add a feature, or to find a bug;
  the `Experiments` at the end of each chapter page do ask for that, but they have no tests behind them.
- Whether they are the *right* exercises – of the right size, in the right order – I cannot tell: no learner has tried them. Please say what was too easy or too hard.

## How to do one
```sh
cp -r course/30-network ~/my-yak-30            # a copy: the original stays whole
python3 scripts/exercise.py stub ~/my-yak-30 internet-checksum
cd ~/my-yak-30 && make test                    # red: the panic says "exercise: internet-checksum - write this function"
# write the function (the contract is below), run `make test` again, until it is green
```
`python3 scripts/exercise.py list` lists them. The tool finds the function by its name and replaces everything between its braces; the signature stays.

**How I checked the exercises themselves.** `python3 scripts/exercise.py check` takes each exercise in a temporary copy of its chapter, puts the stub in, runs the chapter's
`cargo test` and requires that it is **red because of the stub** (the output has the stub's panic), puts the original body back and requires that it is **green**
(`All tests passed`). The table at the end says what it saw. A function that no test needs would show up there as "not red" – the exercise would be a lie.

## The exercises

### Text on the serial port
`serial-write` – chapter [1](course/01-boot.md), `kernel/src/serial.rs`, `Serial::write_str`.
Send every byte of `s` with `send`. A `\n` must be preceded by a `\r` (terminals want `\r\n` for a new line). Return `Ok(())`.

### The test runner
`test-runner` – chapter [2](course/02-tests.md), `kernel/src/testing.rs`, `runner`.
Print `Running N tests` (N is how many there are), run every test (`test.run()`), print `All tests passed.` and leave QEMU with `ExitCode::Success`. The function never returns. (The tests print their own names.)

### Scrolling the console
`console-scroll` – chapter [3](course/03-console.md), `kernel/src/console.rs`, `Console::scroll`.
Move every text row up by one – copy the pixels of rows 1… to row 0… – and fill the bottom text row with `BACKGROUND`. A text row is `font.height * stride` pixels; `rows` of them are in use. `copy_within` does the moving.

### The 16 bytes of a TSS descriptor
`tss-descriptor` – chapter [4](course/04-gdt.md), `kernel/src/gdt.rs`, `tss_descriptor`.
The 16 bytes of a 64-bit TSS descriptor as two `u64`. *Low:* the limit (size of `TaskStateSegment` − 1) bits 0–15; the base bits 0–23 at bit 16; the byte `0x89` (present, ring 0, type 9 = available 64-bit TSS) at bit 40; the limit bits 16–19 at bit 48; the base bits 24–31 at bit 56. *High:* the base bits 32–63.

### A handler address in three pieces
`idt-address` – chapter [5](course/05-interrupts.md), `kernel/src/idt.rs`, `Entry::set_address`.
Store the address of the handler in its three pieces – bits 0–15 in `offset_low`, 16–31 in `offset_mid`, 32–63 in `offset_high` – set `selector` to `KERNEL_CODE_SELECTOR` and `type_attr` to `PRESENT_INTERRUPT_GATE`, and return `self`.

### Sleeping without work
`sleep` – chapter [6](course/06-timer.md), `kernel/src/time.rs`, `sleep_ms`.
Wait at least `ms` milliseconds: the deadline is `ticks() + ticks_for(ms)`; until it is reached, execute `hlt` (the CPU stops until the next interrupt, so waiting costs no work). Interrupts must be on.

### From keyboard bytes to keys
`scancodes` – chapter [7](course/07-keyboard.md), `kernel/src/scancode.rs`, `Decoder::feed`.
One byte from a PS/2 keyboard in, `Some(Key)` out when a key that types something was *pressed* (a character, Enter, Backspace), `None` otherwise. A release has bit 7 set. Shift (left and
right) is held while the key is down; Caps Lock toggles on each press and changes letters only; the bytes `0xE0` and `0xE1` are prefixes: the byte after them is not a key we know and is swallowed.
The helper `character` is given.

### The lowest free frame
`frame-alloc` – chapter [8](course/08-frames.md), `kernel/src/pmm.rs`, `FrameBitmap::alloc`.
Give the **lowest** free frame as `Some(PhysAddr(frame * PAGE_SIZE))`, mark it used, and count it (`free_frames` one less); `None` when there is none. The bitmap has one bit per frame
(1 = used) and only `frame_count` frames exist: the bits after the last frame must never be handed out. `next_word` is an optimisation (the first word that can have a free
bit); you may leave it alone – `free` lowers it when it must.

### Which entry in which table
`table-indices` – chapter [9](course/09-paging.md), `kernel/src/paging.rs`, `indices`.
For a virtual address give the entry numbers in the four tables, PML4 first: each is 9 bits, from bit 39, 30, 21 and 12 up.

### Making the heap bigger
`heap-grow` – chapter [10](course/10-heap.md), `kernel/src/heap.rs`, `State::grow`.
Map at least `bytes` more at the end of the heap (`end`) and give them to the free list. The amount is `bytes` but at least `GROW_STEP`, rounded up to whole pages. `false` if that would end above `START + MAX_SIZE`. Page by page: take a frame (`pmm::alloc_frame`), map it at `end` with `Flags::DATA` (if the mapping fails, give the frame back and stop), move `end` one page up. Whatever got mapped – even if not all – is added to the list (`add_region`). Return whether *all* of it was mapped.

### Words with quotes
`shell-words` – chapter [11](course/11-shell.md), `kernel/src/words.rs`, `split`.
The words of a line, split at spaces. Inside `"…"` or `'…'` a space belongs to the word and the quotes themselves do not. `''` is one empty word, two spaces in a row make no word. A quote that is never closed is `Err(UnclosedQuote(the quote character))`.

### Reading the MADT
`parse-madt` – chapter [12](course/12-apic.md), `kernel/src/acpi.rs`, `parse_madt`.
The local APIC address is the `u32` at byte 36 of the table. From `HEADER_LENGTH + 8` on come records `(type, length, …)`. Type 0 is a CPU – count it if the flags (`u32` at byte 4 of the record) have bit 0 or bit 1; type 1 is an I/O APIC – take the *first*: its address (`u32` at 4) and its first input (`u32` at 8); type 2 is an interrupt source override: `irq` is byte 3, `gsi` the `u32` at 4; type 5 replaces the local APIC address by a 64-bit one (at 4). A record with `length < 2`, or that reaches past the table, ends the walk. No I/O APIC: `Err(AcpiError::NoIoApic)`.

### The first stack of a thread
`first-stack` – chapter [13](course/13-threads.md), `kernel/src/task.rs`, `first_stack`.
Fill the top of a new stack as if `switch_context` had pushed onto it: seven 8-byte values, lowest address first – `r15`, `r14`, `r13`, `r12` (= `entry`), `rbx`, `rbp` (all 0 but `r12`), then the return address, `thread_trampoline`. Return the stack pointer: `top` minus 7 × 8.

### Waiting for another CPU
`wait-online` – chapter [14](course/14-smp.md), `kernel/src/smp.rs`, `wait_online`.
Wait up to `ms` milliseconds (count in timer ticks) for `ONLINE[cpu]` to become true, with `spin_loop` while waiting; return whether it is (`Ordering::Acquire`).

### Waking an idle CPU
`kick-idle-cpu` – chapter [15](course/15-scheduler.md), `kernel/src/task.rs`, `Scheduler::kick_idle_cpu`.
Send a wake-up interrupt (`WAKE_VECTOR`, with `lapic::send_interrupt` to `smp::apic_id(cpu)`) to **one** other CPU that runs its idle thread right now – `idle[cpu]` is some thread and `current[cpu]` is that same thread. Not to this CPU, to no more than one, and to none if no other CPU is idle.

### Is this request for the disk sane?
`check-request` – chapter [16](course/16-ahci.md), `kernel/src/block.rs`, `check_request`.
A request of `len` bytes from sector `lba` on a device of `sector_count` sectors: `Err(BadBuffer)` if `len` is 0 or not a multiple of `SECTOR_SIZE`; `Err(OutOfRange)` if the last sector would be beyond the end – and a huge `lba` must not wrap around to a small number (`checked_add`).

### An 8.3 name as text
`short-name` – chapter [17](course/17-fat32.md), `kernel/src/fat32.rs`, `short_name`.
`raw` has 11 bytes, 8 of name and 3 of extension, both padded with spaces: `"HELLO   TXT"` is `"HELLO.TXT"`. The trailing spaces go; the dot is there only if the extension is not empty. The two
bits `LOWER_CASE_BASE` and `LOWER_CASE_EXT` of `case` say that the name, and the extension, are shown in lower case.

### A name in 8.3 form
`short-name-for` – chapter [18](course/18-fat32-write.md), `kernel/src/fat32.rs`, `short_name_for`.
`"notes.txt"` becomes `(b"NOTES   TXT", both lower-case flags)`. The base is what comes before the *last* dot, the extension what comes after. `Err(FsError::BadName)` if the base is empty or longer than 8, the extension longer than 3, a character is not a letter, digit or one of ``!#$%&'()-@^_`{}~``, or a part mixes upper and lower case (that needs a long name). Otherwise: upper-case, padded with spaces, and `LOWER_CASE_BASE` / `LOWER_CASE_EXT` set for a part that has lower-case letters.

### Keeping a sector in the cache
`cache-keep` – chapter [19](course/19-disk-irq.md), `kernel/src/block.rs`, `BlockCache::keep`.
Remember the sector `lba` with `data`. Count the clock up first. A sector that is cached already gets the new data and the new time; otherwise, if the cache is full (`capacity` sectors), the **least recently used** one (smallest `used`) is dropped, and the new sector is stored as a copy with the current time.

### Bytes of a program, checked
`user-bytes` – chapter [20](course/20-ring3.md), `kernel/src/user.rs`, `user_bytes`.
The bytes at `address`, length `length`, of the running program, or `None`. Length 0 is `Some(&[])` without looking at the address (bug #32). `address + length` must not overflow and must not be above `USER_END`; every page that the range touches must be mapped **and** have the `USER` flag (`paging::flags`). Only then build the slice.

### What the pages of a segment may do
`page-flags` – chapter [21](course/21-elf.md), `kernel/src/elf.rs`, `Segment::page_flags`.
What the pages of a segment may do, from its ELF flags: executable (not writable) → `USER_CODE`; writable (not executable) → `USER_DATA`; neither → `USER_READ_ONLY`. Both is impossible here (`parse` refuses it): `unreachable!`.

### May the program use this range?
`range-allows` – chapter [22](course/22-files.md), `kernel/src/user.rs`, `range_allows`.
Whether the whole range lies below `USER_END` (and does not overflow) and every page it touches is mapped with flags that contain `needed` – the page tables of the running program decide, not the program.

### Moving the break
`brk` – chapter [23](course/23-demand-paging.md), `kernel/src/demand.rs`, `brk`.
`brk(0)` returns where the break is. A break below the start of the heap, or more than `HEAP_MAX` above it: `Err(ENOMEM)`, nothing changes. Otherwise: moving *down* gives back the pages above the new break (those that were ever touched: `paging::unmap`, then `pmm::free_frame`); then store the new end of the heap and return it. Moving up needs no work – the first touch maps (chapter 23).

### Switching the FPU on
`fpu-init` – chapter [24](course/24-fpu.md), `kernel/src/fpu.rs`, `init`.
Check with CPUID (leaf 1, EDX bits 24, 25, 26) that FXSAVE, SSE and SSE2 exist. In CR0 clear `EM` and `TS` and set `MP` and `NE`; in CR4 set `OSFXSR` and `OSXMMEXCPT`; `fninit`; load `MXCSR` with `DEFAULT_MXCSR`. The first time (`DEFAULT_STATE.call_once`): save the FPU state, with the 16 `xmm` registers set to zero, as the state every new thread starts with.

### Waiting for a child
`wait-child` – chapter [25](course/25-processes.md), `kernel/src/process.rs`, `wait`.
A process may wait only for its own children, and once for each: take the child `pid` out of `CHILDREN` if its `parent` is `parent` (else `Err(ECHILD)`), with interrupts off while the table is locked; **then**, without the lock, wait for its program to end and return how it ended (`status()`).

### The shell's words, without an allocator
`user-shell-split` – chapter [26](course/26-shell.md), `user/src/bin/sh.rs`, `Words::split`.
Split the line at spaces into the fixed buffers of `Words` (no allocator in the user program): between double quotes a space belongs to the word and `""` is a word with nothing in it; the quotes are not part of the words. A closed word is stored with `end_word()?`. A quote that is not closed: `Err("a quote is not closed")`.

### Copying a descriptor over another
`dup2` – chapter [27](course/27-pipes.md), `kernel/src/files.rs`, `dup2`.
Descriptor `new` becomes a copy of `old`; what `new` was before is closed. `old == new` changes nothing and answers `new`. A bad descriptor (either of them) is an error from `open_at` / `slot`, before anything is changed. Returns `new`.

### Taking the lowest pending signal
`take-signal` – chapter [28](course/28-signals.md), `kernel/src/signal.rs`, `take`.
The lowest pending signal of the process `pid` – its bit is cleared (`bit(signal)`) – or `None` if the process has no state or nothing is pending.

### Waking sleepers of an address
`futex-wake` – chapter [29](course/29-threads.md), `kernel/src/futex.rs`, `wake`.
The sleepers of `(pid, address)` wait in a queue, oldest first. Take up to `count` of them off the queue (drop the queue when it is empty), wake each (`task::wake(event(thread))`) – **not** while the queue table is locked – and return how many were woken (0 if nobody sleeps there).

### The Internet checksum
`internet-checksum` – chapter [30](course/30-network.md), `kernel/src/net.rs`, `checksum`.
RFC 1071: the ones' complement of the ones' complement sum of the data taken as 16-bit big-endian numbers; an odd last byte counts as the high byte of a last number. What overflows 16 bits is added to the bottom again
(*end-around carry*). The checksum of a block that has its own checksum in it is 0.

### "10.0.2.2" as four bytes
`parse-ip` – chapter [30](course/30-network.md), `kernel/src/net.rs`, `parse_ip`.
`Some([10, 0, 2, 2])` – and `None` unless the text is *exactly* four decimal numbers from 0 to 255 with one dot between each (no sign, no spaces, no empty part, no more than three digits).

### The UDP checksum
`udp-sum` – chapter [31](course/31-sockets.md), `kernel/src/udp.rs`, `udp_sum`.
The checksum over the *pseudo header* followed by the segment: source address (4 bytes), destination address (4), a zero byte, the protocol number (`PROTOCOL_UDP`), the length of the segment (2 bytes, big-endian), then the segment itself; the checksum is `net::checksum` of all that.

### Is a sequence number before another?
`sequence-before` – chapter [32](course/32-tcp.md), `kernel/src/tcp.rs`, `before`.
TCP sequence numbers wrap around at 2³². `before(a, b)` is true if `a` comes before `b` *in the shorter way round*: `b - a`, taken as a signed 32-bit number, is positive. Two lines.

### A DNS name with pointers
`dns-name` – chapter [33](course/33-dhcp-dns-http.md), `user/src/dns.rs`, `read_name`.
Reads the name that starts at `start` in `message` as text with dots into `text`, and returns `(where the name ends where it starts, how many bytes of text)`: after the zero byte, or after the first pointer. A label has a length byte (0–63), then that many
bytes. A byte whose top two bits are `11` and the next byte are a *pointer* to an earlier place; **only backwards** (a pointer forwards, or to itself, could go round for ever: `Malformed`). `01` and `10` are no labels (`Malformed`).
`Truncated` if the message ends inside the name, `NoRoom` if `text` is too small, `Malformed` if the name is longer than `MAX_NAME`.

### Copying from the program, with the door open
`copy-from-user` – chapter [34](course/34-smep-smap-xsave.md), `kernel/src/uaccess.rs`, `copy_from_user`.
`None` if the program may not read all `length` bytes (`readable`). Otherwise a `Vec` with a copy of them. The copy is made inside `with_user_access` (the door that SMAP keeps shut), and for length 0 nothing is touched.

### A TLB shootdown
`shootdown` – chapter [35](course/35-memory-reclaim.md), `kernel/src/tlb.rs`, `shootdown`.
Return at once for no pages. Otherwise (interrupts must be on – `assert!`) make **every** CPU, this one too, forget the translations of `pages`: for every online CPU run `forget_here(&list)` on it with `smp::run_on` (which returns when it is done); count the shootdown in `SHOOTDOWNS`.

### Every damage of a message
`damage` – chapter [36](course/36-failure.md), `kernel/src/chaos.rs`, `for_each_damage`.
Call `f` with `golden` damaged in every way: cut off after 0, 1, …, len−1 bytes; each single bit flipped; each byte set to `0x00` and to `0xFF` (not when it already is). Return how many versions you made.

## What the checks saw
`scripts/exercise.py check`, run on 2026-12-23 on the machine where the chapters were written (QEMU TCG; the 14 exercises whose chapter got new tests later the same day were run a second time, and their rows are from that run): in every one of the 37 exercises the stub made the chapter's tests (or, for chapter 1, the boot check) red, and the original body made them green again. **Not all by the same run of the tool:** I found a mistake in the tool halfway (for chapters 21–25 it did not build the programs of the test disk, so the first result for five exercises was wrong; it is fixed and those five were run again) and nine were checked with the first version – whose results do not depend on the mistake (chapters 7, 8, 9, 17 have no programs, 30–36 have a `user` crate).

The first red test is shown, because the test harness stops at the first failure – it is not the only test that would go red, and not always the test of the chapter that the function belongs to (a function that the whole kernel uses is first noticed by whichever test comes first in alphabetical order). **"before the first test"** means that the kernel does not even get to its tests: the function is needed to boot (the GDT, the IDT, the first thread, the other CPUs, the cache, the FPU, the ACPI table, the test runner itself). Such an exercise is red *and stays red until it is right*, but the chapter's test of the function itself is only reached after you have a booting kernel.

| exercise | chapter | what the check saw with the stub |
|---|---|---|
| `serial-write` | 1 | the boot check |
| `test-runner` | 2 | before the first test |
| `console-scroll` | 3 | `kernel::console::tests::a_full_screen_scrolls_up` |
| `tss-descriptor` | 4 | before the first test |
| `idt-address` | 5 | before the first test |
| `sleep` | 6 | `kernel::time::tests::sleep_never_ends_early` |
| `scancodes` | 7 | `kernel::keyboard::tests::bytes_in_the_buffer_become_keys` |
| `frame-alloc` | 8 | `kernel::pmm::tests::a_zeroed_frame_is_zero` |
| `table-indices` | 9 | `kernel::paging::tests::a_mapped_frame_appears_at_its_new_address` |
| `heap-grow` | 10 | `kernel::heap::tests::a_btreemap_works` |
| `shell-words` | 11 | `kernel::shell::tests::echo_joins_its_words` |
| `parse-madt` | 12 | before the first test |
| `first-stack` | 13 | before the first test |
| `wait-online` | 14 | before the first test |
| `kick-idle-cpu` | 15 | before the first test |
| `check-request` | 16 | `kernel::ahci::tests::a_long_read_takes_several_commands` |
| `short-name` | 17 | `kernel::fat32::tests::a_big_file_follows_its_chain` |
| `short-name-for` | 18 | `kernel::fat32::tests::a_full_volume_is_refused_before_anything_is_written` |
| `cache-keep` | 19 | before the first test |
| `user-bytes` | 20 | `kernel::user::tests::a_program_writes_and_exits` |
| `page-flags` | 21 | `kernel::elf::tests::a_valid_file_is_understood` |
| `range-allows` | 22 | `kernel::files::tests::a_file_is_opened_read_in_pieces_and_closed` |
| `brk` | 23 | `kernel::demand::tests::a_heap_of_32_mib_costs_the_pages_touched` |
| `fpu-init` | 24 | before the first test |
| `wait-child` | 25 | `kernel::process::tests::a_process_has_a_number_and_the_child_knows_its_own` |
| `user-shell-split` | 26 | `kernel::user::tests::an_empty_pair_of_quotes_is_a_word_with_nothing_in_it` |
| `dup2` | 27 | `kernel::files::tests::a_child_writes_into_the_pipe_that_was_its_output` |
| `take-signal` | 28 | `kernel::demand::tests::a_heap_of_32_mib_costs_the_pages_touched` |
| `futex-wake` | 29 | `kernel::futex::tests::a_wake_with_nobody_asleep_wakes_nobody` |
| `internet-checksum` | 30 | `kernel::net::tests::a_packet_that_is_no_good_is_refused_for_the_right_reason` |
| `parse-ip` | 30 | `kernel::net::tests::a_number_has_at_most_three_digits` |
| `udp-sum` | 31 | `kernel::net::tests::a_datagram_for_nobody_or_with_a_wrong_checksum_is_thrown_away_and_counted` |
| `sequence-before` | 32 | `kernel::net::tests::a_connection_to_the_gateway_goes_out_in_frames_with_the_bytes_of_rfc_9293_and_791` |
| `dns-name` | 33 | `kernel::appproto::a_message_that_is_not_the_answer_to_our_question_is_not_taken` |
| `copy-from-user` | 34 | `kernel::appproto::a_hundred_web_pages_one_after_the_other_lose_no_frame_no_socket_and_no_heap` |
| `shootdown` | 35 | `kernel::appproto::a_hundred_web_pages_one_after_the_other_lose_no_frame_no_socket_and_no_heap` |
| `damage` | 36 | `kernel::appproto::no_damaged_dns_response_makes_the_parser_panic_or_lie` |

For chapter 1 (`serial-write`) the check is the boot check of `make test` (the expected lines are missing); the panic of the stub cannot be printed, because printing is what was taken away.

**Do the tests catch the usual mistakes?** For three typical wrong versions I put them in place of the original (in a temporary copy, same method) and ran the chapter's tests; all three were red, at the test that names the mistake:

| wrong version | first red test |
|---|---|
| `before(a, b)` is `a < b` (no wrap-around) | `tcp::tests::sequence_numbers_compare_across_the_wrap_at_two_to_the_32` |
| `checksum` without the end-around carry | `net::tests::an_echo_message_has_the_right_bytes_and_is_read_back` |
| `checksum` with an odd last byte as the *low* byte | `net::tests::the_checksum_is_the_one_of_rfc_1071` |

That is three mistakes of my choosing in two of the exercises. For the other 35 see the next section. An exercise of which you doubt that a wrong answer would be red: write the wrong answer and see.


### The other 35 exercises: 82 wrong versions

`scripts/exercise.py wrong` (the versions are in `exercises/wrong.json`, each one is one or two text replacements in the original function) puts each wrong version in place of the original, in a temporary copy of the chapter, and runs the chapter's tests. I wrote the wrong versions myself, one to three per exercise, from the contract: the usual off-by-one, the missing check, the swapped piece, the forgotten clean-up.

**First run (2026-12-23):** 53 of 82 red, 29 green – none failed to compile. Of the 29, 4 looked equivalent to the original at once, the other 25 I took for gaps in the tests. Trying to close them showed that 4 of the 25 were equivalent too (the table says why).

**Then I closed the gaps I could (17 of the 25)** – a new test (or, for chapters 1 and 2, a check in `run-qemu.sh`) in the chapter of the exercise, each shown to be green with the original code and red with the wrong version – and ran the versions again. Result of the second run: **70 of 82 red, 12 green: 8 without a difference anyone could see and 4 real gaps that are not closed.** New: 12 tests in chapters 3, 5, 12, 14, 18, 19, 20, 26, 30, 33 and 35, and a check each in the `run-qemu.sh` of chapters 1 and 2; the pages of those chapters say so. (Only in these chapters: the later chapters have their own copies of the code and were not given the new tests, so they still have the old gaps.)

| exercise | wrong version | result |
|---|---|---|
| `serial-write` | no \r before \n | red: `the boot check` |
| `test-runner` | the number of tests is wrong | red: `kernel::testing::trivial_assertion` |
| `test-runner` | the last test is not run | red: `kernel::serial::long_lines_are_sent_completely` |
| `console-scroll` | the rows are moved down instead of up | red: `kernel::console::tests::a_full_screen_scrolls_up` |
| `console-scroll` | the bottom row is not cleared | red: `kernel::console::tests::scrolling_clears_the_row_that_is_free_again` |
| `tss-descriptor` | type 0xB (busy) instead of 0x9 | red: `before the first test` |
| `tss-descriptor` | the high half has bits 24.. | red: `kernel::gdt::tests::tss_descriptor_scatters_the_base` |
| `idt-address` | middle piece from bit 15 | red: `kernel::idt::tests::a_gate_scatters_the_handler_address` |
| `idt-address` | the gate is a trap gate (interrupts stay on) | red: `kernel::idt::tests::a_gate_is_an_interrupt_gate_so_interrupts_stay_off_in_the_handler` |
| `sleep` | waits with a spin loop instead of hlt | **GREEN** – not closed: only a power meter sees `hlt` against a loop |
| `sleep` | the deadline is half as far | red: `kernel::time::tests::sleep_never_ends_early` |
| `scancodes` | the byte after a prefix is not swallowed | red: `kernel::scancode::tests::prefixed_keys_are_skipped` |
| `scancodes` | Caps Lock also toggles on release | red: `kernel::scancode::tests::caps_lock_toggles_letters_only` |
| `scancodes` | the right Shift is ignored | red: `kernel::scancode::tests::shift_counts_while_it_is_held` |
| `frame-alloc` | hands out frames past the last one | **GREEN** – probably no difference: the bits after the last frame are never cleared, so the check cannot trigger (not proved) |
| `frame-alloc` | does not count the frame as used | red: `kernel::pmm::tests::every_frame_is_usable_ram_and_none_is_the_bitmap` |
| `table-indices` | the levels in the wrong order | red: `kernel::paging::tests::a_mapped_frame_appears_at_its_new_address` |
| `table-indices` | 8 bits per level instead of 9 | red: `kernel::paging::tests::a_mapped_frame_appears_at_its_new_address` |
| `heap-grow` | the step is not at least GROW_STEP | **GREEN** – no difference in what a program sees, only in how often the heap grows |
| `heap-grow` | no limit | red: `kernel::heap::tests::more_than_the_limit_is_null` |
| `heap-grow` | always says true | **GREEN** – no difference: the only caller allocates again afterwards and gets null if nothing was mapped |
| `shell-words` | '' is no word | red: `kernel::shell::tests::echo_joins_its_words` |
| `shell-words` | an unclosed quote is accepted | red: `kernel::shell::tests::empty_lines_and_unknown_commands` |
| `parse-madt` | a CPU that can only be enabled later is not counted | red: `kernel::acpi::tests::a_cpu_that_can_be_enabled_later_counts_and_the_first_io_apic_wins` |
| `parse-madt` | the last I/O APIC wins | red: `kernel::acpi::tests::a_cpu_that_can_be_enabled_later_counts_and_the_first_io_apic_wins` |
| `parse-madt` | a broken record does not end the walk | red: `kernel::acpi::tests::a_broken_record_ends_the_walk_without_a_panic` |
| `first-stack` | entry in r13 | red: `kernel::shell::tests::sleep_checks_its_argument_and_sleeps` |
| `first-stack` | the stack pointer is one value too high | red: `before the first test` |
| `wait-online` | does not stop when the CPU is there | red: `kernel::smp::tests::waiting_for_a_cpu_ends_when_it_is_there_and_says_no_when_it_never_comes` |
| `wait-online` | always says true | red: `kernel::smp::tests::waiting_for_a_cpu_ends_when_it_is_there_and_says_no_when_it_never_comes` |
| `kick-idle-cpu` | also this CPU | **GREEN** – not closed: the effect is an interrupt that nobody counts - a test needs a counter in the interrupt handler, which is a change of the chapter's code |
| `kick-idle-cpu` | a busy CPU is kicked too | **GREEN** – not closed, same reason |
| `check-request` | a length that is no multiple of the sector size passes | red: `kernel::ahci::tests::bad_requests_are_refused` |
| `check-request` | the last sector of the disk is out of range | red: `kernel::ahci::tests::one_sector_is_read` |
| `check-request` | a huge lba wraps around | red: `kernel::block::tests::requests_are_checked` |
| `short-name` | trailing spaces are kept | red: `kernel::fat32::tests::a_big_file_follows_its_chain` |
| `short-name` | the dot is always there | red: `kernel::fat32::tests::a_directory_can_span_clusters` |
| `short-name-for` | nine characters are a base | red: `kernel::fat32::tests::a_short_name_has_eight_characters_at_most_and_three_in_the_extension` |
| `short-name-for` | mixed case is accepted | red: `kernel::fat32::tests::names_and_paths_are_checked` |
| `short-name-for` | the first dot, not the last | **GREEN** – no difference: with two dots in a name both ways end in `BadName` |
| `cache-keep` | the newest sector is dropped | red: `kernel::block::tests::a_write_to_a_cached_sector_makes_it_the_newest_again` |
| `cache-keep` | a hit does not renew the time | red: `kernel::block::tests::a_write_to_a_cached_sector_makes_it_the_newest_again` |
| `cache-keep` | one sector too many | red: `kernel::block::tests::a_write_to_a_cached_sector_makes_it_the_newest_again` |
| `user-bytes` | no limit at USER_END | **GREEN** – no difference: the walk over the pages refuses such addresses itself (the test of the boundary stays green without the check - it is a second lock) |
| `user-bytes` | kernel pages are accepted | red: `kernel::user::tests::memory_is_the_programs_only_if_its_page_says_user` |
| `user-bytes` | length 0 is looked at like any other | red: `kernel::user::tests::writing_nothing_is_fine_whatever_the_address` |
| `page-flags` | writable segments are code | red: `kernel::elf::tests::a_valid_file_is_understood` |
| `page-flags` | read-only segments are writable | red: `kernel::elf::tests::a_valid_file_is_understood` |
| `range-allows` | only the user flag is needed | red: `kernel::files::tests::bad_calls_get_an_error_and_change_nothing` |
| `range-allows` | no limit at USER_END | **GREEN** – no difference, for the same reason as in `user-bytes` |
| `brk` | frames are not given back | red: `kernel::demand::tests::pages_given_back_are_gone_for_good` |
| `brk` | the new break is not stored | red: `kernel::demand::tests::a_heap_of_32_mib_costs_the_pages_touched` |
| `brk` | one page is not given back | red: `kernel::demand::tests::pages_given_back_are_gone_for_good` |
| `fpu-init` | CR0.MP is not set | red: `kernel::fpu::tests::the_fpu_and_sse_are_switched_on_in_every_cpu` |
| `fpu-init` | MXCSR is 0 (all exceptions unmasked) | red: `kernel::fpu::tests::a_new_thread_starts_with_clean_registers_and_default_modes` |
| `fpu-init` | the xmm registers of the default state are not cleared | **GREEN** – not closed: it shows only if the firmware leaves something in the registers; QEMU's does not |
| `wait-child` | any process may wait for any child | red: `kernel::process::tests::only_the_parent_can_wait_and_only_once` |
| `wait-child` | the status is off by one bit | red: `kernel::process::tests::a_process_has_a_number_and_the_child_knows_its_own` |
| `user-shell-split` | "" is no word | red: `kernel::user::tests::an_empty_pair_of_quotes_is_a_word_with_nothing_in_it` |
| `user-shell-split` | a space in quotes ends the word | red: `kernel::user::tests::the_shell_ends_with_exit_and_keeps_quotes_together` |
| `dup2` | dup2(fd, fd) closes the descriptor | **GREEN** – no difference: the copy is made before the old one is dropped, so the number of holders never reaches 0 |
| `dup2` | answers old instead of new | red: `kernel::files::tests::a_child_writes_into_the_pipe_that_was_its_output` |
| `take-signal` | the highest pending signal | red: `kernel::signal::tests::a_loop_without_system_calls_is_ended_by_a_signal` |
| `take-signal` | the signal stays pending | red: `kernel::signal::tests::a_signal_is_recorded_and_taken_once_lowest_first` |
| `futex-wake` | the newest sleepers are woken | red: `kernel::futex::tests::wake_takes_the_oldest_first_and_no_more_than_asked` |
| `futex-wake` | an empty queue is kept | **GREEN** – only a leak of one empty queue per address: no test looks at the table |
| `futex-wake` | says how many it was asked for | red: `kernel::futex::tests::a_wake_with_nobody_asleep_wakes_nobody` |
| `parse-ip` | a fifth part is accepted | red: `kernel::net::tests::an_address_is_four_numbers_with_dots` |
| `parse-ip` | a sign is accepted | red: `kernel::net::tests::an_address_is_four_numbers_with_dots` |
| `parse-ip` | four digits are accepted | red: `kernel::net::tests::a_number_has_at_most_three_digits` |
| `udp-sum` | protocol and zero byte swapped | red: `kernel::net::tests::a_datagram_waits_for_the_mac_address_and_then_goes_out_with_the_bytes_of_rfc_768_and_791` |
| `udp-sum` | the length is not in the pseudo header | red: `kernel::net::tests::a_datagram_waits_for_the_mac_address_and_then_goes_out_with_the_bytes_of_rfc_768_and_791` |
| `dns-name` | a pointer to itself is followed | red: `kernel::appproto::a_name_is_looked_up_at_a_real_name_server_over_tcp` |
| `dns-name` | the length of the name is not limited | red: `kernel::appproto::a_name_of_more_than_255_bytes_is_refused_however_much_room_there_is` |
| `dns-name` | the end is where the *last* pointer was | red: `kernel::appproto::an_alias_is_followed_through_pointers_in_the_name_and_in_the_data` |
| `copy-from-user` | no check that the program may read | red: `kernel::files::tests::bad_calls_get_an_error_and_change_nothing` |
| `copy-from-user` | copies without opening the door | red: `kernel::appproto::a_hundred_web_pages_one_after_the_other_lose_no_frame_no_socket_and_no_heap` |
| `shootdown` | not the CPU it runs on... skips CPU 0 | red: `kernel::demand::tests::the_heap_is_data_not_code` |
| `shootdown` | only CPU 0 | red: `kernel::demand::tests::pages_given_back_are_gone_for_good` |
| `shootdown` | no counting of shootdowns | red: `kernel::tlb::tests::every_shootdown_is_counted_and_asking_for_no_pages_is_not_one` |
| `damage` | the empty message is not made | red: `kernel::chaos::tests::the_damage_makes_what_it_says` |
| `damage` | bytes are not set to 0xFF | red: `kernel::chaos::tests::the_damage_makes_what_it_says` |

What this says, and what not:
- **4 wrong versions still pass all tests** – `sleep` (`hlt` against a loop), `kick-idle-cpu` (two versions) and the clean xmm registers of `fpu-init`. For these exercises "the tests are green" does *not* mean that the function is right: read the contract. I did not close them because that would not be a test but a change of the chapter's code (a counter in the interrupt handler, a way to dirty the registers before the first boot).
- **8 green ones are no gaps** (the table says why for each) – except that "no difference" is my reading of the code, not something I proved, and for `frame-alloc` I say so.
- **Red is not the same as red for the right reason.** The table names the first red test; for some versions that test is far from the function (the harness stops at the first failure). Some red results can be a hang that the 120 s limit ended (`dns-name` with the pointer to itself is one of them – a loop that never ends is a failure too, but not a nice one).
- **The new tests were written by the same person who wrote the wrong versions**, and each was shown to catch the one version it was written for. That is not a proof that they catch other wrong versions of the same function. 82 wrong versions of my own choice are a sample; nobody else has tried to find a version that passes.
