use alloc::collections::BTreeSet;

use x86_64::VirtAddr;
use x86_64::structures::paging::{FrameAllocator, OffsetPageTable, Page, Size4KiB};

use crate::memory;

const PAGE_SIZE: u64 = 4096;

/// Exclusive top address of the initial Ring 3 user stack (16-byte aligned).
pub const USER_STACK_TOP: u64 = 0x0000_0080_0020_0000;
/// Number of 4 KiB pages mapped for the Ring 3 user stack (16 KiB).
pub const USER_STACK_PAGES: usize = 4;

const USER_STACK_GUARD_START: u64 = USER_STACK_TOP - ((USER_STACK_PAGES as u64 + 1) * PAGE_SIZE);

const ELF_MAGIC: [u8; 4] = [0x7F, b'E', b'L', b'F'];
const ELFCLASS64: u8 = 2;
const ELFDATA2LSB: u8 = 1;
const ET_EXEC: u16 = 2;
const EM_X86_64: u16 = 62;
const PT_LOAD: u32 = 1;
const PF_X: u32 = 0x1;
const PF_W: u32 = 0x2;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ElfError {
    TooSmall,
    InvalidMagic,
    UnsupportedClass,
    UnsupportedEndianness,
    UnsupportedType,
    UnsupportedMachine,
    InvalidProgramHeader,
    OutOfUserSpace,
    SegmentOverlap,
    MapFailed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Elf64Header {
    pub entry: u64,
    pub phoff: u64,
    pub phentsize: u16,
    pub phnum: u16,
}

#[derive(Debug, Clone, Copy)]
struct ProgramHeader64 {
    p_type: u32,
    p_flags: u32,
    p_offset: u64,
    p_vaddr: u64,
    p_filesz: u64,
    p_memsz: u64,
}

#[derive(Debug, Clone, Copy)]
pub struct LoadedElf {
    pub entry: VirtAddr,
    pub stack_top: VirtAddr,
}

fn read_u16_le(bytes: &[u8], offset: usize) -> Result<u16, ElfError> {
    let slice = bytes
        .get(offset..offset + 2)
        .ok_or(ElfError::InvalidProgramHeader)?;
    Ok(u16::from_le_bytes([slice[0], slice[1]]))
}

fn read_u32_le(bytes: &[u8], offset: usize) -> Result<u32, ElfError> {
    let slice = bytes
        .get(offset..offset + 4)
        .ok_or(ElfError::InvalidProgramHeader)?;
    Ok(u32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]))
}

fn read_u64_le(bytes: &[u8], offset: usize) -> Result<u64, ElfError> {
    let slice = bytes
        .get(offset..offset + 8)
        .ok_or(ElfError::InvalidProgramHeader)?;
    Ok(u64::from_le_bytes([
        slice[0], slice[1], slice[2], slice[3], slice[4], slice[5], slice[6], slice[7],
    ]))
}

fn is_valid_user_range(start: u64, len: u64) -> bool {
    let user_start = abi::USER_SPACE_START as u64;
    let user_end = abi::USER_SPACE_END as u64;
    if start < user_start {
        return false;
    }
    let Some(end) = start.checked_add(len) else {
        return false;
    };
    end <= user_end
}

