//! Processes (chapter 25): programs that start programs, and wait for them.
//!
//! In the chapters before, the *kernel* started every program and waited for it: `run` was a function of the kernel. A
//! **process** is what the pieces of the last chapters make when they belong together: an address space (chapter 21),
//! open files (22), a heap (23), registers of its own (24) and a thread that runs it - with a number, its *pid* (here
//! the id of its thread), and a *parent*, the process that started it and may ask how it ended.
//!
//! Two system calls make the parent-child relation: `spawn(path, arguments)` starts a program from a file and returns the
//! child's pid at once, and `wait(pid)` waits until that child has ended and returns *how* it ended - and only then are the
//! child's memory and tables given back. Until a parent has waited, the kernel keeps the ended child in a table: a
//! zombie, in Unix words. (Here the table holds the `Program`, the address space with it; a zombie costs its frames.)
//!
//! What this chapter does not have: `fork` and `exec` (a new process is made from a file in one step), signals to stop a
//! child that runs too long, and more than one thread in a process.

use crate::user::{self, MAX_ARGS, Program, SpawnError};
use crate::{files, fs, interrupts, task};
use alloc::collections::BTreeMap;
use alloc::vec::Vec;
use spin::Mutex;

/// A process is named by the id of its thread.
pub type Pid = task::Id;

// Errors, with Linux's numbers (the call returns the negative number).
const E2BIG: i64 = 7;
const ENOEXEC: i64 = 8;
const ECHILD: i64 = 10;
const ENOMEM: i64 = crate::demand::ENOMEM;

/// A child that has been started and not waited for: who started it, and the program itself. While the parent waits the
/// program is *out* of the table (the waiter has it) and the entry stays: the child is still the parent's - Ctrl+C and
/// `kill` must still find it (chapter 28) - and a second `wait` for it is still an error.
struct Child {
    parent: Pid,
    program: Option<Program>,
}

/// The children that have not been waited for, by their pid.
static CHILDREN: Mutex<BTreeMap<Pid, Child>> = Mutex::new(BTreeMap::new());

/// Children whose parent has ended without waiting for them: nobody can ask how they ended any more. They run to their
/// end, and `reap_orphans` gives their memory back then.
static ORPHANS: Mutex<Vec<Program>> = Mutex::new(Vec::new());

/// Starts the program in the file `path` as a child of `parent`, with `args` as its arguments. Returns its pid.
pub fn spawn(parent: Pid, path: &str, args: &[u8]) -> Result<Pid, i64> {
    reap_orphans();
    let image = {
        let mut guard = fs::FS.lock();
        guard
            .as_mut()
            .ok_or(files::errno(crate::fat32::FsError::NotFound))?
            .read_file(path)
            .map_err(files::errno)?
    };
    // the child gets copies of the parent's descriptors 0, 1 and 2 - taken now: the parent may change them next
    let standard = files::standard(parent);
    let program = user::spawn_with(&image, args, Some(standard)).map_err(|error| match error {
        SpawnError::Elf(_) => ENOEXEC,
        SpawnError::ArgumentsTooLong => E2BIG,
        SpawnError::Memory(_) | SpawnError::NoDisk | SpawnError::File(_) => ENOMEM,
    })?;
    let pid = program.pid();
    interrupts::without_interrupts(|| {
        CHILDREN.lock().insert(
            pid,
            Child {
                parent,
                program: Some(program),
            },
        )
    });
    Ok(pid)
}

/// Waits until the child `pid` of `parent` has ended, and returns how it ended (`Exit::status`). A process can wait only
/// for its own children - and once for each: the child is gone after that.
pub fn wait(parent: Pid, pid: Pid) -> Result<u64, i64> {
    let program = interrupts::without_interrupts(|| {
        let mut children = CHILDREN.lock();
        match children.get_mut(&pid) {
            Some(child) if child.parent == parent => child.program.take(), // None: somebody waits already
            _ => None,
        }
    })
    .ok_or(ECHILD)?;
    // not under the lock: the child may run for a long time, and others must be able to spawn and wait meanwhile
    let status = program.join().status();
    interrupts::without_interrupts(|| CHILDREN.lock().remove(&pid));
    Ok(status)
}

/// Is `child` a child of `parent` that has not been waited for (an ended one still counts: it is not gone before `wait`)?
pub fn is_child_of(parent: Pid, child: Pid) -> bool {
    interrupts::without_interrupts(|| CHILDREN.lock().get(&child).is_some_and(|c| c.parent == parent))
}

/// Calls `f` with the pid of every child of `parent` that is still running (chapter 28). Called by the keyboard's interrupt
/// handler for Ctrl+C: it holds a lock - with interrupts off, as everywhere - and makes no allocation.
pub fn for_each_child(parent: Pid, mut f: impl FnMut(Pid)) {
    interrupts::without_interrupts(|| {
        for (&pid, child) in CHILDREN.lock().iter() {
            if child.parent == parent && !user::has_ended(pid) {
                f(pid);
            }
        }
    });
}

