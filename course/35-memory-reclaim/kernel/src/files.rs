//! Files for programs (chapter 22): file descriptors, and the system calls `open`, `read`, `write`, `seek` and
//! `close` on them - and, since chapter 27, pipes and the calls `pipe`, `dup` and `dup2`.
//!
//! A program cannot be given the kernel's idea of a file - a path, a place on the disk - and it must not be: it could
//! name any file of the volume, or any number it likes. It is given a *file descriptor*: a small number that means
//! something to the kernel only, an index into a table that belongs to this one program. A slot of the table holds
//! one of three things (`Open`): the console, a file, or one end of a pipe. A program starts with 0 (the keyboard:
//! a line the user types - chapter 26), 1 and 2 (the console, for text) - or with copies of its parent's 0, 1 and 2,
//! which is how a pipe gets between two programs (chapter 27). `open` and `pipe` hand out 3 and up, the lowest free
//! number first. When the program ends, its table goes with it: what it did not close is closed.
//!
//! What a call may do is what the file system can do: files can be read anywhere, but written only at their end
//! (chapter 18's `append`), and a directory cannot be opened at all - there is no `readdir` yet. All errors are
//! negative numbers with Linux's values.

use crate::pipe::{self, End, Stop};
use crate::shell::LineEditor;
use crate::socket::UdpSocket;
use crate::stream::{self, TcpSocket};
use crate::{fat32::FsError, fs, interrupts, keyboard, task};
use crate::{signal, uaccess, user};
use alloc::boxed::Box;
use alloc::collections::BTreeMap;
use alloc::string::String;
use alloc::sync::Arc;
use alloc::vec;
use alloc::vec::Vec;
use core::fmt::Write;
use spin::Mutex;

/// Flags of `open`.
pub const READ: u64 = 1;
pub const WRITE: u64 = 2;
/// Make the file if it is not there (needs WRITE).
pub const CREATE: u64 = 4;
/// Throw away what is in the file (needs WRITE).
pub const TRUNCATE: u64 = 8;
/// Start writing at the end of the file, not at its start (needs WRITE).
pub const APPEND: u64 = 16;
const ALL_FLAGS: u64 = READ | WRITE | CREATE | TRUNCATE | APPEND;

/// `open`, `pipe` and `dup` hand out numbers from here on; 0, 1 and 2 are the standard descriptors. A program has room
/// for `FILES` more than those (5 until chapter 26; a shell with a pipeline needs more).
const FIRST_FILE: u64 = 3;
const FILES: usize = 8;
const SLOTS: usize = FIRST_FILE as usize + FILES;

/// The longest path `open` takes, and the most bytes one `read` or `write` moves: a program that asks for more gets a
/// *short count* and asks again. Nothing a program says may make the kernel allocate more than this.
pub const MAX_PATH: u64 = 1024;
pub const MAX_IO: u64 = 64 * 1024;

// The errors, with the numbers of Linux (the call returns the negative number).
pub const EINTR: i64 = 4;
const EIO: i64 = 5;
const EBADF: i64 = 9;
pub const EFAULT: i64 = 14;
const EEXIST: i64 = 17;
const ENOTDIR: i64 = 20;
const EISDIR: i64 = 21;
const EINVAL: i64 = 22;
const EMFILE: i64 = 24;
const ENOSPC: i64 = 28;
const ESPIPE: i64 = 29;
const EPIPE: i64 = 32;
const ENAMETOOLONG: i64 = 36;
const ENOTEMPTY: i64 = 39;
const ENOENT: i64 = 2;
const EOPNOTSUPP: i64 = 95;

/// What a call returns: a number, or the error's number (positive here, negative in the program's RAX).
type Outcome = Result<u64, i64>;

/// What the kernel remembers about an open file.
#[derive(Clone)]
pub struct Handle {
    path: String,
    /// Where the next `read` starts - and the next `write`, which must be the end of the file.
    offset: u64,
    readable: bool,
    writable: bool,
}

/// What a slot of the table holds. `clone` makes another holder of the same thing: a file copy has an offset of its
/// own from then on, the end of a pipe is counted (`pipe::End`).
#[derive(Clone)]
pub enum Open {
    /// The console: `input` for descriptor 0 (the keyboard, read only), else the screen (write only).
    Console {
        input: bool,
    },
    File(Handle),
    Pipe(End),
    /// A UDP socket (chapter 31); `dup` shares it, the last close ends it.
    Socket(Arc<UdpSocket>),
    /// A TCP socket (chapter 32): the same, and `read` and `write` work on it.
    Tcp(Arc<TcpSocket>),
}

/// A socket of either kind, as the calls that fit both (`bind`, `set_timeout`) see it.
pub enum AnySocket {
    Udp(Arc<UdpSocket>),
    Tcp(Arc<TcpSocket>),
}

type Table = [Option<Open>; SLOTS];

/// A program's own table before it has done anything: the console on 0, 1 and 2.
fn new_table() -> Table {
    let mut table: Table = core::array::from_fn(|_| None);
    table[0] = Some(Open::Console { input: true });
    table[1] = Some(Open::Console { input: false });
    table[2] = Some(Open::Console { input: false });
    table
}

/// The descriptors 0, 1 and 2 of a program - what it gives to the programs it starts.
pub type Standard = [Option<Open>; 3];

/// The open files of every program, by the id of its thread. A table is made by the first call that needs it and
/// removed by `forget` when the program has ended.
/// (Boxed: a table is 440 bytes, and the nodes of the map would each hold eleven of them.)
static TABLES: Mutex<BTreeMap<task::Id, Box<Table>>> = Mutex::new(BTreeMap::new());

/// Runs `f` on the table of the program that is running.
fn with_table<T>(f: impl FnOnce(&mut Table) -> T) -> T {
    let me = crate::thread::pid(); // since chapter 29: the program's, whichever of its threads asks
    interrupts::without_interrupts(|| f(TABLES.lock().entry(me).or_insert_with(|| Box::new(new_table()))))
}

