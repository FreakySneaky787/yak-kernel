# Exercises

Nine exercises, one function each. **The idea:** the chapter's code is complete and its tests are green. An exercise takes **one function out** (its body becomes
`todo!()`), the chapter's own tests go red, and you write the function again until they are green. Nothing new has to be built: the tests that prove the
function right are the ones you have already met in the chapter.

**What this is not, and what it can and cannot show.**
- The solution is the chapter's own code: look at it only after you tried. There is no other reference solution.
- "The tests are green" shows that your function does what **these tests** ask. If a test is missing, a wrong function can pass – chapter 36 is about exactly that
  – so read the contract below, not only the test names.
- Nine exercises cover nine of the 36 chapters, and they are all *re-implementations*. Nothing here asks you to design something, to add a feature, or to find a bug;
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

### The lowest free frame
`frame-alloc` – chapter [8](course/08-frames.md), `kernel/src/pmm.rs`, `FrameBitmap::alloc`.
Give the **lowest** free frame as `Some(PhysAddr(frame * PAGE_SIZE))`, mark it used, and count it (`free_frames` one less); `None` when there is none. The bitmap has one bit per frame
(1 = used) and only `frame_count` frames exist: the bits after the last frame must never be handed out. `next_word` is an optimisation (the first word that can have a free
bit); you may leave it alone – `free` lowers it when it must.

### Which entry in which table
`table-indices` – chapter [9](course/09-paging.md), `kernel/src/paging.rs`, `indices`.
For a virtual address give the entry numbers in the four tables, PML4 first: each is 9 bits, from bit 39, 30, 21 and 12 up.

### From keyboard bytes to keys
`scancodes` – chapter [7](course/07-keyboard.md), `kernel/src/scancode.rs`, `Decoder::feed`.
One byte from a PS/2 keyboard in, `Some(Key)` out when a key that types something was *pressed* (a character, Enter, Backspace), `None` otherwise. A release has bit 7 set. Shift (left and
right) is held while the key is down; Caps Lock toggles on each press and changes letters only; the bytes `0xE0` and `0xE1` are prefixes: the byte after them is not a key we know and is swallowed.
The helper `character` is given.

### An 8.3 name as text
`short-name` – chapter [17](course/17-fat32.md), `kernel/src/fat32.rs`, `short_name`.
`raw` has 11 bytes, 8 of name and 3 of extension, both padded with spaces: `"HELLO   TXT"` is `"HELLO.TXT"`. The trailing spaces go; the dot is there only if the extension is not empty. The two
bits `LOWER_CASE_BASE` and `LOWER_CASE_EXT` of `case` say that the name, and the extension, are shown in lower case.

### The Internet checksum
`internet-checksum` – chapter [30](course/30-network.md), `kernel/src/net.rs`, `checksum`.
RFC 1071: the ones' complement of the ones' complement sum of the data taken as 16-bit big-endian numbers; an odd last byte counts as the high byte of a last number. What overflows 16 bits is added to the bottom again
(*end-around carry*). The checksum of a block that has its own checksum in it is 0.

### "10.0.2.2" as four bytes
`parse-ip` – chapter [30](course/30-network.md), `kernel/src/net.rs`, `parse_ip`.
`Some([10, 0, 2, 2])` – and `None` unless the text is *exactly* four decimal numbers from 0 to 255 with one dot between each (no sign, no spaces, no empty part, no more than three digits).

### Is a sequence number before another?
`sequence-before` – chapter [32](course/32-tcp.md), `kernel/src/tcp.rs`, `before`.
TCP sequence numbers wrap around at 2³². `before(a, b)` is true if `a` comes before `b` *in the shorter way round*: `b - a`, taken as a signed 32-bit number, is positive. Two lines.

### A DNS name with pointers
`dns-name` – chapter [33](course/33-dhcp-dns-http.md), `user/src/dns.rs`, `read_name`.
Reads the name that starts at `start` in `message` as text with dots into `text`, and returns `(where the name ends where it starts, how many bytes of text)`: after the zero byte, or after the first pointer. A label has a length byte (0–63), then that many
bytes. A byte whose top two bits are `11` and the next byte are a *pointer* to an earlier place; **only backwards** (a pointer forwards, or to itself, could go round for ever: `Malformed`). `01` and `10` are no labels (`Malformed`).
`Truncated` if the message ends inside the name, `NoRoom` if `text` is too small, `Malformed` if the name is longer than `MAX_NAME`.

### Every damage of a message
`damage` – chapter [36](course/36-failure.md), `kernel/src/chaos.rs`, `for_each_damage`.
Call `f` with `golden` damaged in every way: cut off after 0, 1, …, len−1 bytes; each single bit flipped; each byte set to `0x00` and to `0xFF` (not when it already is). Return how many versions you made.

## What the checks saw
`scripts/exercise.py check`, run on 2026-12-23 on the machine where the chapters were written (QEMU TCG): in every one of the nine the stub made the chapter's `cargo test` red with the stub's panic, and the original body made it green again.
The test that is red *first* is shown, because the test harness stops at the first failure – it is not the only one that would go red, and it is not always the test of the chapter that the function belongs to (a function that the whole kernel uses is first noticed by whichever test comes first in alphabetical order):

| exercise | chapter | first red test with the stub |
|---|---|---|
| `frame-alloc` | 8 | `kernel::pmm::tests::a_zeroed_frame_is_zero` |
| `table-indices` | 9 | `kernel::paging::tests::a_mapped_frame_appears_at_its_new_address` |
| `scancodes` | 7 | `kernel::keyboard::tests::bytes_in_the_buffer_become_keys` |
| `short-name` | 17 | `kernel::fat32::tests::a_big_file_follows_its_chain` |
| `internet-checksum` | 30 | `kernel::net::tests::a_packet_that_is_no_good_is_refused_for_the_right_reason` |
| `parse-ip` | 30 | `kernel::net::tests::a_ping_to_an_address_nobody_has_finds_no_route` |
| `sequence-before` | 32 | `kernel::net::tests::a_connection_to_the_gateway_goes_out_in_frames_with_the_bytes_of_rfc_9293_and_791` |
| `dns-name` | 33 | `kernel::appproto::a_message_that_is_not_the_answer_to_our_question_is_not_taken` |
| `damage` | 36 | `kernel::appproto::no_damaged_dns_response_makes_the_parser_panic_or_lie` |

**Do the tests catch the usual mistakes?** For three typical wrong versions I put them in place of the original (in a temporary copy, same method) and ran the chapter's tests; all three were red, at the test that names the mistake:

| wrong version | first red test |
|---|---|
| `before(a, b)` is `a < b` (no wrap-around) | `tcp::tests::sequence_numbers_compare_across_the_wrap_at_two_to_the_32` |
| `checksum` without the end-around carry | `net::tests::an_echo_message_has_the_right_bytes_and_is_read_back` |
| `checksum` with an odd last byte as the *low* byte | `net::tests::the_checksum_is_the_one_of_rfc_1071` |

That is three mistakes of my choosing in two of the nine exercises – not a measure of how well the tests of the other seven catch a wrong function. An exercise of which you doubt that a wrong answer would be red: write the wrong answer and see.