/// A process has ended (called from `Program::join_with`): the children it left behind become orphans.
pub fn orphan_children(pid: Pid) {
    interrupts::without_interrupts(|| {
        let mut children = CHILDREN.lock();
        let mine: Vec<Pid> = children
            .iter()
            .filter(|(_, child)| child.parent == pid)
            .map(|(&child_pid, _)| child_pid)
            .collect();
        let mut orphans = ORPHANS.lock();
        for child_pid in mine {
            if let Some(child) = children.remove(&child_pid) {
                orphans.extend(child.program);
            }
        }
    });
}

/// Gives the memory of the orphans that have ended back. Those that still run stay where they are.
pub fn reap_orphans() {
    let orphans = interrupts::without_interrupts(|| core::mem::take(&mut *ORPHANS.lock()));
    let mut still_running = Vec::new();
    for program in orphans {
        if let Err(program) = program.try_join() {
            still_running.push(program);
        }
    }
    if !still_running.is_empty() {
        interrupts::without_interrupts(|| ORPHANS.lock().extend(still_running));
    }
}

/// `spawn(path, path_length, arguments, arguments_length)`: the pid of the new process, or an error.
pub fn spawn_call(path: u64, path_length: u64, args: u64, args_length: u64) -> Result<u64, i64> {
    let path = files::user_path(path, path_length)?;
    if args_length > MAX_ARGS as u64 {
        return Err(E2BIG);
    }
    let args = crate::uaccess::copy_from_user(args, args_length).ok_or(files::EFAULT)?;
    spawn(crate::thread::pid(), &path, &args)
}

/// `wait(pid)`: how the child ended, or an error.
pub fn wait_call(pid: u64) -> Result<u64, i64> {
    wait(crate::thread::pid(), pid)
}

/// The numbers the tests look at: children not waited for, and orphans.
#[cfg(test)]
pub fn counts() -> (usize, usize) {
    interrupts::without_interrupts(|| (CHILDREN.lock().len(), ORPHANS.lock().len()))
}

