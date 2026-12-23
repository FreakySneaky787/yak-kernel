# 36 – Testing how a kernel fails

**Goal:** the tests of chapters 1–35 ask what happens when things work. This chapter asks what happens when they do not – with faults that are *put in on purpose*, messages that are *damaged on purpose*, a wire that *loses* on purpose, and a script that breaks one line of the kernel at a time to see whether any test notices – and looks back at all the counter-checks of the course.
**You end up with:** `inject.rs` (the *n*-th frame allocation fails, once) and a way to run an operation with a failure at **every** point; `chaos.rs` and tests next to the parsers that give every message of the course every damage a wire can do (cut off after each byte, each bit flipped, each byte set to 0 and 255); a TCP session through a wire that loses – or damages – **each** segment in turn; `mutate.py` with `mutations.json` (`make mutate`) – and the three things the tests found in the kernel and in themselves.
**Code:** [`course/36-failure/`](https://github.com/FreakySneaky787/yak-kernel/tree/main/course/36-failure)
(chapter 35 plus `kernel/src/inject.rs`, `kernel/src/chaos.rs`, `mutate.py`, `mutations.json`; `pmm.rs`, `task.rs`, `user.rs`, `thread.rs`, `tcp.rs`, `net.rs`, `appproto.rs`, `user/src/http.rs`, `run-qemu.sh`, the Makefile grow or change; and in the repository `scripts/counterchecks.py`)
**What changed:** `diff -ru course/35-memory-reclaim course/36-failure` (in the repository) shows every line this chapter adds.

## Background: the code that runs the first time when it matters
**Where this comes from.** What I could read in a source is marked with it: the Linux kernel at tag v6.12, `Documentation/fault-injection/fault-injection.rst`, and RFC 9110 (`rfc-editor.org`, section 15 on status codes), both read in the sandbox; RFC 1071 (the Internet checksum) is used as in chapter 30. What I know from memory is marked *own knowledge*. **I did not read a text about mutation testing** – what I say about the method is what the script below does, not what the literature calls it.

A kernel is mostly written for the case in which things work. The code for the other case – "there was no frame left", "the packet is broken", "the other side never answers" – runs almost never, so when it runs for the first time it is the first time it runs at all, in the worst moment, and nobody has looked at it. The tests of the earlier chapters check a few of these paths (a full table, a wrong checksum, a timeout); they are the paths I *thought of*. This chapter has two methods that do not depend on what I thought of:

1. **Make the call fail, at every point.** Linux's fault injection framework has capabilities such as `failslab` and `fail_page_alloc`, and a file `/proc/self/task/<tid>/fail-nth`: "Write to this file of integer N makes N-th call in the task fail." – "This feature is intended for systematic testing of faults in a single system call", and its example "systematically faults 0-th, 1-st, 2-nd and so on capabilities in the socketpair() system call" (all from `fault-injection.rst`). That is the method here: run the operation with its first allocation failing, then its second, until a run in which nothing had to fail. Each run must end cleanly and must leave the free frames as it found them. Linux can also filter by task (`task-filter`) and fail at random (`probability`, `interval`); this kernel has neither: one counter, global, once.
2. **Damage the input, at every position.** A good message is cut off after each byte, each bit is flipped, each byte is set to 0 and to 255 – a few thousand damaged versions of one message – and each is given to the parser. None may panic, and where the format has a checksum, **one flipped bit must always be found**: the Internet checksum of RFC 1071 is a sum, and a single bit changes the sum by a power of two, which is never 0 modulo 65535 (own knowledge – the tests below *check* it for every bit of the messages they use).

**What this chapter does not do** – the honest list first: the frames of the **heap** cannot be made to fail (a failed `Box::new` is a panic in Rust, so the test would test the panic, not the code – `inject.rs` fails only `pmm::alloc_frame_zeroed`, which page tables, mapped pages, stacks and demand paging use); **disk errors** are not injected (no failing sector, so a half-written file system is not tested – chapter 19's tests only check what a *good* disk does); **timeouts** are not injected either – what is tested is the *lost segment* that causes one, in TCP; the damage is *single* (one cut, one bit, one byte), not every pair; there is **no fuzzer** that evolves inputs by what code they reach; the mutations are chosen by me, not generated – so the score below says what *these* mutations show, not how good the tests are in general.

## Step 1: a failure at every point
```rust,file=kernel/src/inject.rs
pub fn frame_fails() -> bool {
    let countdown = COUNTDOWN.load(Ordering::Relaxed);
    if countdown == 0 {
        return false;
    }
    SEEN.fetch_add(1, Ordering::Relaxed);
    if COUNTDOWN
        .compare_exchange(countdown, countdown - 1, Ordering::SeqCst, Ordering::Relaxed)
        .is_err()
    {
        return false; // another CPU got there first: it counted this one
    }
    if countdown == 1 {
        FIRED.store(1, Ordering::SeqCst);
        return true;
    }
    false
}
```
```rust,file=kernel/src/inject.rs
pub fn fail_nth_frame(n: u64) {
    assert!(n >= 1);
    FIRED.store(0, Ordering::SeqCst);
    SEEN.store(0, Ordering::SeqCst);
    COUNTDOWN.store(n, Ordering::SeqCst);
}
```
```rust,file=kernel/src/inject.rs
pub fn for_each_failure_point(name: &str, mut operation: impl FnMut()) -> u64 {
    use crate::pmm;
    for n in 1..=10_000u64 {
        let before = pmm::free_frames();
        fail_nth_frame(n);
        operation();
        let fired = disarm();
        let after = pmm::free_frames();
        assert_eq!(
            after,
            before,
            "{}: with the zeroed frame number {} failing, {} frames were lost (negative: given back twice)",
            name,
            n,
            before as i64 - after as i64
        );
        if !fired {
            return n - 1;
        }
    }
    panic!("{}: more than 10 000 failure points - an endless operation?", name);
}
```

`pmm::alloc_frame_zeroed` asks `inject::frame_fails()` first (one atomic load when nothing is armed). Not a lock, not an allocation: it may run anywhere `alloc_frame_zeroed` runs. A countdown that two CPUs decrement at once is settled by `compare_exchange`: the loser does not fail and does not count.

**What it is used for.** Two operations and three programs, each run with every failure point. First the operations:
```rust,file=kernel/src/chaos.rs
    fn a_stack_that_fails_in_the_middle_gives_everything_back() {
        let points = inject::for_each_failure_point("stack::alloc(8)", || {
            if let Ok(stack) = stack::alloc(8) {
                stack::free(stack);
            }
            stack::settle();
        });
        assert_eq!(
            points, 8,
            "eight pages, eight frames - and the page tables of the area exist already (`prepare`)"
        );
    }
```
```rust,file=kernel/src/chaos.rs
    fn an_address_space_that_fails_in_the_middle_gives_everything_back() {
        let points = inject::for_each_failure_point("address space", || {
            let Some(mut space) = AddressSpace::new() else {
                return;
            };
            // three pages far from each other: each needs a PDPT-PD-PT chain of its own
            for address in [0x40_0000u64, 0x80_0000_0000, 0x7000_0000_0000] {
                if space.map_fresh(address, Flags::USER_DATA).is_err() {
                    return; // the space is dropped here: what was mapped so far must go back
                }
            }
        });
        // PML4, then 3 pages + (PDPT, PD, PT) for the first, the others share the PML4 entry or not: at least 10 points
        assert!(points >= 10, "{} failure points", points);
    }
```
and the three programs `hello`, `heap` and `stackguard` started with the *n*-th frame failing (the helper `program_under_failure` allows only the ends that are right for the program – `Code(42)`, `Killed("page fault")`, `Err(Memory)` – and a run that ends otherwise stops the test with the name of the program):
```rust,file=kernel/src/chaos.rs
    fn program_under_failure(name: &str, allowed: impl Fn(&Result<Exit, SpawnError>) -> bool) -> u64 {
        let path = alloc::format!("/bin/{}", name);
        let image = fs::FS.lock().as_mut().unwrap().read_file(&path).unwrap();
        // the frames a clean run takes are the failure points
        inject::for_each_failure_point(&path, || {
            let result = user::spawn(&image).map(|program| program.join());
            let result = match result {
                Ok(exit) => Ok(exit),
                Err(error) => Err(error),
            };
            assert!(allowed(&result), "{}: an unexpected end: {:?}", path, result);
        })
    }
```

## What this found, first: a panic
The test of `stackguard` – a program that asks for a stack and a thread – **stopped the kernel** in its first run:
```text
Error: panicked at src/task.rs:347:43:
frames for a thread stack: OutOfFrames
```
`task::new_thread` made the kernel stack of a new thread with `stack::alloc(STACK_PAGES).expect("frames for a thread stack")`. A program that starts another thread (`thread_create`, chapter 29), or a program that is started (chapter 21: the program runs on a thread of the kernel), when there are no 8 frames for its kernel stack: the *kernel* panics. A program must not be able to do that – *not even by being unlucky*. (The `expect` is from chapter 13, when only the kernel started threads, and it was right there: a kernel that cannot make its own thread has a problem it cannot solve.) The fix is where the error belongs: `try_spawn_in` returns it, `user::spawn_with` turns it into `SpawnError::Memory` and `thread::create` into `-ENOMEM`; `spawn_in` – for the kernel's own threads – keeps the `expect`.
```rust,file=kernel/src/task.rs
pub fn try_spawn_in(name: &'static str, cr3: PhysAddr, entry: impl FnOnce() + Send + 'static) -> Result<Id, MapError> {
    reap();
    let thread = new_thread(name, cr3, entry)?;
    Ok(without_interrupts(|| {
        let mut guard = SCHEDULER.lock();
        let scheduler = guard.as_mut().expect("task::init ran");
        let id = scheduler.next_id;
        scheduler.next_id += 1;
        scheduler.threads.insert(id, thread);
        scheduler.ready.push_back(id);
        scheduler.kick_idle_cpu();
        id
    }))
}
```

Counter-check M10 below puts the `expect` back: the test goes red with the panic above. Nothing else changed in chapters 13–35: this is a **fix in chapter 36's copy** of the kernel, and `docs/BUGS.md` has the entry (#38). The status of Step 2 is #39.

## Step 2: damaged messages
```rust,file=kernel/src/chaos.rs
pub fn for_each_damage(golden: &[u8], mut f: impl FnMut(&[u8])) -> usize {
    let mut count = 0;
    for length in 0..golden.len() {
        f(&golden[..length]);
        count += 1;
    }
    let mut copy = golden.to_vec();
    for at in 0..golden.len() {
        for bit in 0..8 {
            copy[at] ^= 1 << bit;
            f(&copy);
            copy[at] ^= 1 << bit;
            count += 1;
        }
        for value in [0x00u8, 0xFF] {
            let old = copy[at];
            if old != value {
                copy[at] = value;
                f(&copy);
                count += 1;
                copy[at] = old;
            }
        }
    }
    count
}
```

A message of 100 bytes gives 100 cuts, 800 bit flips and about 200 settings – 1100 damaged versions. What is asked of the parsers:
- **no panic** – for every parser of the course: Ethernet, ARP, IPv4, ICMP echo, UDP, TCP (`chaos.rs`), DHCP (the four messages of `testdata/`), DNS (every response of the vectors of chapter 33, three questions each) and the HTTP head (`appproto.rs`);
- **one flipped bit is always found** where there is a checksum: `an_ipv4_header_with_one_bit_flipped_is_never_accepted` (160 flips), `an_echo_message_…`, `a_datagram_…` (with the one exception the *format* has: a UDP checksum that *becomes* 0 means "none made", RFC 768), `a_tcp_segment_…`;
- the same through the **whole stack**: `a_datagram_with_one_bit_flipped_anywhere_in_the_ip_packet_never_reaches_the_socket` and `a_tcp_segment_with_one_bit_flipped_anywhere_in_the_ip_packet_gets_no_answer` (every bit of the IP packet; the Ethernet header is left out, because a frame for another MAC address is thrown away for another reason, and so is the padding of a short frame, which no checksum covers), and `the_stack_survives_every_damage_of_every_kind_of_frame` (an echo request, an ARP request, a datagram, a SYN – each damaged in every way, handed to one stack).

## What this found, second: a status that is no status
`no_damaged_http_head_makes_the_parser_panic_or_lie` damages four response heads and asks, for every one the parser *accepts*, that its status is a status. It failed in the first run:
```text
Error: panicked at src/appproto.rs:790:17:
status 0
```
`parse_head` read three digits and took them: `HTTP/1.0 000 X` was a response with the status 0. RFC 9110 section 15: "All valid status codes are within the range of 100 to 599, inclusive", and "Values outside the range 100..599 are invalid. […] A client that receives a response with an invalid status code SHOULD process the response as if it had a 5xx (Server Error) status code." This client **refuses** such a head (`BadStatusLine`) instead of treating it as a 5xx – a decision of mine: a server that sends a status the protocol does not have is broken, and nothing after it can be trusted. The check is one line; the test of it, `a_status_outside_100_to_599_is_refused`, tries 000, 001, 099, 600 and 999 – and 100, 200, 404 and 599.
```rust,file=user/src/http.rs
    if !(100..=599).contains(&status) {
        return Err(HttpError::BadStatusLine);
    }
```

## Step 3: a wire that loses
The test harness of the TCP tests (chapter 32) has two `TcpTable`s and a wire between them that can lose a segment. It learns to **damage** one too (`damage: Some((n, byte, mask))`: the *n*-th segment arrives with `mask` xor-ed into `byte`), and a whole session is written once:
```rust,file=kernel/src/tcp.rs
    fn session(lose: Option<usize>, damage: Option<(usize, usize, u8)>) -> Session {
        let (up, down) = (up(), down());
        let mut pair = Pair::new();
        let mut number = 0usize;
        pair.lose = Box::new(move |_| {
            number += 1;
            lose == Some(number - 1)
        });
        pair.damage = damage;
        let listener = pair.b.open().unwrap();
        pair.b.bind(listener, 7).unwrap();
        pair.b.listen(listener, 4).unwrap();
        let client = pair.a.open().unwrap();
        pair.a.connect(client, A, (B, 7), 0).unwrap();
        pair.deliver();
        let (mut server, mut sent_up, mut sent_down) = (None, 0, 0);
        let (mut at_b, mut at_a) = (Vec::new(), Vec::new());
        let (mut a_closed, mut b_closed) = (false, false);
        let mut done_at = None;
        for step in 0..600u64 {
            let now = step * 500;
            pair.at(now);
            if server.is_none() {
                server = pair.b.accept(listener).ok().flatten();
            }
            if pair.a.established(client) == Ok(true) && sent_up < up.len() {
                if let Ok(count) = pair.a.write(client, &up[sent_up..], now) {
                    sent_up += count;
                }
            }
            if let Some(server) = server {
                if sent_down < down.len() {
                    if let Ok(count) = pair.b.write(server, &down[sent_down..], now) {
                        sent_down += count;
                    }
                }
                at_b.extend(read_all(&mut pair.b, server));
            }
            at_a.extend(read_all(&mut pair.a, client));
            if sent_up == up.len() && !a_closed {
                a_closed = pair.a.shutdown_write(client, now).is_ok();
            }
            if let Some(server) = server {
                if sent_down == down.len() && at_b.len() == up.len() && !b_closed {
                    b_closed = pair.b.shutdown_write(server, now).is_ok();
                }
            }
            pair.deliver();
            // what came with this last delivery is read before the session is called done
            if let Some(server) = server {
                at_b.extend(read_all(&mut pair.b, server));
            }
            at_a.extend(read_all(&mut pair.a, client));
            let states = (pair.a.state(client), server.and_then(|s| pair.b.state(s)));
            if matches!(states.0, Some(State::TimeWait) | Some(State::Closed)) && states.1 == Some(State::Closed) {
                done_at = Some(now);
                break;
            }
        }
        let states = (pair.a.state(client), server.and_then(|s| pair.b.state(s)));
        Session {
            at_b,
            at_a,
            states,
            segments: pair.log.len(),
            done_at,
            hit: pair.damage_hit,
        }
    }
```

`session` makes A connect to B, write 3000 bytes, B write 1200, both close – and says what each side *read*, in which states they ended, and after how long. Time moves in steps of half a second. Three tests:
- `a_clean_session_moves_all_the_bytes_and_closes` (the reference: 16 segments);
- `whichever_single_segment_the_wire_loses_the_session_still_moves_all_the_bytes_and_closes`: for **every** segment *n* of the session, a session in which exactly the *n*-th is lost; each ends with all 3000 and all 1200 bytes, in the right order, and both sides done (TIME-WAIT/CLOSED);
- `whichever_byte_of_whichever_segment_the_wire_flips_…`: every one of the 16 segments, every one of its first 28 bytes and every 211th byte after that, with two masks (`0x01`, `0x80`): **1120 sessions, of which 762 really had a byte of a segment flipped** (the test counts it: a position beyond the end of a short segment – an ACK has 20 bytes – damages nothing, and that session is a clean one; my first count said "1120 damaged", and the check `hits > 700` came from the number the first run printed). The damaged segment fails its checksum, is counted and thrown away – which for the sender is a loss – and the retransmission has to repair it.

**Result: all of them pass; the first run of the second test failed, and the fault was in *my test*.** `session` looked at the states to decide that it was done *before* it read what the last delivery had brought – so a session whose last delivery brought the data and the end of the connection together was "done" with A having read nothing ("got 0 bytes"). The log of the segments showed it (`ack: 6201` in the last line of the log: A had acknowledged all 1200 bytes of B – they had arrived, A had only not *read* them yet) – I found it with a debug print in the test, and removed it. The fix: read both sides again after the last delivery, then decide. **No bug of TCP was found by this** – and that is a result, to be read as: *for these three transfers, with one fault in each, the retransmission of chapter 32 is right*. It does not say that two faults at once, a lost *FIN* during a lost *ACK*, a reordered pair, a duplicate or a window of zero are right; chapter 32 tests some of those singly.

## Step 4: the mutation script
Counter-checks – "break a line on purpose and see that a test goes red" – have been done by hand since chapter 15, one at a time, with a script of mine (`mutate.py` in the scratchpad of the session). This chapter makes the script part of the course:
```text,file=mutate.py
def verdict(out, code):
    if "All tests passed" in out and code == 0:
        return "GREEN", ""
    if re.search(r"^error(\[E\d+\])?:", out, re.M) and "could not compile" in out:
        first = re.search(r"^error(\[E\d+\])?: .*", out, re.M)
        return "BUILD", first.group(0)[:120] if first else ""
    if "timeout after" in out or code == 124:
        last = [l for l in out.splitlines() if " ... " in l][-1:]
        return "HANG", (last[0].split(" ... ")[0] if last else "")[:120]
    # the name of the test that was running is the last "name ... " that comes before the panic (a test may print a lot after its name)
    why = re.search(r"^Error: panicked at (.*)\n(.*)", out, re.M)
    before = out[: why.start()] if why else out
    names = re.findall(r"^(\S+::\S+) \.\.\. ", before, re.M)
    name = names[-1] if names else "?"
    return "RED", name + (" - " + why.group(2)[:100] if why else "")
```
```text,file=mutate.py
def main():
    if len(sys.argv) < 2:
        sys.exit(__doc__)
    mutations = json.load(open(sys.argv[1], encoding="utf-8"))
    only = set(sys.argv[2:])
    for path in (m["file"] for m in mutations):
        if os.path.exists(os.path.join(HERE, path + ".orig")):
            sys.exit(f"{path}.orig exists: an earlier run did not finish - put the file back by hand first")
    report = []
    for m in mutations:
        if only and m["id"] not in only:
            continue
        path = os.path.join(HERE, m["file"])
        source = open(path, encoding="utf-8").read()
        if source.count(m["old"]) != 1:
            sys.exit(f"{m['id']}: `old` occurs {source.count(m['old'])} times in {m['file']}, not once")
        shutil.copy(path, path + ".orig")
        try:
            open(path, "w", encoding="utf-8").write(source.replace(m["old"], m["new"]))
            out, code, seconds = run_tests()
        finally:
            shutil.move(path + ".orig", path)
            os.utime(path)
        kind, detail = verdict(out, code)
        report.append({"id": m["id"], "file": m["file"], "result": kind, "detail": detail, "why": m.get("why", ""), "seconds": round(seconds)})
        print(f"{m['id']:>4} {kind:5} {detail}  [{round(seconds)} s]", flush=True)
    killed = sum(r["result"] in ("RED", "HANG") for r in report)
    survived = sum(r["result"] == "GREEN" for r in report)
    invalid = sum(r["result"] == "BUILD" for r in report)
    os.makedirs(os.path.join(HERE, "build"), exist_ok=True)
    json.dump(report, open(os.path.join(HERE, "build", "mutation-report.json"), "w"), indent=1)
    print(f"killed {killed}, survived {survived}, invalid {invalid}" + (f", score {killed / (killed + survived):.0%}" if killed + survived else ""))
```

`mutations.json` is a list of `{id, file, old, new, why}`. The script checks that `old` occurs **exactly once** (a mutation that does not apply is an error in the list, not a result), replaces it, runs the real `cargo test` with a time limit, **puts the file back whatever happens** (a `finally`, and a `touch`, because cargo goes by the modification time – a restored file with the old time would not be rebuilt: that was the "stale build" of chapter 31's notes), and says what it saw: **RED** (a test failed – the first one, because the harness stops there), **HANG** (a test did not end: also a kill), **BUILD** (does not compile: the mutation is invalid and does not count) or **GREEN** (every test passed: the mutation *survived*). The score is killed / (killed + survived).

**The list** has 18 mutations of the code of chapters 31–36 – the lines whose absence I think matters most, not a random sample, **and one on purpose that I know to survive** (M16: chapter 34's counter-check N). Between 4 and 86 seconds a mutation (a mutation that is killed early stops early; the harness stops at the first red test) – the 18 took about 9 minutes of test time: `make mutate`.

| | what I broke | what went red |
|---|---|---|
| M1 | The IPv4 header checksum is not checked (`net.rs`) | `chaos::an_ipv4_header_with_one_bit_flipped_is_never_accepted`: bit 1 of byte 0 of the header flipped, and the packet is accepted |
| M2 | The UDP checksum is not checked (`udp.rs`) | `chaos::a_datagram_with_one_bit_flipped_is_never_delivered_as_it_was`: bit 0 of byte 0 flipped, and the datagram is accepted |
| M3 | The TCP checksum is not checked (`tcp.rs`) | `chaos::a_tcp_segment_with_one_bit_flipped_is_never_accepted`: bit 0 of byte 0 flipped, and the segment is accepted |
| M4 | A segment that was not acknowledged is never sent again (`tcp.rs`) | `net::a_segment_with_a_wrong_checksum_is_counted_and_thrown_away_and_one_for_nobody_gets_a_rst`: called Result::unwrap() on an Err value: NotIpv4 |
| M5 | The shootdown sends nothing (`tlb.rs`) | `demand::the_first_touch_of_a_page_maps_it_zeroed`: EXCEPTION: PAGE FAULT at address 0x0000000000000000 |
| M6 | Stack addresses are never reused (`stack.rs`) | `stack::a_stack_given_back_and_settled_comes_back_with_the_same_addresses_and_fresh_frames`: assertion left == right failed: the same stack |
| M7 | Emptied page tables are not given back (`paging.rs`) | `paging::releasing_a_range_gives_back_the_pages_and_the_tables_they_leave_empty`: assertion left == right failed: 4 pages and 4 page tables are back, the PD stays |
| M8 | The kernel never opens the SMAP door (`uaccess.rs`) | `appproto::a_hundred_web_pages_one_after_the_other_lose_no_frame_no_socket_and_no_heap`: EXCEPTION: PAGE FAULT at address 0x00007ffffffef580 |
| M9 | A status outside 100..599 is accepted (`user/src/http.rs`) | `appproto::a_status_outside_100_to_599_is_refused`: assertion left == right failed: 000 |
| M10 | A thread without a frame for its stack is a panic again (`task.rs`) | `chaos::a_program_that_asks_for_a_stack_and_a_thread_is_told_no_when_there_is_no_frame`: frames for a thread stack: OutOfFrames |
| M11 | The injected failure is announced but does not happen (`inject.rs`) | `chaos::the_injection_counts_and_fires_exactly_once`: the third call is the one that fails |
| M12 | A stack that fails half way keeps the pages it made (`stack.rs`) | `chaos::a_program_that_asks_for_a_stack_and_a_thread_is_told_no_when_there_is_no_frame`: assertion left == right failed: /bin/stackguard: with the zeroed frame number 14 failing, 1 frames |
| M13 | Stacks that were given back are never settled (`task.rs`) | `appproto::a_hundred_web_pages_one_after_the_other_lose_no_frame_no_socket_and_no_heap`: assertion left == right failed: no frame lost in 100 programs |
| M14 | Brk gives nothing back (`demand.rs`) | `demand::pages_given_back_are_gone_for_good`: assertion left == right failed |
| M15 | A stack can be freed twice (`thread.rs`) | `user::stacks_asked_for_and_given_back_come_back_at_the_same_address_zeroed`: assertion left == right failed |
| M16 | The default state of a new thread keeps what the registers held (chapter 34's counter-check N: nothing went red then) (`fpu.rs`) | **nothing went red.** Every one of the 436 tests passes. |
| M17 | A shootdown of many pages flushes page by page, however many (`tlb.rs`) | `tlb::a_shootdown_of_many_pages_flushes_everything_and_of_none_does_nothing`: assertion left == right failed: CPU 1: a full flush forgets this page too |
| M18 | The frame allocator does not ask the injection (`pmm.rs`) | `chaos::a_program_that_asks_for_a_stack_and_a_thread_is_told_no_when_there_is_no_frame`: 0 failure points |

**What this shows and what it does not.** **17 of 18 were killed, one survived: 94 %** – a number about *these* mutations, which I chose *after* writing the tests that kill most of them (M9–M12 and M18 are mutations of the code that this chapter changed, for the tests that this chapter wrote – they cannot fail to be killed, and the score without them is 12 of 13 = 92 %, no better a statement). What deserves more attention than the score:
- **The survivor is M16**, chapter 34's counter-check N, put on the list *on purpose*: the script must be able to say GREEN, and it does. The line keeps nothing from the registers on this machine, because the registers are zero at boot; on a CPU or boot loader that leaves something in them, it would matter, and I cannot test that here.
- **The first red test is the first in alphabetical order, not the one that was written for the line.** M4 (a segment is never sent again) is first noticed by a test in `net` about a wrong checksum – `kernel::net` comes before `kernel::tcp`, and the harness stops at the first failure; the tests of the retransmission in `tcp.rs` may well be red as well, I do not know. M5, M13 and M8 are noticed by tests whose names have nothing to do with the line – which is what an invariant test (no frame lost; no crash) is for, and also why a name in this table does not say *which test is responsible*.
- **Chapter 36's new tests were not needed for M1–M3.** I ran the same three mutations against the unchanged tests of chapter 35: M1, M2 and M3 are red there too (`a_packet_that_is_no_good_is_refused_for_the_right_reason`, `a_datagram_for_nobody_or_with_a_wrong_checksum_is_thrown_away_and_counted`, `a_segment_with_a_wrong_checksum_is_counted_and_thrown_away_and_one_for_nobody_gets_a_rst`). **So the bit-flip tests are a second, wider net under a hole that was already covered – they check every bit, the old tests check the cases I thought of – and this list does not contain a mutation that only they catch.** Finding one (a checksum that covers *almost* everything) is Experiment 1.

## Looking back: what all the counter-checks showed
Since chapter 30 the pages list their counter-checks as a table (`| | what I broke | what went red |`); the pages before that describe them in prose. `scripts/counterchecks.py` reads the tables – only the tables, it does not guess at prose – and counts them:

```text
| chapter | rows | killed | hang | survived at first (then killed) | survived for good | not a mutation |
|---|---|---|---|---|---|---|
| 30 | 7 | 7 | 0 | 0 | 0 | 0 |
| 31 | 10 | 8 | 1 | 0 | 1 | 0 |
| 32 | 16 | 14 | 1 | 1 | 0 | 0 |
| 33 | 13 | 11 | 1 | 1 | 0 | 0 |
| 34 | 14 | 12 | 0 | 0 | 1 | 1 |
| 35 | 11 | 9 | 2 | 0 | 0 | 0 |
| 36 | 18 | 17 | 0 | 0 | 1 | 0 |
| all | 89 | 78 | 5 | 2 | 3 | 1 |

pages without such a table (prose only, not counted): 01, 02, 03, 04, 05, 06, 07, 08, 09, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21, 22, 23, 24, 25, 26, 27, 28, 29
of 88 rows that are mutations: 83 killed at once, 2 survived first and were killed after a test was added, 3 survived for good (94% killed at once)
```
(Run on the pages as they are with this chapter's table in them: 7 chapters, 89 rows.)

The words that sort a row ("the test hangs", "nothing went red – the first time") are read by the script as text; it counts, it does not judge. Of the rows:
- **the three that survived for good**: two are real findings about the *tests*, not about the kernel – chapter 31's F (a length check that exists twice – in the system call and in the function below – so removing one changes nothing a test can see: a redundancy, and a defence) and chapter 34's N (a line that matters on a CPU or a boot loader that leaves something in the registers, and on this machine does not) – and the third is this chapter's M16, which is chapter 34's N *again, on purpose*: a list in which nothing can be GREEN would show nothing;
- **the two that survived at first** (32 K, 33 A) are the ones that taught the most: each showed a *missing test*, which was then written and went red;
- **the hangs** are rows in which a test did not fail but never ended – a stream that is closed and does not end, a loop in a DNS name – a kind of failure that a test without a time limit cannot show; the harness has had one since chapter 2 (30 seconds then);
- **what is not in the count:** the prose chapters (1–29), and anything that was never tried. A table with only red rows has one more reading than "the tests are good": I *chose* the lines. **A counter-check I would not have thought of is the kind this chapter's methods exist for** – and they found two things in the kernel (the panic of Step 1, the status 0 of Step 2) that none of the 70 mutations in the tables before this chapter had pointed at. (The two are not *comparable* with the mutations: a mutation tests the tests, an injection tests the kernel. It is only fair to say that the kernel had the flaws while 35 chapters of counter-checks were being passed.)

## The tests
`make test` runs 436 tests in the kernel (chapter 35: 414). New: 13 in `chaos.rs`, 3 in `tcp.rs`, 3 in `net.rs`, 3 in `appproto.rs`. The test timeout of `run-qemu.sh` is 180 seconds now (90 since chapter 32): the suite takes 82 to 95 seconds (three runs I timed) – **that is around the old limit**, and the first, bigger version of the TCP damage test (about 3400 sessions) made one run end with `timeout after 90s – a test hangs?` in a test that did not hang. `run-qemu.sh` puts `timeout --foreground` around the *whole* QEMU run, so the limit is for the suite, not for one test – the name in the message is only the test that was running when the time was up. One more thing came out of that run, and it is in the next section.

## What the run found, third: a test that was not sure
`a_…another_cpu_goes_on_using_a_translation…` of chapter 35 failed in one of the first full runs of this chapter: `CPU 1 should still hold the old translation`, the value it read was the *new* one. It had passed in the 11 runs of chapter 35's SMP series. The test had demanded something the hardware does not promise: **a CPU may keep a stale translation, it may also drop it** (another access pushes it out of the TLB; a switch of the tables flushes it). A stale translation is a *danger*, not a *certainty*. The test now tries up to 50 times and requires that *some* CPU was stale in *some* try – and that after the `shootdown` *no* CPU ever is, in every try (that half is the one the kernel depends on). The fix is in chapter 35 as well (the same file, as a separate commit there; `docs/BUGS.md` #40), and the page of chapter 35 says so. **I do not know how often the first version would have failed** – one failure in the few runs I made – and I cannot say that the new one never will; what I can say is that its failure now would mean that in 50 tries on every CPU no translation was ever stale.

## Run it
```sh
cd course/36-failure
make test        # the unit tests, the boot check, the crash boots
make mutate      # break one line at a time (mutations.json): about 10 minutes
python3 ../../scripts/counterchecks.py   # what the pages report
```
`make mutate` changes the sources while it runs and puts them back; do not edit meanwhile, and not in a working copy you cannot lose.

## Experiments
1. Find a mutation of a *checksum* that the tests of chapter 35 do not catch and the bit-flip tests of this chapter do (for example one that leaves a single byte of the header out of the sum). Put it into `mutations.json`, run it against both chapters (copy `mutate.py` into the chapter's folder), and say what you saw. If you cannot find one: what does that say – about the tests, or about the mutation?
2. Add a mutation for a line **you** think matters – in the chapter you know best – and see whether it is killed. If it survives: which test should have noticed, and why did it not?
3. Make `inject::frame_fails` fail *every* call from the n-th on (not once). Which of the five (two operations, three programs) still ends cleanly? What would a kernel have to do to?
4. Give the injection a task filter, as Linux has (`task-filter`): only calls of one thread fail. What does it make possible that the global counter does not? (Hint: a program that runs while the test thread allocates.)
5. Use the idea on `heap::alloc` – a heap that says "no" – and look at what `Box::new` does. What would have to change in the kernel so that a failed allocation is an error instead of a panic?
6. Damage every *pair* of bytes of one DHCP message. How many versions are that? How long does the run take? Is it worth it?
7. Make the wire of `session` reorder two segments (swap segment *n* and *n+1*). Does the session still end with all the bytes? If not: is it TCP or the test?

## Next
This is the last chapter of the plan. What is left is not code: a place for the exercises, a glossary, and diagrams of the structures this course builds – and the release that puts chapters 21–36 into the world. Neither is part of this chapter; the plan for them is in `docs/ROADMAP.md`.
