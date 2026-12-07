//! Loads ELF executables, the program format the Rust compiler (and every
//! Unix) produces.
//!
//! An ELF file starts with a header that says where execution starts (the
//! entry point) and where the program headers are. Each program header of
//! type LOAD describes one segment: copy `filesz` bytes from file offset
//! `offset` to virtual address `vaddr`, then zero the rest up to `memsz`
//! (that's `.bss`). The loader does exactly that, into a user address space.
//! User programs are linked at a fixed address, so nothing is relocated.

use crate::memory::FRAME_SIZE;
use crate::paging::{self, USER_BASE};

pub type Result<T> = core::result::Result<T, &'static str>;

const MAGIC: [u8; 4] = [0x7f, b'E', b'L', b'F'];
const CLASS_64: u8 = 2;
const LITTLE_ENDIAN: u8 = 1;
const TYPE_EXECUTABLE: u16 = 2;
const MACHINE_X86_64: u16 = 0x3e;
const PT_LOAD: u32 = 1;
const PROGRAM_HEADER_SIZE: usize = 56;

/// Programs may occupy the first 8 MiB of user space. (The stack is at 16 MiB.)
const LOAD_END: u64 = USER_BASE + 0x80_0000;

const TRUNCATED: &str = "truncated ELF file";

/// Loads the executable `image` into address space `pml4`. Returns its entry
/// point. On failure, pages already mapped stay mapped; the caller frees the
/// whole address space.
pub fn load(pml4: u64, image: &[u8]) -> Result<u64> {
    if bytes::<4>(image, 0)? != MAGIC {
        return Err("not an ELF file");
    }
    if bytes::<2>(image, 4)? != [CLASS_64, LITTLE_ENDIAN]
        || u16_at(image, 16)? != TYPE_EXECUTABLE
        || u16_at(image, 18)? != MACHINE_X86_64
    {
        return Err("not an x86_64 executable");
    }
    let entry = u64_at(image, 24)?;
    let table_offset = u64_at(image, 32)? as usize;
    if u16_at(image, 54)? as usize != PROGRAM_HEADER_SIZE {
        return Err("unexpected program header size");
    }
    let count = u16_at(image, 56)? as usize;

    let table = image
        .get(table_offset..)
        .and_then(|rest| rest.get(..count * PROGRAM_HEADER_SIZE))
        .ok_or(TRUNCATED)?;
    for header in table.as_chunks::<PROGRAM_HEADER_SIZE>().0 {
        if u32_at(header, 0)? == PT_LOAD {
            load_segment(
                pml4,
                image,
                u64_at(header, 8)?,  // offset in the file
                u64_at(header, 16)?, // virtual address
                u64_at(header, 32)?, // size in the file
                u64_at(header, 40)?, // size in memory
            )?;
        }
    }
    if !(USER_BASE..LOAD_END).contains(&entry) {
        return Err("entry point outside user space");
    }
    Ok(entry)
}

/// Maps the pages of one segment and copies its bytes from the file.
fn load_segment(
    pml4: u64,
    image: &[u8],
    offset: u64,
    vaddr: u64,
    file_size: u64,
    mem_size: u64,
) -> Result<()> {
    if file_size > mem_size {
        return Err("bad segment sizes");
    }
    let end = vaddr.checked_add(mem_size).ok_or("bad segment address")?;
    if vaddr < USER_BASE || end > LOAD_END {
        return Err("segment outside user space");
    }
    let data = image
        .get(offset as usize..)
        .and_then(|rest| rest.get(..file_size as usize))
        .ok_or(TRUNCATED)?;

    // Map every page the segment touches. Two segments can share a page (one
    // ends and the next begins inside it), so keep pages already mapped.
    let mut page = vaddr & !(FRAME_SIZE - 1);
    while page < end {
        if paging::translate(pml4, page).is_none() {
            paging::map_new_user_page(pml4, page).ok_or("out of memory")?;
        }
        page += FRAME_SIZE;
    }

    // Copy page by page: neighboring virtual pages may be far apart in
    // physical memory. The rest of the segment (.bss) is already zero,
    // because new frames are zeroed.
    let mut done = 0;
    while done < data.len() {
        let addr = vaddr + done as u64;
        let n = (FRAME_SIZE - addr % FRAME_SIZE).min((data.len() - done) as u64) as usize;
        let phys = paging::translate(pml4, addr).ok_or("segment not mapped")?;
        // SAFETY: [phys, phys + n) lies inside one frame that was just mapped
        // for this process; the kernel reaches it through the identity map.
        unsafe { core::ptr::copy_nonoverlapping(data[done..].as_ptr(), phys as *mut u8, n) };
        done += n;
    }
    Ok(())
}

/// The `N` bytes at `offset`, or an error if the file is too short.
fn bytes<const N: usize>(image: &[u8], offset: usize) -> Result<[u8; N]> {
    image
        .get(offset..)
        .and_then(|rest| rest.first_chunk::<N>())
        .copied()
        .ok_or(TRUNCATED)
}

fn u16_at(image: &[u8], offset: usize) -> Result<u16> {
    Ok(u16::from_le_bytes(bytes(image, offset)?))
}

fn u32_at(image: &[u8], offset: usize) -> Result<u32> {
    Ok(u32::from_le_bytes(bytes(image, offset)?))
}

fn u64_at(image: &[u8], offset: usize) -> Result<u64> {
    Ok(u64::from_le_bytes(bytes(image, offset)?))
}