/// The pids of the orphans.
#[cfg(test)]
fn orphan_pids() -> Vec<Pid> {
    interrupts::without_interrupts(|| ORPHANS.lock().iter().map(|program| program.pid()).collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::files::EFAULT;
    use crate::pmm;
    use crate::script::*;
    use crate::user::Exit;

    const SYS_SPAWN: u64 = 8;
    const SYS_GETPID: u64 = 10;
    const ENOENT: i64 = 2;
    const EISDIR: i64 = 21;

    /// Waits until every orphan has ended and given its memory back.
    fn wait_for_the_orphans() {
        for _ in 0..500 {
            reap_orphans();
            if counts().1 == 0 {
                return;
            }
            crate::time::sleep_ms(1);
        }
        panic!("the orphans are still there");
    }

    #[test_case]
    fn a_program_starts_another_and_hears_how_it_ended() {
        user::OUTPUT.lock().clear();
        let mut s = Script::new();
        s.spawn("/bin/echo", "hi there") // 0: the child's pid
            .call(WAIT_LAST, 0, 0, 0) // 1: wait for it: how it ended - echo exits with the length of its arguments
            .spawn("/bin/echo", "") // 2
            .call(WAIT_LAST, 0, 0, 0) // 3: no arguments: length 0
            .spawn("/bin/cli", "") // 4: a child that the CPU stops
            .call(WAIT_LAST, 0, 0, 0) // 5: a general protection fault: 0x100 + 13
            .spawn("/bin/hello", "") // 6
            .call(WAIT_LAST, 0, 0, 0); // 7: exit(42)
        let done = s.run();
        assert_eq!(
            done.exit,
            Exit::Code(0),
            "the parent was not stopped by what happened to its children"
        );
        assert!(done.results[0] > 0 && done.results[2] > 0 && done.results[0] != done.results[2]);
        assert_eq!(
            (done.results[1], done.results[3], done.results[5], done.results[7]),
            (8, 0, 0x10D, 42)
        );
        let output = user::OUTPUT.lock().clone();
        assert!(output.starts_with("hi there"), "{:?}", output);
        assert_eq!(counts(), (0, 0));
    }

    #[test_case]
    fn the_parent_program_from_the_disk_waits_for_both_children() {
        user::OUTPUT.lock().clear();
        assert_eq!(user::run_file("/bin/parent").unwrap(), Exit::Code(0));
        // echo's line comes first - the parent waited - then the parent's own
        assert_eq!(
            *user::OUTPUT.lock(),
            "child says hi\nparent: both children ended as expected\n"
        );
        assert_eq!(counts(), (0, 0));
        assert_eq!(files::tables(), 0);
    }

    #[test_case]
    fn spawn_and_wait_check_what_they_get() {
        let kernel = 0xFFFF_FFFF_8000_0000u64;
        let mut s = Script::new();
        let echo = s.text(b"/bin/echo");
        s.spawn("/bin/nothing", "") // 0: no such file
            .spawn("/hello.txt", "") // 1: a file, but no program
            .spawn("/bin", "") // 2: a directory
            .call4(SYS_SPAWN, kernel, 8, 0, 0) // 3: a path in the kernel
            .call4(SYS_SPAWN, echo, 9, BUFFER, 2000) // 4: more arguments than a program may get
            .call4(SYS_SPAWN, echo, 9, kernel, 4) // 5: arguments in the kernel
            .call(WAIT, 0, 0, 0) // 6: no process 0
            .call(WAIT, 1, 0, 0) // 7: the idle thread exists - it is nobody's child
            .call(WAIT, 123_456, 0, 0); // 8: no such process
        let done = s.run();
        assert_eq!(done.exit, Exit::Code(0));
        assert_eq!(
            done.results,
            [
                err(ENOENT),
                err(ENOEXEC),
                err(EISDIR),
                err(EFAULT),
                err(E2BIG),
                err(EFAULT),
                err(ECHILD),
                err(ECHILD),
                err(ECHILD)
            ]
        );
        assert_eq!(counts(), (0, 0), "no child was made, so none is left");
    }

    #[test_case]
    fn a_process_has_a_number_and_the_child_knows_its_own() {
        let mut s = Script::new();
        s.call(SYS_GETPID, 0, 0, 0) // 0
            .call(SYS_GETPID, 0, 0, 0) // 1: the same
            .spawn("/bin/pid", "") // 2: the child's pid ...
            .call(WAIT_LAST, 0, 0, 0); // 3: ... and what it found out about itself: the low 8 bits of its getpid
        let done = s.run();
        assert!(done.results[0] > 1);
        assert_eq!(done.results[0], done.results[1]);
        assert_ne!(done.results[0], done.results[2], "the child is another process");
        assert_eq!(done.results[3], done.results[2] & 0xFF);
    }

    #[test_case]
    fn the_arguments_reach_the_child_and_wait_comes_when_the_child_is_done() {
        // `fputest` runs for a while: wait must not return before it has ended - and says 0, how it ended
        let mut s = Script::new();
        s.spawn("/bin/fputest", "").call(WAIT_LAST, 0, 0, 0);
        assert_eq!(s.run().results[1], 0);
        // the same through the kernel's own interface: 1024 bytes are the most
        let me = task::current();
        let pid = spawn(me, "/bin/echo", &[b'x'; MAX_ARGS]).unwrap();
        assert_eq!(wait(me, pid), Ok(0)); // 1024 & 0xFF
        assert_eq!(spawn(me, "/bin/echo", &[b'x'; MAX_ARGS + 1]), Err(E2BIG));
    }

    #[test_case]
    fn only_the_parent_can_wait_and_only_once() {
        let me = task::current();
        let pid = spawn(me, "/bin/echo", b"abc").unwrap();
        assert_eq!(counts().0, 1);
        assert_eq!(wait(me + 1000, pid), Err(ECHILD), "somebody else's child");
        assert_eq!(wait(pid, pid), Err(ECHILD), "not one's own child");
        assert_eq!(wait(me, pid), Ok(3), "its parent can");
        assert_eq!(wait(me, pid), Err(ECHILD), "and only once");
        assert_eq!(counts(), (0, 0));
    }

    #[test_case]
    fn children_that_outlive_their_parent_are_orphans_and_are_cleaned_up() {
        wait_for_the_orphans();
        let free = pmm::free_frames();
        // a parent that starts two children and ends without waiting for them; and one that the CPU stops the same way
        let mut s = Script::new();
        s.spawn("/bin/echo", "bye").spawn("/bin/heap", "");
        assert_eq!(s.run().exit, Exit::Code(0));
        let mut s = Script::new();
        s.spawn("/bin/echo", "bye").call(KILL, 0, 0, 0);
        assert_eq!(s.run().exit, Exit::Killed("invalid opcode"));
        assert_eq!(counts().0, 0, "nobody's children any more");
        // somebody who is not their parent cannot wait for an orphan
        let orphans = orphan_pids();
        for &pid in &orphans {
            assert_eq!(wait(task::current(), pid), Err(ECHILD));
        }
        wait_for_the_orphans();
        assert_eq!(counts(), (0, 0));
        let lost = free.saturating_sub(pmm::free_frames());
        assert!(lost <= 16, "{} frames lost", lost);
    }

    #[test_case]
    fn four_parents_with_two_children_each_at_once() {
        let image = crate::fs::FS.lock().as_mut().unwrap().read_file("/bin/parent").unwrap();
        for _ in 0..3 {
            let parents: alloc::vec::Vec<_> = (0..4).map(|_| user::spawn(&image).unwrap()).collect();
            for parent in parents {
                assert_eq!(parent.join(), Exit::Code(0));
            }
        }
        assert_eq!(counts(), (0, 0));
    }

    #[test_case]
    fn processes_that_come_and_go_leave_nothing_behind() {
        for _ in 0..2 {
            user::run_file("/bin/parent").unwrap(); // warm up
        }
        let free = pmm::free_frames();
        for _ in 0..20 {
            assert_eq!(user::run_file("/bin/parent").unwrap(), Exit::Code(0));
        }
        let lost = free.saturating_sub(pmm::free_frames());
        // a process takes about 13 frames, three of them (parent, two children) per run: 20 runs would be 780
        assert!(lost <= 24, "{} frames lost", lost);
        assert_eq!((counts(), files::tables()), ((0, 0), 0));
    }
}
