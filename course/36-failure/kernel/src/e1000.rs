//! A network card: Intel 8254x ("e1000"), as QEMU emulates it (`-device e1000`, the 82540EM, PCI 8086:100E).
//!
//! The card and the kernel exchange Ethernet frames through **DMA** - the card reads and writes RAM by itself - with two
//! rings of 16-byte *descriptors*, as the SATA controller of chapter 17 did with its command list:
//! - **receive:** each descriptor points to a 2 KiB buffer. The card fills the buffers in order, starting at the *head*
//!   (`RDH`), and sets the bit "descriptor done" (DD) in each descriptor it has filled. The kernel reads what is there, gives
//!   the descriptor back by moving the *tail* (`RDT`) - the card may use every descriptor up to the tail, and the tail is
//!   always one before the head when all buffers are free;
//! - **transmit:** the kernel fills a descriptor (buffer address, length, "end of packet" + "insert the CRC" + "report
//!   status") and moves the tail (`TDT`) behind it; the card sends the frame and sets DD.
//!
//! This driver *polls*: it asks the descriptors whether they are done, and never takes an interrupt. The card's interrupt line (INTA#)
//! reaches the I/O APIC at an input that ACPI's AML tables (`_PRT`) describe - and the kernel reads no AML. (The reference
//! kernel finds the input by trying; here polling does the work, and a ping is a few milliseconds.)
//!
//! The register offsets and bits are those of Intel's manual for the 8254x, checked against the header of Linux's `e1000`
//! driver (`e1000_hw.h`) and QEMU's `hw/net/e1000.c`; this driver is the reference kernel's, made smaller.

use crate::mem::{PAGE_SIZE, PhysAddr};
use crate::net::Link;
use crate::{paging, pci, pmm};
use alloc::vec::Vec;
use core::sync::atomic::{Ordering, fence};

const REG_CTRL: u64 = 0x0000;
const REG_STATUS: u64 = 0x0008;
const REG_EERD: u64 = 0x0014;
const REG_ICR: u64 = 0x00C0;
const REG_IMC: u64 = 0x00D8;
const REG_RCTL: u64 = 0x0100;
const REG_TCTL: u64 = 0x0400;
const REG_TIPG: u64 = 0x0410;
const REG_RDBAL: u64 = 0x2800;
const REG_RDBAH: u64 = 0x2804;
const REG_RDLEN: u64 = 0x2808;
const REG_RDH: u64 = 0x2810;
const REG_RDT: u64 = 0x2818;
const REG_TDBAL: u64 = 0x3800;
const REG_TDBAH: u64 = 0x3804;
const REG_TDLEN: u64 = 0x3808;
const REG_TDH: u64 = 0x3810;
const REG_TDT: u64 = 0x3818;
const REG_MTA: u64 = 0x5200;
const REG_RAL0: u64 = 0x5400;
const REG_RAH0: u64 = 0x5404;
/// The registers we use end before this offset: six pages of them are mapped.
const REGISTER_PAGES: u64 = 6;

const CTRL_SLU: u32 = 1 << 6; // set link up
const CTRL_RST: u32 = 1 << 26; // reset the whole card
const STATUS_LU: u32 = 1 << 1; // link up
const RCTL_EN: u32 = 1 << 1; // receiver enabled
const RCTL_BAM: u32 = 1 << 15; // accept broadcast frames
const RCTL_SECRC: u32 = 1 << 26; // strip the CRC from what we get
const TCTL_EN: u32 = 1 << 1; // transmitter enabled
const TCTL_PSP: u32 = 1 << 3; // pad frames shorter than 64 bytes
const CMD_EOP: u8 = 1 << 0; // the frame ends in this descriptor
const CMD_IFCS: u8 = 1 << 1; // the card adds the CRC
const CMD_RS: u8 = 1 << 3; // report: set DD when sent
const STATUS_DD: u8 = 1 << 0; // descriptor done
const STATUS_EOP: u8 = 1 << 1; // (receive) the frame ends in this buffer

const RX_COUNT: usize = 32;
const TX_COUNT: usize = 8;
const BUFFER_SIZE: usize = 2048;

/// The most a frame can be: a buffer.
pub const MAX_FRAME: usize = BUFFER_SIZE;

#[repr(C)]
#[derive(Clone, Copy)]
struct RxDescriptor {
    buffer: u64,
    length: u16,
    checksum: u16,
    status: u8,
    errors: u8,
    special: u16,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct TxDescriptor {
    buffer: u64,
    length: u16,
    checksum_offset: u8,
    command: u8,
    status: u8,
    checksum_start: u8,
    special: u16,
}

const _: () = assert!(size_of::<RxDescriptor>() == 16 && size_of::<TxDescriptor>() == 16);

pub struct E1000 {
    /// The registers, at their address in the kernel's memory.
    registers: u64,
    mac: [u8; 6],
    rx_ring: PhysAddr,
    rx_buffers: [PhysAddr; RX_COUNT],
    rx_next: usize,
    tx_ring: PhysAddr,
    tx_buffers: [PhysAddr; TX_COUNT],
    tx_next: usize,
    pub rx_frames: u64,
    pub tx_frames: u64,
}

impl E1000 {
    fn read(&self, register: u64) -> u32 {
        unsafe { ((self.registers + register) as *const u32).read_volatile() }
    }

