//! The PS/2 keyboard. On every press and release the keyboard controller puts one byte at port 0x60 and raises
//! IRQ 1. The handler only moves the byte into a ring buffer - an interrupt handler should be quick - and
//! `read_key` takes bytes out and decodes them, outside the handler.

use crate::port::inb;
use crate::ringbuf::RingBuffer;
use crate::scancode::{Decoder, Key};
use crate::task::{self, Wait};
use spin::Mutex;

const DATA_PORT: u16 = 0x60;
const STATUS_PORT: u16 = 0x64;
const OUTPUT_FULL: u8 = 1 << 0; // status bit 0: a byte waits at the data port

/// The bytes the handler received and nobody has read yet. The handler and the kernel both lock it, so the kernel
/// takes it only with interrupts off: a handler that interrupts the lock's holder would wait for it forever.
static SCANCODES: Mutex<RingBuffer<128>> = Mutex::new(RingBuffer::new());
/// Only `read_key` uses the decoder - the handler never touches it.
static DECODER: Mutex<Decoder> = Mutex::new(Decoder::new());

/// Empties the controller: a byte that waits from before (a key pressed during boot) would be read by nobody, and
/// while one waits the controller sends no new one.
pub fn init() {
    for _ in 0..16 {
        if unsafe { inb(STATUS_PORT) } & OUTPUT_FULL == 0 {
            break;
        }
        unsafe { inb(DATA_PORT) };
    }
}

/// Called by the IRQ 1 handler: the byte into the buffer. If the buffer is full the byte is lost - better than
/// waiting inside an interrupt handler for somebody to read.
pub fn handle_interrupt() {
    accept(unsafe { inb(DATA_PORT) });
}

/// The scancodes of the left Control key and of C: Control + C is not a key for a program, it is a signal (chapter 28).
const CONTROL_DOWN: u8 = 0x1D;
const CONTROL_UP: u8 = 0x9D;
const C_DOWN: u8 = 0x2E;
static CONTROL_HELD: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);

/// What the handler does with a byte from the keyboard: Ctrl+C sends `SIGINT` to the children of the foreground process
/// and goes no further; everything else is put into the buffer.
fn accept(byte: u8) {
    match byte {
        CONTROL_DOWN => CONTROL_HELD.store(true, core::sync::atomic::Ordering::Relaxed),
        CONTROL_UP => CONTROL_HELD.store(false, core::sync::atomic::Ordering::Relaxed),
        C_DOWN if CONTROL_HELD.load(core::sync::atomic::Ordering::Relaxed) => {
            crate::signal::interrupt_foreground();
            return;
        }
        _ => {}
    }
    SCANCODES.lock().push(byte);
    task::wake(Wait::Input); // the thread that waits in `read_key`, if there is one
}

/// Like `read_key`, but `cancel` is asked whenever the thread wakes up: if it says yes the wait ends with `None` (chapter 28:
/// a signal came for the program that waits).
pub fn read_key_unless(cancel: impl Fn() -> bool) -> Option<Key> {
    loop {
        let byte = task::wait_for(Wait::Input, || {
            if cancel() {
                Some(None)
            } else {
                SCANCODES.lock().pop().map(Some)
            }
        })?;
        if let Some(key) = DECODER.lock().feed(byte) {
            return Some(key);
        }
    }
}

/// Waits for the next key that types something. Since chapter 13 the thread blocks while there is none, and the
/// keyboard handler wakes it.
pub fn read_key() -> Key {
    loop {
        let byte = task::wait_for(Wait::Input, || SCANCODES.lock().pop());
        if let Some(key) = DECODER.lock().feed(byte) {
            return key;
        }
    }
}

/// Puts a byte into the buffer as if the keyboard had sent it - for the tests. A real keyboard cannot type faster than
/// a program reads: when the buffer (128 bytes) is full this waits for the reader (chapter 27: the lines of the shell
/// tests are longer than the buffer).
#[cfg(test)]
fn inject(byte: u8) {
    while !crate::interrupts::without_interrupts(|| SCANCODES.lock().push(byte)) {
        task::wake(Wait::Input);
        crate::time::sleep_ms(1);
    }
    task::wake(Wait::Input); // like the handler: whoever waits for a key may go on
}

/// Presses and releases Ctrl+C, through the same function as the interrupt handler calls (chapter 28).
#[cfg(test)]
pub(crate) fn press_ctrl_c() {
    for byte in [CONTROL_DOWN, C_DOWN, C_DOWN | 0x80, CONTROL_UP] {
        accept(byte);
    }
}

/// Types `text` as the keyboard would send it (chapter 26): the codes of each character - Shift around a capital -
/// with `\n` as Enter and `\x08` as Backspace. Found by asking the decoder, so the table exists only once.
#[cfg(test)]
pub(crate) fn type_text(text: &str) {
    use crate::scancode::Decoder;
    for c in text.chars() {
        let key = match c {
            '\n' => Key::Enter,
            '\x08' => Key::Backspace,
            c => Key::Char(c),
        };
        let mut found = None;
        'search: for shift in [false, true] {
            for code in 1u8..0x40 {
                let mut decoder = Decoder::new();
                if shift {
                    decoder.feed(0x2A);
                }
                if decoder.feed(code) == Some(key) {
                    found = Some((shift, code));
                    break 'search;
                }
            }
        }
        let (shift, code) = found.expect("a key for every character the tests type");
        if shift {
            inject(0x2A);
        }
        inject(code);
        inject(code | 0x80);
        if shift {
            inject(0xAA);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test_case]
    fn bytes_in_the_buffer_become_keys() {
        // Shift+h, i, Enter - each press followed by its release
        for byte in [0x2A, 0x23, 0xA3, 0xAA, 0x17, 0x97, 0x1C, 0x9C] {
            inject(byte);
        }
        assert_eq!(read_key(), Key::Char('H'));
        assert_eq!(read_key(), Key::Char('i'));
        assert_eq!(read_key(), Key::Enter);
    }
}