/// Validates a static ELF64 x86_64 header without touching page tables.
pub fn validate_elf_header(bytes: &[u8]) -> Result<Elf64Header, ElfError> {
    if bytes.len() < 64 {
        return Err(ElfError::TooSmall);
    }
    if bytes[0..4] != ELF_MAGIC {
        return Err(ElfError::InvalidMagic);
    }
    if bytes[4] != ELFCLASS64 {
        return Err(ElfError::UnsupportedClass);
    }
    if bytes[5] != ELFDATA2LSB {
        return Err(ElfError::UnsupportedEndianness);
    }

    let e_type = read_u16_le(bytes, 16)?;
    if e_type != ET_EXEC {
        return Err(ElfError::UnsupportedType);
    }
    let e_machine = read_u16_le(bytes, 18)?;
    if e_machine != EM_X86_64 {
        return Err(ElfError::UnsupportedMachine);
    }

    let entry = read_u64_le(bytes, 24)?;
    if !is_valid_user_range(entry, 1) {
        return Err(ElfError::OutOfUserSpace);
    }

    let phoff = read_u64_le(bytes, 32)?;
    let phentsize = read_u16_le(bytes, 54)?;
    let phnum = read_u16_le(bytes, 56)?;

    if phnum == 0 || phentsize < 56 {
        return Err(ElfError::InvalidProgramHeader);
    }
    let table_bytes = u64::from(phentsize)
        .checked_mul(u64::from(phnum))
        .ok_or(ElfError::InvalidProgramHeader)?;
    let table_end = phoff
        .checked_add(table_bytes)
        .ok_or(ElfError::InvalidProgramHeader)?;
    if table_end > bytes.len() as u64 {
        return Err(ElfError::InvalidProgramHeader);
    }

    Ok(Elf64Header {
        entry,
        phoff,
        phentsize,
        phnum,
    })
}

fn parse_program_header(bytes: &[u8], offset: usize) -> Result<ProgramHeader64, ElfError> {
    Ok(ProgramHeader64 {
        p_type: read_u32_le(bytes, offset)?,
        p_flags: read_u32_le(bytes, offset + 4)?,
        p_offset: read_u64_le(bytes, offset + 8)?,
        p_vaddr: read_u64_le(bytes, offset + 16)?,
        p_filesz: read_u64_le(bytes, offset + 32)?,
        p_memsz: read_u64_le(bytes, offset + 40)?,
    })
}

