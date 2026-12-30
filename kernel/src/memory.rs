use core::sync::atomic::{AtomicU64, Ordering};

use bootloader::bootinfo::{MemoryMap, MemoryRegionType};
use x86_64::registers::control::Cr3;
use x86_64::structures::paging::mapper::MapToError;
use x86_64::structures::paging::{
    FrameAllocator, Mapper, OffsetPageTable, Page, PageTable, PageTableFlags, PhysFrame, Size4KiB,
};
use x86_64::{PhysAddr, VirtAddr};

static PHYSICAL_MEMORY_OFFSET: AtomicU64 = AtomicU64::new(0);

/// Initialize a new `OffsetPageTable` backed by the active level-4 page table.
///
/// # Safety
/// The caller must guarantee that the complete physical memory is mapped to
/// virtual memory at the passed `physical_memory_offset`. Also, this function
/// must be called at most once to avoid aliasing `&mut` references to the
/// active level-4 page table.
pub unsafe fn init(physical_memory_offset: VirtAddr) -> OffsetPageTable<'static> {
    PHYSICAL_MEMORY_OFFSET.store(physical_memory_offset.as_u64(), Ordering::Release);
    // SAFETY: Upheld by the caller's contract on `physical_memory_offset` and
    // single-invocation exclusivity.
    let level_4_table = unsafe { active_level_4_table(physical_memory_offset) };
    // SAFETY: `level_4_table` points to the active L4 table and all physical
    // memory is mapped at `physical_memory_offset`.
    unsafe { OffsetPageTable::new(level_4_table, physical_memory_offset) }
}

/// Returns a mutable reference to the active level-4 page table.
///
/// # Safety
/// Same invariants as [`init`].
unsafe fn active_level_4_table(physical_memory_offset: VirtAddr) -> &'static mut PageTable {
    let (level_4_table_frame, _) = Cr3::read();
    let phys = level_4_table_frame.start_address();
    let virt = physical_memory_offset + phys.as_u64();
    let page_table_ptr: *mut PageTable = virt.as_mut_ptr();

    // SAFETY: `virt` is the mapped virtual address of the aligned 4 KiB L4
    // table currently loaded in CR3; caller guarantees exclusive single call.
    unsafe { &mut *page_table_ptr }
}

/// Maps a single 4 KiB virtual page for Ring 3 execution/data with
/// `USER_ACCESSIBLE` set across all four page-table levels.
///
/// # Safety
/// The caller must ensure `page` resides in user address space and does not
/// alias any active kernel mapping.
pub unsafe fn map_user_page(
    mapper: &mut OffsetPageTable<'static>,
    frame_allocator: &mut impl FrameAllocator<Size4KiB>,
    page: Page<Size4KiB>,
    writable: bool,
) -> Result<(), MapToError<Size4KiB>> {
    let frame = frame_allocator
        .allocate_frame()
        .ok_or(MapToError::FrameAllocationFailed)?;
    let parent_flags =
        PageTableFlags::PRESENT | PageTableFlags::WRITABLE | PageTableFlags::USER_ACCESSIBLE;
    let mut leaf_flags = PageTableFlags::PRESENT | PageTableFlags::USER_ACCESSIBLE;
    if writable {
        leaf_flags |= PageTableFlags::WRITABLE;
    }

    // SAFETY: `frame` is a freshly allocated unused physical frame and `page`
    // is verified by the caller to be in user space; flushed immediately.
    unsafe {
        mapper
            .map_to_with_table_flags(page, frame, leaf_flags, parent_flags, frame_allocator)?
            .flush();
    }
    Ok(())
}

/// Walks the active 4-level page tables in read-only mode to verify that every
/// 4 KiB page spanned by `[start, start + len)` is `PRESENT` and
/// `USER_ACCESSIBLE` at every paging level.
pub fn is_user_readable(start: VirtAddr, len: usize) -> bool {
    if len == 0 {
        return true;
    }
    let phys_offset = PHYSICAL_MEMORY_OFFSET.load(Ordering::Acquire);
    if phys_offset == 0 {
        return false;
    }
    let Some(end_exclusive) = start.as_u64().checked_add(len as u64) else {
        return false;
    };
    let last_byte = end_exclusive - 1;
    let mut current = start.as_u64() & !0xFFF;
    let last_page = last_byte & !0xFFF;

    let (l4_frame, _) = Cr3::read();
    let required = PageTableFlags::PRESENT | PageTableFlags::USER_ACCESSIBLE;

    while current <= last_page {
        let addr = VirtAddr::new(current);
        let indices = [
            usize::from(addr.p4_index()),
            usize::from(addr.p3_index()),
            usize::from(addr.p2_index()),
            usize::from(addr.p1_index()),
        ];

        let mut table_phys = l4_frame.start_address().as_u64();
        let mut ok = true;

        for (level, &idx) in indices.iter().enumerate() {
            let table_ptr = (phys_offset + table_phys) as *const PageTable;
            // SAFETY: `phys_offset` maps all physical memory and `table_phys`
            // is a 4 KiB-aligned page table frame referenced by CR3 or a
            // `PRESENT` parent entry. Read-only access cannot alias `&mut`.
            let entry = unsafe { &(&*table_ptr)[idx] };
            let flags = entry.flags();
            if !flags.contains(required) {
                ok = false;
                break;
            }
            if (level == 1 || level == 2) && flags.contains(PageTableFlags::HUGE_PAGE) {
                break;
            }
            table_phys = entry.addr().as_u64();
        }

        if !ok {
            return false;
        }
        match current.checked_add(4096) {
            Some(next) => current = next,
            None => break,
        }
    }

    true
}

/// A `FrameAllocator` that returns usable 4 KiB frames from the bootloader's
/// E820 memory map.
pub struct BootInfoFrameAllocator {
    memory_map: &'static MemoryMap,
    next: usize,
}

impl BootInfoFrameAllocator {
    /// Create a `BootInfoFrameAllocator` from the passed memory map.
    ///
    /// # Safety
    /// The caller must guarantee that the passed `memory_map` is valid and
    /// that all frames marked as `MemoryRegionType::Usable` are genuinely free.
    pub unsafe fn init(memory_map: &'static MemoryMap) -> Self {
        Self {
            memory_map,
            next: 0,
        }
    }

    fn usable_frames(&self) -> impl Iterator<Item = PhysFrame> + '_ {
        let regions = self.memory_map.iter();
        let usable_regions = regions.filter(|r| r.region_type == MemoryRegionType::Usable);
        let addr_ranges = usable_regions.map(|r| r.range.start_addr()..r.range.end_addr());
        let frame_addresses = addr_ranges.flat_map(|r| r.step_by(4096));
        frame_addresses.map(|addr| PhysFrame::containing_address(PhysAddr::new(addr)))
    }
}

// SAFETY: `usable_frames()` yields only 4 KiB-aligned frames from regions
// marked `MemoryRegionType::Usable` by the bootloader, and incrementing `next`
// ensures each frame is handed out at most once.
unsafe impl FrameAllocator<Size4KiB> for BootInfoFrameAllocator {
    fn allocate_frame(&mut self) -> Option<PhysFrame> {
        let frame = self.usable_frames().nth(self.next);
        self.next += 1;
        frame
    }
}