/// Copies of descriptors 0, 1 and 2 of `thread` - for a program it starts.
pub fn standard(thread: task::Id) -> Standard {
    interrupts::without_interrupts(|| match TABLES.lock().get(&thread) {
        Some(table) => [table[0].clone(), table[1].clone(), table[2].clone()],
        None => {
            let table = new_table();
            [table[0].clone(), table[1].clone(), table[2].clone()]
        }
    })
}

/// A program that is just starting gets its descriptors 0, 1 and 2 (called by its own thread, before ring 3).
pub fn install(thread: task::Id, standard: Standard) {
    let mut table: Table = core::array::from_fn(|_| None);
    for (slot, open) in standard.into_iter().enumerate() {
        table[slot] = open;
    }
    let old = interrupts::without_interrupts(|| TABLES.lock().insert(thread, Box::new(table)));
    drop(old); // closes what a table of the same id had - none, unless an id is used twice
}

/// The program has ended: its files are closed, and the ends of pipes it held are given up. (Not under the lock of the
/// tables: giving up an end wakes threads.)
pub fn forget(thread: task::Id) {
    let table = interrupts::without_interrupts(|| TABLES.lock().remove(&thread));
    drop(table);
}

/// The number a call leaves in RAX: the result, or minus the error.
pub fn to_register(outcome: Outcome) -> u64 {
    match outcome {
        Ok(value) => value,
        Err(error) => (-error) as u64,
    }
}

pub fn errno(error: FsError) -> i64 {
    match error {
        FsError::NotFound => ENOENT,
        FsError::NotADirectory => ENOTDIR,
        FsError::IsADirectory => EISDIR,
        // a name FAT cannot store (this volume has no long names written): the program asked for something invalid
        FsError::BadName => EINVAL,
        FsError::Exists => EEXIST,
        FsError::NotEmpty => ENOTEMPTY,
        FsError::NoSpace => ENOSPC,
        FsError::Disk(_) | FsError::NotFat32 | FsError::Corrupt(_) => EIO,
    }
}

/// The table slot of a file descriptor, or EBADF: numbers beyond the table are nothing.
fn slot(fd: u64) -> Result<usize, i64> {
    if fd < SLOTS as u64 { Ok(fd as usize) } else { Err(EBADF) }
}

/// A copy of what the table says about `fd`. Nothing is held while the disk is read or a pipe waits.
fn open_at(fd: u64) -> Result<(usize, Open), i64> {
    let slot = slot(fd)?;
    let open = with_table(|table| table[slot].clone()).ok_or(EBADF)?;
    Ok((slot, open))
}

/// The path in the program's memory. It is checked like everything a program hands over: not too long, in memory the
/// program may read, text.
pub fn user_path(address: u64, length: u64) -> Result<String, i64> {
    if length > MAX_PATH {
        return Err(ENAMETOOLONG);
    }
    let bytes = uaccess::copy_from_user(address, length).ok_or(EFAULT)?;
    let text = core::str::from_utf8(&bytes).map_err(|_| EINVAL)?;
    match text {
        "" => Err(ENOENT),
        text if text.starts_with('/') => Ok(String::from(text)),
        text => Ok(alloc::format!("/{}", text)), // there is no current directory yet: everything starts at the root
    }
}

/// `open(path, length, flags)`: the file descriptor, or an error.
pub fn open(address: u64, length: u64, flags: u64) -> Outcome {
    let valid = flags & !ALL_FLAGS == 0
        && flags & (READ | WRITE) != 0
        && (flags & (CREATE | TRUNCATE | APPEND) == 0 || flags & WRITE != 0);
    if !valid {
        return Err(EINVAL);
    }
    let path = user_path(address, length)?;
    // a free slot first: a program that cannot use the file gets no file made
    free_slots(1)?;
    let size = {
        let mut guard = fs::FS.lock();
        let fs = guard.as_mut().ok_or(EIO)?;
        match fs.lookup(&path) {
            Ok(entry) if entry.is_dir => return Err(EISDIR),
            Ok(_) if flags & TRUNCATE != 0 => {
                fs.write_file(&path, b"").map_err(errno)?;
                0
            }
            Ok(entry) => entry.size as u64,
            Err(FsError::NotFound) if flags & CREATE != 0 => {
                fs.write_file(&path, b"").map_err(errno)?;
                0
            }
            Err(error) => return Err(errno(error)),
        }
    };
    let handle = Handle {
        path,
        offset: if flags & APPEND != 0 { size } else { 0 },
        readable: flags & READ != 0,
        writable: flags & WRITE != 0,
    };
    // (the table is the program's own: nobody else took the slot meanwhile)
    let slot = with_table(|table| {
        let slot = free_slot(table)?;
        table[slot] = Some(Open::File(handle));
        Some(slot)
    })
    .ok_or(EMFILE)?;
    Ok(slot as u64)
}

/// The lowest free slot from `FIRST_FILE` on.
fn free_slot(table: &Table) -> Option<usize> {
    (FIRST_FILE as usize..SLOTS).find(|&slot| table[slot].is_none())
}

/// EMFILE unless the table has `count` free slots from `FIRST_FILE` on.
fn free_slots(count: usize) -> Result<(), i64> {
    let free = with_table(|table| {
        (FIRST_FILE as usize..SLOTS)
            .filter(|&slot| table[slot].is_none())
            .count()
    });
    if free >= count { Ok(()) } else { Err(EMFILE) }
}

/// `close(fd)`: the slot is empty afterwards - for a pipe end that is one holder fewer. (0, 1 and 2 may be closed.)
pub fn close(fd: u64) -> Outcome {
    let slot = slot(fd)?;
    let old = with_table(|table| table[slot].take());
    old.map(|_| 0).ok_or(EBADF) // `old` is dropped here, not under the lock of the table
}

/// EMFILE unless the table has a free slot - a call that makes a thing first looks whether it has a place for it.
pub fn free_slot_available() -> Result<(), i64> {
    free_slots(1)
}

/// The socket gets the lowest free descriptor from 3 on.
pub fn add_socket(socket: Arc<UdpSocket>) -> Outcome {
    with_table(|table| {
        let slot = free_slot(table)?;
        table[slot] = Some(Open::Socket(socket));
        Some(slot as u64)
    })
    .ok_or(EMFILE)
}

