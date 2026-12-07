//! ATA disk driver (PIO mode: the CPU copies every byte through an I/O port).
//!
//! Drives the second disk on the primary ATA bus ("primary slave"), which
//! holds the file system. The boot disk is the first one ("primary master").
//! The driver polls the status register instead of using IRQ 14.

use crate::port::Port;
use crate::spinlock::Spinlock;

pub const SECTOR_SIZE: usize = 512;

const DATA: Port = Port::new(0x1f0); // 16-bit data
const ERROR: Port = Port::new(0x1f1);
const SECTOR_COUNT: Port = Port::new(0x1f2);
const LBA_LOW: Port = Port::new(0x1f3);
const LBA_MID: Port = Port::new(0x1f4);
const LBA_HIGH: Port = Port::new(0x1f5);
const DRIVE: Port = Port::new(0x1f6); // drive select + LBA bits 24-27
const STATUS: Port = Port::new(0x1f7); // read: status, write: command
const COMMAND: Port = Port::new(0x1f7);
const CONTROL: Port = Port::new(0x3f6); // read: alternate status

const STATUS_ERR: u8 = 1 << 0;
const STATUS_DRQ: u8 = 1 << 3; // ready to transfer data
const STATUS_DF: u8 = 1 << 5; // drive fault
const STATUS_BSY: u8 = 1 << 7;

const CMD_READ: u8 = 0x20;
const CMD_WRITE: u8 = 0x30;
const CMD_FLUSH: u8 = 0xe7;
const CMD_IDENTIFY: u8 = 0xec;

/// 0xE0 selects LBA mode on the master; bit 4 picks the slave.
const SELECT_SLAVE_LBA: u8 = 0xf0;

/// One request at a time: the controller has a single set of registers.
static LOCK: Spinlock<()> = Spinlock::new(());

pub type Result<T> = core::result::Result<T, &'static str>;

/// The disk's model name and size, from IDENTIFY.
pub struct DiskInfo {
    pub model: [u8; 40],
    pub sectors: u32,
}

/// Waits until the drive isn't busy, then checks for errors.
fn wait_ready() -> Result<()> {
    for _ in 0..1_000_000 {
        // SAFETY: reading the status register has no side effects beyond
        // acknowledging an interrupt, which is masked anyway.
        let status = unsafe { STATUS.read() };
        if status == 0xff {
            return Err("no disk");
        }
        if status & STATUS_BSY == 0 {
            if status & (STATUS_ERR | STATUS_DF) != 0 {
                return Err("disk error");
            }
            return Ok(());
        }
        core::hint::spin_loop();
    }
    Err("disk timeout")
}

/// Waits until the drive has data for us (or wants data from us).
fn wait_drq() -> Result<()> {
    wait_ready()?;
    // SAFETY: as in wait_ready.
    if unsafe { STATUS.read() } & STATUS_DRQ == 0 {
        return Err("disk not ready for data");
    }
    Ok(())
}

/// Selects the drive and sector `lba`, then sends `command` for one sector.
fn start(command: u8, lba: u32) -> Result<()> {
    if lba >= 1 << 28 {
        return Err("sector number too large");
    }
    // SAFETY: these are the primary ATA bus registers; writing them only
    // sets up the next command for the data disk. Setting bit 1 of CONTROL
    // (nIEN) stops the drive from raising IRQ 14, since we poll.
    unsafe {
        CONTROL.write(0x02);
        DRIVE.write(SELECT_SLAVE_LBA | ((lba >> 24) & 0x0f) as u8);
        // After selecting a drive, wait ~400 ns: 4 reads of the status port.
        for _ in 0..4 {
            CONTROL.read();
        }
        ERROR.write(0); // "features": none
        SECTOR_COUNT.write(1);
        LBA_LOW.write(lba as u8);
        LBA_MID.write((lba >> 8) as u8);
        LBA_HIGH.write((lba >> 16) as u8);
        COMMAND.write(command);
    }
    Ok(())
}

/// Reads sector `lba` into `buf`.
pub fn read_sector(lba: u32, buf: &mut [u8; SECTOR_SIZE]) -> Result<()> {
    let _guard = LOCK.lock();
    wait_ready()?;
    start(CMD_READ, lba)?;
    wait_drq()?;
    for pair in buf.as_chunks_mut::<2>().0 {
        // SAFETY: the drive has a sector ready (DRQ), 256 16-bit words of it.
        *pair = unsafe { DATA.read_u16() }.to_le_bytes();
    }
    Ok(())
}

/// Writes `buf` to sector `lba` and waits until it is on the disk.
pub fn write_sector(lba: u32, buf: &[u8; SECTOR_SIZE]) -> Result<()> {
    let _guard = LOCK.lock();
    wait_ready()?;
    start(CMD_WRITE, lba)?;
    wait_drq()?;
    for pair in buf.as_chunks::<2>().0 {
        // SAFETY: the drive is waiting for a sector (DRQ), 256 16-bit words.
        unsafe { DATA.write_u16(u16::from_le_bytes(*pair)) };
    }
    // SAFETY: CACHE FLUSH makes the drive store what it has buffered.
    unsafe { COMMAND.write(CMD_FLUSH) };
    wait_ready()
}

/// Asks the drive what it is. Fails if there is no data disk.
pub fn identify() -> Result<DiskInfo> {
    let _guard = LOCK.lock();
    // SAFETY: selecting the drive and sending IDENTIFY only makes the drive
    // prepare 512 bytes describing itself.
    unsafe {
        DRIVE.write(SELECT_SLAVE_LBA);
        for _ in 0..4 {
            CONTROL.read();
        }
        SECTOR_COUNT.write(0);
        LBA_LOW.write(0);
        LBA_MID.write(0);
        LBA_HIGH.write(0);
        COMMAND.write(CMD_IDENTIFY);
        if STATUS.read() == 0 {
            return Err("no disk");
        }
    }
    wait_drq()?;
    let mut words = [0u16; 256];
    for word in words.iter_mut() {
        // SAFETY: IDENTIFY data is ready (DRQ): 256 words.
        *word = unsafe { DATA.read_u16() };
    }
    // The model name is words 27-46, two ASCII characters per word, high
    // byte first.
    let mut model = [0u8; 40];
    for (i, word) in words[27..47].iter().enumerate() {
        model[i * 2..i * 2 + 2].copy_from_slice(&word.to_be_bytes());
    }
    // Words 60-61: the number of sectors reachable with 28-bit LBA.
    let sectors = words[60] as u32 | (words[61] as u32) << 16;
    Ok(DiskInfo { model, sectors })
}