    fn write(&self, register: u64, value: u32) {
        unsafe { ((self.registers + register) as *mut u32).write_volatile(value) }
    }

    fn rx_descriptor(&self, index: usize) -> *mut RxDescriptor {
        (self.rx_ring.to_virt() as *mut RxDescriptor).wrapping_add(index)
    }

    fn tx_descriptor(&self, index: usize) -> *mut TxDescriptor {
        (self.tx_ring.to_virt() as *mut TxDescriptor).wrapping_add(index)
    }

    /// Finds the card on the PCI bus, resets it and starts it.
    pub fn start() -> Result<E1000, &'static str> {
        let device = pci::enumerate()
            .into_iter()
            .find(|device| device.vendor == 0x8086 && device.device == 0x100E)
            .ok_or("no e1000 card (start QEMU with -device e1000)")?;
        let bar = device.memory_bar(0).ok_or("the e1000's BAR 0 is not a memory BAR")?;
        device.enable_dma();
        for page in 0..REGISTER_PAGES {
            paging::map_device(PhysAddr(bar + page * PAGE_SIZE)).map_err(|_| "cannot map the e1000's registers")?;
        }
        let frame = || pmm::alloc_frame_zeroed().ok_or("out of memory for the e1000's rings");
        let mut card = E1000 {
            registers: PhysAddr(bar).to_virt(),
            mac: [0; 6],
            rx_ring: frame()?,
            rx_buffers: [PhysAddr(0); RX_COUNT],
            rx_next: 0,
            tx_ring: frame()?,
            tx_buffers: [PhysAddr(0); TX_COUNT],
            tx_next: 0,
            rx_frames: 0,
            tx_frames: 0,
        };
        // a frame of memory holds two buffers of 2 KiB
        for pair in 0..RX_COUNT / 2 {
            let memory = frame()?;
            card.rx_buffers[2 * pair] = memory;
            card.rx_buffers[2 * pair + 1] = PhysAddr(memory.0 + BUFFER_SIZE as u64);
        }
        for pair in 0..TX_COUNT / 2 {
            let memory = frame()?;
            card.tx_buffers[2 * pair] = memory;
            card.tx_buffers[2 * pair + 1] = PhysAddr(memory.0 + BUFFER_SIZE as u64);
        }
        card.reset_and_start();
        Ok(card)
    }

    fn reset_and_start(&mut self) {
        self.write(REG_IMC, 0xFFFF_FFFF); // no interrupts: this driver polls
        self.write(REG_CTRL, self.read(REG_CTRL) | CTRL_RST);
        for _ in 0..1_000_000 {
            if self.read(REG_CTRL) & CTRL_RST == 0 {
                break;
            }
            core::hint::spin_loop();
        }
        self.write(REG_IMC, 0xFFFF_FFFF);
        self.read(REG_ICR); // reading clears what was pending
        self.write(REG_CTRL, self.read(REG_CTRL) | CTRL_SLU);
        self.mac = self.read_mac();
        for entry in 0..128 {
            self.write(REG_MTA + entry * 4, 0); // no multicast
        }

        for index in 0..RX_COUNT {
            let descriptor = RxDescriptor {
                buffer: self.rx_buffers[index].0,
                length: 0,
                checksum: 0,
                status: 0,
                errors: 0,
                special: 0,
            };
            unsafe { self.rx_descriptor(index).write_volatile(descriptor) };
        }
        self.write(REG_RDBAL, self.rx_ring.0 as u32);
        self.write(REG_RDBAH, (self.rx_ring.0 >> 32) as u32);
        self.write(REG_RDLEN, (RX_COUNT * 16) as u32);
        self.write(REG_RDH, 0);
        self.write(REG_RDT, (RX_COUNT - 1) as u32); // every buffer but one belongs to the card
        self.write(REG_RCTL, RCTL_EN | RCTL_BAM | RCTL_SECRC); // buffer size bits 00: 2048 bytes

        for index in 0..TX_COUNT {
            let descriptor = TxDescriptor {
                buffer: self.tx_buffers[index].0,
                length: 0,
                checksum_offset: 0,
                command: 0,
                status: STATUS_DD, // "done" means "free" for a descriptor that was never used
                checksum_start: 0,
                special: 0,
            };
            unsafe { self.tx_descriptor(index).write_volatile(descriptor) };
        }
        self.write(REG_TDBAL, self.tx_ring.0 as u32);
        self.write(REG_TDBAH, (self.tx_ring.0 >> 32) as u32);
        self.write(REG_TDLEN, (TX_COUNT * 16) as u32);
        self.write(REG_TDH, 0);
        self.write(REG_TDT, 0);
        // collision threshold 0x10 and distance 0x40: the values the manual gives for full duplex
        self.write(REG_TCTL, TCTL_EN | TCTL_PSP | (0x10 << 4) | (0x40 << 12));
        self.write(REG_TIPG, 0x0060_200A);
    }