/// The stream socket gets the lowest free descriptor from 3 on.
pub fn add_tcp(socket: Arc<TcpSocket>) -> Outcome {
    with_table(|table| {
        let slot = free_slot(table)?;
        table[slot] = Some(Open::Tcp(socket));
        Some(slot as u64)
    })
    .ok_or(EMFILE)
}

/// The datagram socket behind a descriptor: EBADF for a number that is nothing, ENOTSOCK for a descriptor of something else,
/// EOPNOTSUPP for a stream socket (`sendto` on a connection).
pub fn socket_of(fd: u64) -> Result<Arc<UdpSocket>, i64> {
    match open_at(fd)?.1 {
        Open::Socket(socket) => Ok(socket),
        Open::Tcp(_) => Err(EOPNOTSUPP),
        _ => Err(88), // ENOTSOCK
    }
}

/// The stream socket behind a descriptor (`listen` on a datagram socket is EOPNOTSUPP).
pub fn tcp_of(fd: u64) -> Result<Arc<TcpSocket>, i64> {
    match open_at(fd)?.1 {
        Open::Tcp(socket) => Ok(socket),
        Open::Socket(_) => Err(EOPNOTSUPP),
        _ => Err(88), // ENOTSOCK
    }
}

/// A socket of either kind.
pub fn any_socket_of(fd: u64) -> Result<AnySocket, i64> {
    match open_at(fd)?.1 {
        Open::Socket(socket) => Ok(AnySocket::Udp(socket)),
        Open::Tcp(socket) => Ok(AnySocket::Tcp(socket)),
        _ => Err(88), // ENOTSOCK
    }
}

/// `dup(fd)`: a second descriptor for the same thing, the lowest free one from 3 on. For a pipe both are the same end
/// - closing one leaves the other; a file copy has an offset of its own.
pub fn dup(fd: u64) -> Outcome {
    let (_, open) = open_at(fd)?;
    with_table(|table| {
        let slot = free_slot(table)?;
        table[slot] = Some(open);
        Some(slot as u64)
    })
    .ok_or(EMFILE)
}

/// `dup2(old, new)`: descriptor `new` becomes a copy of `old`; what `new` was before is closed first. `old == new`
/// changes nothing. This is how a shell puts a pipe where a program expects its input or output.
pub fn dup2(old: u64, new: u64) -> Outcome {
    let (_, open) = open_at(old)?;
    let new_slot = slot(new)?;
    if old == new {
        return Ok(new);
    }
    let previous = with_table(|table| table[new_slot].replace(open));
    drop(previous);
    Ok(new)
}

/// `pipe(fds)`: makes a pipe and writes the descriptor of its read end, then that of its write end, as two 8-byte numbers
/// at `address` (16 bytes). Nothing is made if there is no room for the numbers or for two descriptors.
pub fn pipe(address: u64) -> Outcome {
    if !uaccess::writable(address, 16) {
        return Err(EFAULT);
    }
    free_slots(2)?;
    let (read_end, write_end) = pipe::new();
    let (read_fd, write_fd) = with_table(|table| {
        let read_fd = free_slot(table).expect("two slots were free");
        table[read_fd] = Some(Open::Pipe(read_end));
        let write_fd = free_slot(table).expect("two slots were free");
        table[write_fd] = Some(Open::Pipe(write_end));
        (read_fd as u64, write_fd as u64)
    });
    let mut numbers = [0u8; 16];
    numbers[..8].copy_from_slice(&read_fd.to_le_bytes());
    numbers[8..].copy_from_slice(&write_fd.to_le_bytes());
    if !uaccess::copy_to_user(address, &numbers) {
        return Err(EFAULT);
    }
    Ok(0)
}

/// Whether the last `read` ran with interrupts on - the test looks (see `user::syscall`).
#[cfg(test)]
static INTERRUPTS_ON_IN_READ: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);

/// What the user has typed and no `read(0)` has taken yet: the rest of a line. A `read` that asks for less than the
/// line hands out a piece and leaves the rest for the next call.
static TYPED: Mutex<Vec<u8>> = Mutex::new(Vec::new());

/// The echo of the keys the user types goes to the console like a program's own output.
struct Echo;

impl Write for Echo {
    fn write_str(&mut self, text: &str) -> core::fmt::Result {
        user::console_write(text.as_bytes());
        Ok(())
    }
}

/// `read(0, buffer, length)`: one line, with the newline, from the keyboard. The call waits (the thread blocks, the
/// keyboard handler wakes it) until the user has pressed Enter; what the user types is shown as it is typed, and
/// Backspace erases - the same `LineEditor` as the kernel's shell. A line longer than `length` is handed out in
/// pieces. There is no end of input: the keyboard does not close. (One reader at a time: two programs that read
/// at once would each get some of the keys.)
fn read_console(address: u64, length: u64) -> Outcome {
    let length = length.min(MAX_IO);
    // the buffer is checked *before* the wait: a call that fails must not eat the line
    if !uaccess::writable(address, length) {
        return Err(EFAULT);
    }
    if length == 0 {
        return Ok(0);
    }
    if TYPED.lock().is_empty() {
        let mut editor = LineEditor::new();
        let line = loop {
            // a signal gives the wait up (chapter 28): the line typed so far is lost, the program ends
            let key = keyboard::read_key_unless(signal::interrupted).ok_or(EINTR)?;
            if let Some(line) = editor.feed(key, &mut Echo) {
                break line;
            }
        };
        let mut typed = TYPED.lock();
        typed.extend_from_slice(line.as_bytes());
        typed.push(b'\n');
    }
    let mut typed = TYPED.lock();
    let count = (length as usize).min(typed.len());
    if !uaccess::copy_to_user(address, &typed[..count]) {
        return Err(EFAULT); // (what was typed stays for the next call)
    }
    typed.drain(..count);
    Ok(count as u64)
}