/// Validates and loads a static x86_64 ELF64 binary into Ring 3 user space,
/// writing segment contents via the kernel's physical-memory alias so read-only
/// segments remain non-writable in Ring 3, and maps a guarded 16 KiB user stack.
///
/// # Safety
/// Must be called from Ring 0 with valid initialized `mapper` and
/// `frame_allocator`, and the target ELF virtual address region + `USER_STACK`
/// must not already be mapped.
pub unsafe fn load_elf(
    bytes: &[u8],
    mapper: &mut OffsetPageTable<'static>,
    frame_allocator: &mut impl FrameAllocator<Size4KiB>,
) -> Result<LoadedElf, ElfError> {
    let header = validate_elf_header(bytes)?;

    // Pass 1: validate every PT_LOAD segment completely before mutating page tables.
    let mut planned_pages = BTreeSet::new();
    let mut load_count = 0usize;

    for i in 0..usize::from(header.phnum) {
        let ph_off = header.phoff as usize + i * usize::from(header.phentsize);
        let ph = parse_program_header(bytes, ph_off)?;
        if ph.p_type != PT_LOAD || ph.p_memsz == 0 {
            continue;
        }
        load_count += 1;

        if ph.p_filesz > ph.p_memsz {
            return Err(ElfError::InvalidProgramHeader);
        }
        let file_end = ph
            .p_offset
            .checked_add(ph.p_filesz)
            .ok_or(ElfError::InvalidProgramHeader)?;
        if file_end > bytes.len() as u64 {
            return Err(ElfError::InvalidProgramHeader);
        }
        if !is_valid_user_range(ph.p_vaddr, ph.p_memsz) {
            return Err(ElfError::OutOfUserSpace);
        }

        let seg_start_page = ph.p_vaddr & !0xFFF;
        let seg_end_byte = ph
            .p_vaddr
            .checked_add(ph.p_memsz - 1)
            .ok_or(ElfError::OutOfUserSpace)?;
        let seg_end_page = seg_end_byte & !0xFFF;

        let mut page_addr = seg_start_page;
        while page_addr <= seg_end_page {
            if (USER_STACK_GUARD_START..USER_STACK_TOP).contains(&page_addr) {
                return Err(ElfError::SegmentOverlap);
            }
            if !planned_pages.insert(page_addr) {
                return Err(ElfError::SegmentOverlap);
            }
            page_addr = page_addr.checked_add(PAGE_SIZE).ok_or(ElfError::OutOfUserSpace)?;
        }
    }

    if load_count == 0 {
        return Err(ElfError::InvalidProgramHeader);
    }

    // Pass 2: map each validated segment with exact W^X permissions and copy data
    // through Ring 0's direct physical-memory alias.
    for i in 0..usize::from(header.phnum) {
        let ph_off = header.phoff as usize + i * usize::from(header.phentsize);
        let ph = parse_program_header(bytes, ph_off)?;
        if ph.p_type != PT_LOAD || ph.p_memsz == 0 {
            continue;
        }

        let writable = ph.p_flags & PF_W != 0;
        let executable = ph.p_flags & PF_X != 0;
        let seg_start_page = ph.p_vaddr & !0xFFF;
        let seg_end_page = (ph.p_vaddr + ph.p_memsz - 1) & !0xFFF;
        let seg_file_vaddr_end = ph.p_vaddr + ph.p_filesz;

        let mut page_addr = seg_start_page;
        while page_addr <= seg_end_page {
            let page = Page::<Size4KiB>::containing_address(VirtAddr::new(page_addr));
            // SAFETY: `page_addr` was validated in Pass 1 to lie strictly within
            // `[USER_SPACE_START, USER_SPACE_END)` and not overlap any other page.
            let frame = unsafe {
                memory::map_user_page_with_flags(
                    mapper,
                    frame_allocator,
                    page,
                    writable,
                    executable,
                )
            }
            .map_err(|_| ElfError::MapFailed)?;

            let frame_virt =
                memory::phys_to_virt(frame.start_address()).ok_or(ElfError::MapFailed)?;

            // SAFETY: `frame` is a newly allocated exclusive 4 KiB physical frame
            // mapped writable in Ring 0 at `frame_virt`. Zeroing the entire frame
            // initializes `.bss` and prevents leaking prior physical memory to Ring 3.
            unsafe {
                core::ptr::write_bytes(frame_virt.as_mut_ptr::<u8>(), 0, PAGE_SIZE as usize);
            }

            let copy_start = page_addr.max(ph.p_vaddr);
            let copy_end = (page_addr + PAGE_SIZE).min(seg_file_vaddr_end);
            if copy_start < copy_end {
                let copy_len = (copy_end - copy_start) as usize;
                let dst_offset = (copy_start - page_addr) as usize;
                let src_offset = (ph.p_offset + (copy_start - ph.p_vaddr)) as usize;
                let src_slice = &bytes[src_offset..src_offset + copy_len];

                // SAFETY: `dst_offset + copy_len <= PAGE_SIZE` by construction
                // (`copy_start >= page_addr` and `copy_end <= page_addr + PAGE_SIZE`),
                // and `frame_virt` is an exclusively owned 4 KiB frame.
                unsafe {
                    core::ptr::copy_nonoverlapping(
                        src_slice.as_ptr(),
                        frame_virt.as_mut_ptr::<u8>().add(dst_offset),
                        copy_len,
                    );
                }
            }

            page_addr += PAGE_SIZE;
        }
    }

    // Pass 3: map the 16 KiB user stack (RW, NX), leaving the page below it unmapped as guard.
    let stack_bottom = USER_STACK_TOP - (USER_STACK_PAGES as u64 * PAGE_SIZE);
    for idx in 0..USER_STACK_PAGES {
        let page_addr = stack_bottom + (idx as u64 * PAGE_SIZE);
        let page = Page::<Size4KiB>::containing_address(VirtAddr::new(page_addr));
        // SAFETY: User stack region was verified in Pass 1 not to overlap any ELF segment.
        let frame = unsafe {
            memory::map_user_page_with_flags(mapper, frame_allocator, page, true, false)
        }
        .map_err(|_| ElfError::MapFailed)?;

        let frame_virt = memory::phys_to_virt(frame.start_address()).ok_or(ElfError::MapFailed)?;
        // SAFETY: Newly allocated exclusive 4 KiB frame zeroed before exposure to Ring 3.
        unsafe {
            core::ptr::write_bytes(frame_virt.as_mut_ptr::<u8>(), 0, PAGE_SIZE as usize);
        }
    }

    Ok(LoadedElf {
        entry: VirtAddr::new(header.entry),
        stack_top: VirtAddr::new(USER_STACK_TOP),
    })
}