    /// The card's MAC address: QEMU puts it into the receive address registers at reset; a real card has it in its
    /// EEPROM.
    fn read_mac(&self) -> [u8; 6] {
        let (low, high) = (self.read(REG_RAL0), self.read(REG_RAH0));
        if low != 0 {
            let (low, high) = (low.to_le_bytes(), high.to_le_bytes());
            return [low[0], low[1], low[2], low[3], high[0], high[1]];
        }
        let mut mac = [0u8; 6];
        for word in 0..3u32 {
            self.write(REG_EERD, 1 | (word << 8)); // start a read of word `word`
            let mut value = self.read(REG_EERD);
            while value & (1 << 4) == 0 {
                value = self.read(REG_EERD); // bit 4: done
            }
            mac[word as usize * 2..word as usize * 2 + 2].copy_from_slice(&((value >> 16) as u16).to_le_bytes());
        }
        mac
    }

    pub fn link_up(&self) -> bool {
        self.read(REG_STATUS) & STATUS_LU != 0
    }

    /// The place of the card on the PCI bus, for `netinfo`.
    pub fn pci_location() -> Option<pci::Location> {
        pci::enumerate()
            .into_iter()
            .find(|device| device.vendor == 0x8086 && device.device == 0x100E)
            .map(|device| device.location)
    }
}

impl Link for E1000 {
    fn mac(&self) -> [u8; 6] {
        self.mac
    }

    /// Queues one frame (without the CRC, which the card adds) and gives it to the card.
    fn send(&mut self, frame: &[u8]) -> Result<(), &'static str> {
        if frame.len() > MAX_FRAME {
            return Err("frame too long");
        }
        let index = self.tx_next;
        let descriptor = self.tx_descriptor(index);
        // the card must be done with this one - it has had a full lap of the ring to do it
        let mut tries = 0u32;
        while unsafe { (*descriptor).status } & STATUS_DD == 0 {
            fence(Ordering::Acquire);
            tries += 1;
            if tries > 10_000_000 {
                return Err("the card does not send");
            }
            core::hint::spin_loop();
        }
        let buffer = self.tx_buffers[index].to_virt() as *mut u8;
        unsafe { core::ptr::copy_nonoverlapping(frame.as_ptr(), buffer, frame.len()) };
        let filled = TxDescriptor {
            buffer: self.tx_buffers[index].0,
            length: frame.len() as u16,
            checksum_offset: 0,
            command: CMD_EOP | CMD_IFCS | CMD_RS,
            status: 0,
            checksum_start: 0,
            special: 0,
        };
        unsafe { descriptor.write_volatile(filled) };
        fence(Ordering::Release); // the descriptor is written before the card is told
        self.tx_next = (index + 1) % TX_COUNT;
        self.write(REG_TDT, self.tx_next as u32);
        self.tx_frames += 1;
        Ok(())
    }

    /// The next frame the card has received (without the CRC), or `None`.
    fn receive(&mut self) -> Option<Vec<u8>> {
        loop {
            let index = self.rx_next;
            let descriptor = unsafe { self.rx_descriptor(index).read_volatile() };
            if descriptor.status & STATUS_DD == 0 {
                return None;
            }
            fence(Ordering::Acquire); // the buffer is read after the status that says it is there
            let length = (descriptor.length as usize).min(BUFFER_SIZE);
            let buffer = self.rx_buffers[index].to_virt() as *const u8;
            let data = unsafe { core::slice::from_raw_parts(buffer, length) }.to_vec();
            let complete = descriptor.status & STATUS_EOP != 0;
            let free = RxDescriptor {
                buffer: self.rx_buffers[index].0,
                length: 0,
                checksum: 0,
                status: 0,
                errors: 0,
                special: 0,
            };
            unsafe { self.rx_descriptor(index).write_volatile(free) };
            fence(Ordering::Release);
            self.write(REG_RDT, index as u32); // the buffer is the card's again
            self.rx_next = (index + 1) % RX_COUNT;
            if complete {
                self.rx_frames += 1;
                return Some(data);
            }
            // a frame in several buffers: we make none, and a longer one than a buffer is not for us - look at the next
        }
    }
}