/// `read` on the read end of a pipe: what there is - at most `length` bytes, at least one unless the writers are gone
/// (0: the end). The buffer is checked first, as everywhere.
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

/// `write` on the write end of a pipe: all of it - the call waits while the pipe is full - or `EPIPE` when nobody can
/// read it any more.
fn write_pipe(end: &End, bytes: &[u8]) -> Outcome {
    end.write(bytes).map(|count| count as u64).map_err(|stop| match stop {
        Stop::BrokenPipe => EPIPE,
        Stop::Interrupted => EINTR,
    })
}

/// `read(fd, buffer, length)`: how many bytes were put into the buffer - fewer than asked (at most `MAX_IO`, at most
/// what is left of the file), 0 at the end of the file.
pub fn read(fd: u64, address: u64, length: u64) -> Outcome {
    #[cfg(test)]
    INTERRUPTS_ON_IN_READ.store(interrupts::enabled(), core::sync::atomic::Ordering::SeqCst);
    let (slot, open) = open_at(fd)?;
    let handle = match open {
        Open::Console { input: true } => return read_console(address, length),
        Open::Pipe(end) if !end.is_write_end() => return read_pipe(&end, address, length),
        Open::Tcp(socket) => return stream::read(&socket, address, length),
        Open::File(handle) if handle.readable => handle,
        _ => return Err(EBADF), // the screen, the write end of a pipe, a file opened for writing only
    };
    let length = length.min(MAX_IO);
    // the buffer is checked *before* anything happens: a call that fails changes nothing - the next `read` must
    // still start where the file offset says (bug #13 of the reference kernel)
    if !uaccess::writable(address, length) {
        return Err(EFAULT);
    }
    let mut bytes = vec![0u8; length as usize];
    let count = {
        let mut guard = fs::FS.lock();
        let fs = guard.as_mut().ok_or(EIO)?;
        fs.read_at(&handle.path, handle.offset, &mut bytes).map_err(errno)?
    };
    if !uaccess::copy_to_user(address, &bytes[..count]) {
        return Err(EFAULT);
    }
    with_table(|table| {
        if let Some(Open::File(open)) = &mut table[slot] {
            open.offset += count as u64;
        }
    });
    Ok(count as u64)
}

/// `write(fd, bytes, length)`: how many bytes were taken. The console takes everything; a pipe takes everything too,
/// but waits for its reader to make room; a file grows at its end only.
pub fn write(fd: u64, address: u64, length: u64) -> Outcome {
    let length = length.min(MAX_IO);
    let bytes = uaccess::copy_from_user(address, length).ok_or(EFAULT)?;
    let (slot, open) = open_at(fd)?;
    let handle = match open {
        Open::Console { input: false } => {
            user::console_write(&bytes);
            return Ok(length);
        }
        Open::Pipe(end) if end.is_write_end() => return write_pipe(&end, &bytes),
        Open::Tcp(socket) => return stream::write(&socket, address, length),
        Open::File(handle) if handle.writable => handle,
        _ => return Err(EBADF), // the keyboard, the read end of a pipe, a file opened for reading only
    };
    if bytes.is_empty() {
        return Ok(0);
    }
    {
        let mut guard = fs::FS.lock();
        let fs = guard.as_mut().ok_or(EIO)?;
        let size = fs.lookup(&handle.path).map_err(errno)?.size as u64;
        if handle.offset != size {
            return Err(EINVAL); // FAT32 here can only append: the program must be at the end of the file
        }
        fs.append(&handle.path, &bytes).map_err(errno)?;
    }
    with_table(|table| {
        if let Some(Open::File(open)) = &mut table[slot] {
            open.offset += length;
        }
    });
    Ok(length)
}

/// `seek(fd, offset, whence)`: moves the offset - to `offset` (whence 0), by `offset` (1), or from the end of the
/// file (2) - and returns the new one. Behind the end is allowed: a `read` there finds nothing.
pub fn seek(fd: u64, offset: u64, whence: u64) -> Outcome {
    let (slot, handle) = match open_at(fd)? {
        (slot, Open::File(handle)) => (slot, handle),
        _ => return Err(ESPIPE), // the console and the pipes have no places
    };
    let base = match whence {
        0 => 0,
        1 => handle.offset as i64,
        2 => {
            let mut guard = fs::FS.lock();
            let fs = guard.as_mut().ok_or(EIO)?;
            fs.lookup(&handle.path).map_err(errno)?.size as i64
        }
        _ => return Err(EINVAL),
    };
    let new = base.checked_add(offset as i64).filter(|&new| new >= 0).ok_or(EINVAL)? as u64;
    with_table(|table| {
        if let Some(Open::File(open)) = &mut table[slot] {
            open.offset = new;
        }
    });
    Ok(new)
}

/// How many programs have a table - the tests look at it.
#[cfg(test)]
pub fn tables() -> usize {
    interrupts::without_interrupts(|| TABLES.lock().len())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::script::*;
    use crate::user::{self, Exit};
    use alloc::vec::Vec;

    fn disk_file(path: &str) -> Result<alloc::vec::Vec<u8>, FsError> {
        fs::FS.lock().as_mut().unwrap().read_file(path)
    }

    // ---- chapter 26: `read(0)` is the keyboard

    /// What the program has shown on the console - the echo of the keys, and its own output.
    fn shown() -> String {
        user::OUTPUT.lock().clone()
    }

    #[test_case]
    fn a_program_reads_the_line_the_user_types() {
        user::OUTPUT.lock().clear();
        crate::keyboard::type_text("hello\n");
        let mut s = Script::new();
        s.call(SYS_READ, 0, BUFFER, 100);
        let done = s.run();
        assert_eq!(done.exit, Exit::Code(0));
        assert_eq!(done.results, [6]);
        assert_eq!(&done.buffer[..6], b"hello\n");
        assert_eq!(shown(), "hello\n", "the keys are echoed as they are typed");
    }

    #[test_case]
    fn backspace_erases_before_the_program_sees_the_line() {
        user::OUTPUT.lock().clear();
        crate::keyboard::type_text("abx\x08c\n");
        let mut s = Script::new();
        s.call(SYS_READ, 0, BUFFER, 100);
        let done = s.run();
        assert_eq!(done.results, [4]);
        assert_eq!(&done.buffer[..4], b"abc\n");
        assert_eq!(shown(), "abx\x08 \x08c\n", "the screen erases the x the same way");
    }

    #[test_case]
    fn a_short_buffer_gets_the_line_in_pieces() {
        crate::keyboard::type_text("hello\n");
        let mut s = Script::new();
        s.call(SYS_READ, 0, BUFFER, 2) // "he"
            .call(SYS_READ, 0, BUFFER + 2, 100) // the rest of the same line: "llo\n" - nobody has to type again
            .call(SYS_READ, 0, BUFFER + 10, 0); // nothing asked, nothing waited for
        let done = s.run();
        assert_eq!(done.results, [2, 4, 0]);
        assert_eq!(&done.buffer[..6], b"hello\n");
    }

    #[test_case]
    fn each_read_gets_one_line_at_most() {
        crate::keyboard::type_text("one\ntwo\n");
        let mut s = Script::new();
        s.call(SYS_READ, 0, BUFFER, 100).call(SYS_READ, 0, BUFFER + 10, 100);
        let done = s.run();
        assert_eq!(done.results, [4, 4]);
        assert_eq!(&done.buffer[..4], b"one\n");
        assert_eq!(&done.buffer[10..14], b"two\n");
    }

    #[test_case]
    fn a_bad_buffer_fails_at_once_without_waiting_for_a_line() {
        // nobody types: a call that waited for a line before it looked at the buffer would never return
        let kernel = 0xFFFF_FFFF_8000_0000u64;
        let mut s = Script::new();
        s.call(SYS_READ, 0, kernel, 10).call(SYS_READ, 0, 0, 10);
        let done = s.run();
        assert_eq!(done.exit, Exit::Code(0));
        assert_eq!(done.results, [err(EFAULT), err(EFAULT)]);
    }

    #[test_case]
    fn a_read_waits_until_a_line_is_typed() {
        let start = crate::time::uptime_ms();
        task::spawn("typist", || {
            crate::time::sleep_ms(120);
            crate::keyboard::type_text("late\n");
        });
        let mut s = Script::new();
        s.call(SYS_READ, 0, BUFFER, 100);
        let done = s.run();
        let waited = crate::time::uptime_ms() - start;
        assert_eq!(done.results, [5]);
        assert_eq!(&done.buffer[..5], b"late\n");
        assert!(
            waited >= 100,
            "the read returned after {} ms, before anybody typed",
            waited
        );
    }

    #[test_case]
    fn a_file_is_opened_read_in_pieces_and_closed() {
        let mut s = Script::new();
        s.open("/hello.txt", READ)
            .call(SYS_READ, 3, BUFFER, 5) // "Hello"
            .call(SYS_READ, 3, BUFFER + 5, 5) // " from": the offset moved on
            .call(SYS_SEEK, 3, 0, 0) // back to the start
            .call(SYS_READ, 3, BUFFER + 10, 100) // all of it - 21 bytes, no more than there are
            .call(SYS_READ, 3, BUFFER + 40, 10) // at the end: nothing
            .call(SYS_SEEK, 3, (-3i64) as u64, 2) // 3 bytes before the end
            .call(SYS_READ, 3, BUFFER + 50, 10)
            .call(SYS_SEEK, 3, 1, 1) // 1 further from where it is: behind the end
            .call(SYS_READ, 3, BUFFER + 60, 10)
            .call(SYS_CLOSE, 3, 0, 0)
            .call(SYS_CLOSE, 3, 0, 0); // twice
        let done = s.run();
        assert_eq!(done.exit, Exit::Code(0));
        assert_eq!(done.results, [3, 5, 5, 0, 21, 0, 18, 3, 22, 0, 0, err(EBADF)]);
        assert_eq!(&done.buffer[..10], b"Hello from");
        assert_eq!(&done.buffer[10..31], b"Hello from the disk!\n");
        assert_eq!(&done.buffer[50..53], b"k!\n");
    }

    #[test_case]
    fn descriptors_are_handed_out_lowest_first_until_the_table_is_full() {
        let mut s = Script::new();
        for _ in 0..FILES {
            s.open("/hello.txt", READ);
        }
        s.open("/hello.txt", READ) // the table has room for 8 (5 until chapter 26)
            .call(SYS_CLOSE, 5, 0, 0)
            .open("/hello.txt", READ); // the lowest free one: 5 again
        let done = s.run();
        assert_eq!(done.results, [3, 4, 5, 6, 7, 8, 9, 10, err(EMFILE), 0, 5]);
    }

    #[test_case]
    fn bad_calls_get_an_error_and_change_nothing() {
        let mut s = Script::new();
        let kernel = 0xFFFF_FFFF_8000_0000u64;
        let not_utf8 = s.text(&[0xFF, 0xFE]);
        let long = s.text(&[b'a'; 4]);
        s.open("/nothing.txt", READ) // 0
            .open("/docs", READ) // 1: a directory
            .call(SYS_OPEN, long, 0, READ) // 2: no name
            .call(SYS_OPEN, long, MAX_PATH + 1, READ) // 3: a name too long to look at
            .call(SYS_OPEN, kernel, 8, READ) // 4: a path in the kernel
            .call(SYS_OPEN, not_utf8, 2, READ) // 5: not text
            .open("/hello.txt", 0) // 6: neither READ nor WRITE
            .open("/hello.txt", READ | CREATE) // 7: CREATE without WRITE
            .open("/hello.txt", READ | 32) // 8: a flag nobody knows
            .open("/hello.txt/inside", READ) // 9: a file is no directory
            .open("hello.txt", READ) // 10: no `/` in front: from the root - this one works, as fd 3
            // the descriptor 3 is open; failing reads must not move its offset
            .call(SYS_READ, 3, kernel, 5) // 11: a buffer in the kernel
            .call(SYS_READ, 3, CODE, 5) // 12: a buffer the program cannot write
            .call(SYS_READ, 3, u64::MAX - 2, 10) // 13: wraps around
            .call(SYS_READ, 3, 0, 5) // 14: nothing there
            .call(SYS_READ, 3, BUFFER, 5) // 15: and now a good one - still at the start of the file
            .call(SYS_READ, 3, BUFFER + 8, u64::MAX) // 16: a huge length is a short count: what is left of the file
            .call(SYS_READ, 99, BUFFER, 5) // 17: a number nobody has
            .call(SYS_READ, 1, BUFFER, 5) // 18: the console is not for reading from files
            .call(SYS_READ, 0, kernel, 5) // 19: it is the keyboard: a bad buffer fails at once, without waiting for a line
            .call(SYS_READ, 4, BUFFER, 5) // 20: not open
            .call(SYS_WRITE, 1, kernel, 5) // 21
            .call(SYS_WRITE, 99, BUFFER, 5) // 22
            .call(SYS_WRITE, 3, BUFFER, 5) // 23: opened for reading only
            .call(SYS_SEEK, 1, 0, 0) // 24: the console has no places
            .call(SYS_SEEK, 99, 0, 0) // 25
            .call(SYS_SEEK, 3, 0, 9) // 26: no such whence
            .call(SYS_SEEK, 3, (-1i64) as u64, 0) // 27: before the start
            .call(SYS_SEEK, 3, 1000, 0) // 28: behind the end is fine ...
            .call(SYS_READ, 3, BUFFER + 100, 5) // 29: ... and finds nothing
            .call(99, 0, 0, 0) // 30: no such call
            .call(SYS_CLOSE, 99, 0, 0) // 31
            .call(SYS_CLOSE, 1, 0, 0); // 32: 1 is the console - and may be closed, since chapter 27
        let done = s.run();
        assert_eq!(done.exit, Exit::Code(0));
        let expected = [
            err(ENOENT),
            err(EISDIR),
            err(ENOENT),
            err(ENAMETOOLONG),
            err(EFAULT),
            err(EINVAL),
            err(EINVAL),
            err(EINVAL),
            err(EINVAL),
            err(ENOTDIR),
            3,
            err(EFAULT),
            err(EFAULT),
            err(EFAULT),
            err(EFAULT),
            5,
            16, // 21 - 5 bytes: it went on where the good read stopped
            err(EBADF),
            err(EBADF),
            err(EFAULT),
            err(EBADF),
            err(EFAULT),
            err(EBADF),
            err(EBADF),
            err(ESPIPE),
            err(EBADF),
            err(EINVAL),
            err(EINVAL),
            1000,
            0,
            err(38),
            err(EBADF),
            0, // closing 1 works now
        ];
        assert_eq!(done.results, expected);
        assert_eq!(&done.buffer[..5], b"Hello");
        assert_eq!(&done.buffer[8..24], b" from the disk!\n");
    }

    #[test_case]
    fn files_are_made_written_and_appended() {
        let mut s = Script::new();
        let (a, b) = (s.text(b"hello"), s.text(b" disk"));
        let b_at = b;
        s.open("/made.txt", WRITE | CREATE | TRUNCATE) // 0: a new file
            .call(SYS_WRITE, 3, a, 5) // 1
            .call(SYS_WRITE, 3, b_at, 5) // 2: after the first five
            .call(SYS_READ, 3, BUFFER, 5) // 3: opened for writing only
            .call(SYS_CLOSE, 3, 0, 0) // 4
            .open("/made.txt", WRITE | APPEND) // 5: behind what is there
            .call(SYS_WRITE, 3, a, 1) // 6: "h"
            .call(SYS_CLOSE, 3, 0, 0) // 7
            .open("/made.txt", WRITE) // 8: at the start of a file that has 11 bytes
            .call(SYS_WRITE, 3, a, 1) // 9: files grow at their end only
            .call(SYS_SEEK, 3, 0, 2) // 10: to the end ...
            .call(SYS_WRITE, 3, a, 0) // 11: ... nothing to write is fine anywhere
            .call(SYS_WRITE, 3, a, 5) // 12: ... and now it works
            .call(SYS_CLOSE, 3, 0, 0) // 13
            .open("/hello.txt", READ) // 14: for reading only
            .call(SYS_WRITE, 3, a, 5) // 15
            .call(SYS_CLOSE, 3, 0, 0) // 16
            .open("/nodir/x.txt", WRITE | CREATE) // 17: the directory is not there
            .open("/Long-Name.txt", WRITE | CREATE) // 18: a name FAT32 here cannot store
            .open("/made.txt", WRITE | CREATE) // 19: CREATE does not empty an existing file
            .call(SYS_CLOSE, 3, 0, 0)
            .open("/made.txt", WRITE | TRUNCATE) // 21: TRUNCATE does
            .call(SYS_CLOSE, 3, 0, 0);
        let done = s.run();
        assert_eq!(done.exit, Exit::Code(0));
        assert_eq!(
            done.results,
            [
                3,
                5,
                5,
                err(EBADF),
                0,
                3,
                1,
                0,
                3,
                err(EINVAL),
                11,
                0,
                5,
                0,
                3,
                err(EBADF),
                0,
                err(ENOENT),
                err(EINVAL),
                3,
                0,
                3,
                0
            ]
        );
        // what the second to last `open` left: nothing - and before it, the file held "hello disk" + "h" + "hello"
        assert_eq!(disk_file("/made.txt").unwrap(), b"");
        fs::FS.lock().as_mut().unwrap().remove("/made.txt").unwrap();
    }

    #[test_case]
    fn what_a_program_wrote_is_on_the_disk_for_everyone() {
        let mut s = Script::new();
        let text = s.text(b"written by ring 3\n");
        s.open("/ring3.txt", WRITE | CREATE | TRUNCATE)
            .call(SYS_WRITE, 3, text, 18)
            .call(SYS_CLOSE, 3, 0, 0);
        assert_eq!(s.run().results, [3, 18, 0]);
        assert_eq!(disk_file("/ring3.txt").unwrap(), b"written by ring 3\n");
        fs::FS.lock().as_mut().unwrap().remove("/ring3.txt").unwrap();
    }

    #[test_case]
    fn one_call_moves_at_most_64_kib() {
        let mut s = Script::new();
        s.open("/big.bin", READ)
            .call(SYS_READ, 3, BUFFER, 1 << 30) // 1 GiB asked, 64 KiB come
            .call(SYS_READ, 3, BUFFER, 1 << 30) // the rest of the 100 000 bytes
            .call(SYS_READ, 3, BUFFER, 1 << 30) // nothing
            .open("/big0.bin", WRITE | CREATE | TRUNCATE)
            .call(SYS_WRITE, 4, BUFFER, 100_000) // 64 KiB are taken ...
            .call(SYS_WRITE, 4, BUFFER + 65_536, 100_000 - 65_536) // ... and the program asks again for the rest
            .call(SYS_CLOSE, 4, 0, 0);
        let done = s.run();
        assert_eq!(done.results, [3, 65_536, 100_000 - 65_536, 0, 4, 65_536, 34_464, 0]);
        // the second `read` wrote over the first one's buffer: its last bytes are the end of the file
        assert_eq!(
            done.buffer[..34_464],
            (65_536..100_000).map(|i| (i % 253) as u8).collect::<Vec<u8>>()[..]
        );
        assert_eq!(disk_file("/big0.bin").unwrap().len(), 100_000);
        fs::FS.lock().as_mut().unwrap().remove("/big0.bin").unwrap();
    }

    #[test_case]
    fn a_program_that_ends_closes_its_files() {
        assert_eq!(tables(), 0);
        let mut s = Script::new();
        s.open("/hello.txt", READ).open("/big.bin", READ); // never closed
        assert_eq!(s.run().exit, Exit::Code(0));
        assert_eq!(tables(), 0, "its table went with it");
        // and one that is killed with files open
        let mut s = Script::new();
        s.open("/hello.txt", READ).call(KILL, 0, 0, 0);
        let done = s.run();
        assert_eq!(done.exit, Exit::Killed("invalid opcode"));
        assert_eq!(done.results[0], 3);
        assert_eq!(tables(), 0);
    }

    #[test_case]
    fn a_system_call_runs_with_interrupts_on() {
        // the gate switched them off; a call that waits for the disk must let the timer and the disk's interrupt in
        let mut s = Script::new();
        s.open("/hello.txt", READ).call(SYS_READ, 3, BUFFER, 5);
        assert_eq!(s.run().results, [3, 5]);
        assert!(INTERRUPTS_ON_IN_READ.load(core::sync::atomic::Ordering::SeqCst));
    }

    #[test_case]
    fn two_programs_have_tables_of_their_own() {
        // both open the same file and read their own piece of it; each has its own offset and its own number 3
        let mut s1 = Script::new();
        s1.open("/hello.txt", READ).call(SYS_READ, 3, BUFFER, 5);
        let mut s2 = Script::new();
        s2.open("/hello.txt", READ)
            .call(SYS_SEEK, 3, 6, 0)
            .call(SYS_READ, 3, BUFFER, 4);
        let (p1, p2) = (s1.run(), s2.run());
        assert_eq!(p1.results, [3, 5]);
        assert_eq!(p2.results, [3, 6, 4]);
        assert_eq!(&p1.buffer[..5], b"Hello");
        assert_eq!(&p2.buffer[..4], b"from");
    }

    #[test_case]
    fn programs_from_the_disk_read_and_write_files() {
        user::OUTPUT.lock().clear();
        assert_eq!(user::run_file("/bin/cat").unwrap(), Exit::Code(0));
        assert_eq!(*user::OUTPUT.lock(), "Hello from the disk!\n");
        // copies the file 16 bytes at a time - a file of 21 bytes takes two reads and two writes
        assert_eq!(user::run_file("/bin/copy").unwrap(), Exit::Code(21));
        assert_eq!(disk_file("/copy.txt").unwrap(), b"Hello from the disk!\n");
        // a second time: TRUNCATE empties the copy first, so it does not grow
        assert_eq!(user::run_file("/bin/copy").unwrap(), Exit::Code(21));
        assert_eq!(disk_file("/copy.txt").unwrap(), b"Hello from the disk!\n");
    }

    // ---- chapter 27: pipes, `dup` and `dup2`, and descriptors that a child inherits

    #[test_case]
    fn a_pipe_carries_bytes_from_its_write_end_to_its_read_end() {
        let mut s = Script::new();
        let text = s.text(b"hello pipe");
        s.call(SYS_PIPE, BUFFER, 0, 0) // 0: the two descriptors are written to BUFFER
            .call(SYS_READ, 4, BUFFER + 64, 10) // 1: the write end cannot be read from
            .call(SYS_WRITE, 3, text, 10) // 2: nor can the read end be written to
            .call(SYS_WRITE, 4, text, 10) // 3
            .call(SYS_READ, 3, BUFFER + 64, 4) // 4: "hell" - a read gives what it is asked for
            .call(SYS_READ, 3, BUFFER + 68, 100) // 5: the rest: "o pipe"
            .call(SYS_SEEK, 3, 0, 0) // 6: a pipe has no places
            .call(SYS_CLOSE, 4, 0, 0) // 7: the last writer goes ...
            .call(SYS_READ, 3, BUFFER + 80, 10); // 8: ... and the read is the end of the file
        let done = s.run();
        assert_eq!(done.exit, Exit::Code(0));
        assert_eq!(done.results, [0, err(EBADF), err(EBADF), 10, 4, 6, err(ESPIPE), 0, 0]);
        assert_eq!(&done.buffer[0..8], &3u64.to_le_bytes());
        assert_eq!(&done.buffer[8..16], &4u64.to_le_bytes());
        assert_eq!(&done.buffer[64..74], b"hello pipe");
    }

    #[test_case]
    fn a_write_to_a_pipe_nobody_reads_is_an_error() {
        let mut s = Script::new();
        let text = s.text(b"x");
        s.call(SYS_PIPE, BUFFER, 0, 0)
            .call(SYS_CLOSE, 3, 0, 0) // the only reader goes
            .call(SYS_WRITE, 4, text, 1);
        let done = s.run();
        assert_eq!(done.results, [0, 0, err(EPIPE)]);
    }

    #[test_case]
    fn dup_and_dup2_make_second_descriptors_for_the_same_thing() {
        let mut s = Script::new();
        let text = s.text(b"ab");
        s.call(SYS_PIPE, BUFFER, 0, 0) // 0: 3 and 4
            .call(SYS_DUP, 4, 0, 0) // 1: 5 - the same write end
            .call(SYS_CLOSE, 4, 0, 0) // 2: one holder of the write end is left
            .call(SYS_WRITE, 5, text, 2) // 3: ... and it works
            .call(SYS_CLOSE, 5, 0, 0) // 4: now there is none
            .call(SYS_READ, 3, BUFFER + 64, 10) // 5: what was written is still there
            .call(SYS_READ, 3, BUFFER + 64, 10) // 6: and then the end
            .call(SYS_DUP2, 1, 1, 0) // 7: the same descriptor: nothing changes
            .call(SYS_DUP2, 1, 6, 0) // 8: 6 is the console, too
            .call(SYS_WRITE, 6, text, 2) // 9: "ab" on the screen
            .call(SYS_DUP2, 99, 7, 0) // 10: nothing to copy
            .call(SYS_DUP2, 1, 99, 0) // 11: nowhere to copy to
            .call(SYS_DUP, 99, 0, 0) // 12
            .call(SYS_DUP2, 6, 3, 0) // 13: 3 was the read end: it is closed, and now the screen
            .call(SYS_READ, 3, BUFFER + 64, 10); // 14: the screen is not for reading
        user::OUTPUT.lock().clear();
        let done = s.run();
        assert_eq!(
            done.results,
            [
                0,
                5,
                0,
                2,
                0,
                2,
                0,
                1,
                6,
                2,
                err(EBADF),
                err(EBADF),
                err(EBADF),
                3,
                err(EBADF)
            ]
        );
        assert_eq!(shown(), "ab");
    }

    #[test_case]
    fn a_failed_pipe_call_makes_nothing() {
        let kernel = 0xFFFF_FFFF_8000_0000u64;
        let mut s = Script::new();
        s.call(SYS_PIPE, kernel, 0, 0); // 0: nowhere to write the numbers
        for _ in 0..FILES - 1 {
            s.open("/hello.txt", READ); // 1 to 7: the descriptors 3 to 9 - the table has one free slot left
        }
        s.call(SYS_PIPE, BUFFER, 0, 0) // 8: a pipe needs two slots: nothing is made ...
            .open("/hello.txt", READ); // 9: ... so this one gets the last slot: 10
        let done = s.run();
        let mut expected = alloc::vec![err(EFAULT)];
        expected.extend((3..=9).map(|fd| fd as i64));
        expected.extend([err(EMFILE), 10]);
        assert_eq!(done.results, expected);
    }

    /// A program that ends gives up the pipe ends it holds - also if nobody has waited for it.
    #[test_case]
    fn the_ends_a_program_holds_are_given_up_when_it_ends() {
        let (read, write) = pipe::new();
        let fake = 1 << 40; // the id of no thread
        install(fake, [None, Some(Open::Pipe(write)), None]);
        assert_eq!(read.holders(), (1, 1));
        let copy = standard(fake); // what a child would get
        assert_eq!(read.holders(), (1, 2));
        forget(fake);
        assert_eq!(
            read.holders(),
            (1, 1),
            "the program's own end is gone, the child's copy is not"
        );
        drop(copy);
        assert_eq!(read.holders(), (1, 0));
        assert_eq!(tables(), 0);
    }

    /// The core of a shell's `a | b` - on one program: its output goes into a pipe for as long as a child is started.
    #[test_case]
    fn a_child_writes_into_the_pipe_that_was_its_output() {
        let mut s = Script::new();
        s.call(SYS_PIPE, BUFFER, 0, 0) // 0: 3 and 4
            .call(SYS_DUP, 1, 0, 0) // 1: 5: the screen, for later
            .call(SYS_DUP2, 4, 1, 0) // 2: from now on descriptor 1 is the pipe
            .spawn("/bin/echo", "hi there") // 3: the child gets a copy of it
            .call(WAIT_LAST, 0, 0, 0) // 4: echo exits with the length of its arguments
            .call(SYS_DUP2, 5, 1, 0) // 5: descriptor 1 is the screen again - the child has its own copy
            .call(SYS_CLOSE, 4, 0, 0) // 6: the parent is not a writer any more, and the child has ended
            .call(SYS_READ, 3, BUFFER + 64, 100) // 7: what echo wrote
            .call(SYS_READ, 3, BUFFER + 64, 100); // 8: and the end
        user::OUTPUT.lock().clear();
        let done = s.run();
        assert_eq!(done.exit, Exit::Code(0));
        assert_eq!(done.results[1..], [5, 1, done.results[3], 8, 1, 0, 8, 0]);
        assert_eq!(&done.buffer[64..72], b"hi there");
        assert_eq!(shown(), "", "echo wrote into the pipe, not to the screen");
    }

    /// The child has ended, and nobody has waited for it - the reader gets the end of the file all the same.
    #[test_case]
    fn the_end_of_the_file_does_not_wait_for_a_parent_that_waits() {
        let mut s = Script::new();
        s.call(SYS_PIPE, BUFFER, 0, 0)
            .call(SYS_DUP, 1, 0, 0) // 5
            .call(SYS_DUP2, 4, 1, 0)
            .spawn("/bin/echo", "abc") // no wait
            .call(SYS_DUP2, 5, 1, 0)
            .call(SYS_CLOSE, 4, 0, 0)
            .call(SYS_READ, 3, BUFFER + 64, 100) // waits for the child's three bytes
            .call(SYS_READ, 3, BUFFER + 64, 100); // the child ends: its descriptors close at once - the end
        let done = s.run();
        assert_eq!(done.exit, Exit::Code(0));
        assert_eq!(done.results[6..], [3, 0]);
    }
}
