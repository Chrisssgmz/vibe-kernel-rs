use core::sync::atomic::{AtomicU64, Ordering};

use bootloader::BootInfo;
use bootloader::bootinfo::{MemoryMap, MemoryRegionType};
use spin::Mutex;
use x86_64::instructions::interrupts;
use x86_64::registers::control::{Cr3, Cr3Flags};
use x86_64::registers::model_specific::{Efer, EferFlags};
use x86_64::structures::paging::mapper::MapToError;
use x86_64::structures::paging::{
    FrameAllocator, Mapper, OffsetPageTable, Page, PageTable, PageTableFlags, PhysFrame, Size4KiB,
};
use x86_64::{PhysAddr, VirtAddr};

/// PML4 index dedicated exclusively to private per-process Ring 3 mappings
/// (`0x0000_0080_0000_0000..0x0000_0100_0000_0000`, 512 GiB).
pub const USER_PML4_INDEX: usize = 1;

static PHYSICAL_MEMORY_OFFSET: AtomicU64 = AtomicU64::new(0);
static KERNEL_L4_FRAME: AtomicU64 = AtomicU64::new(0);
static GLOBAL_FRAME_ALLOCATOR: Mutex<Option<BootInfoFrameAllocator>> = Mutex::new(None);

/// Zero-sized handle delegating physical frame allocation to the single global
/// [`BootInfoFrameAllocator`] behind a `without_interrupts`-protected mutex.
#[derive(Debug, Clone, Copy, Default)]
pub struct GlobalFrameAllocator;

// SAFETY: Delegates exclusively to the single `BootInfoFrameAllocator`
// instance serialized under `without_interrupts`, guaranteeing monotonic
// non-overlapping 4 KiB frame allocation across the entire kernel.
unsafe impl FrameAllocator<Size4KiB> for GlobalFrameAllocator {
    fn allocate_frame(&mut self) -> Option<PhysFrame<Size4KiB>> {
        interrupts::without_interrupts(|| {
            GLOBAL_FRAME_ALLOCATOR
                .lock()
                .as_mut()
                .and_then(FrameAllocator::allocate_frame)
        })
    }
}

/// Initializes 4-level paging, the global physical frame allocator, and the
/// kernel heap from the bootloader's [`BootInfo`].
///
/// # Safety
/// Must be called at most once during kernel startup with the valid
/// `boot_info` supplied by `bootloader 0.9` (`map_physical_memory`).
pub unsafe fn init_kernel_memory(
    boot_info: &'static BootInfo,
) -> (OffsetPageTable<'static>, GlobalFrameAllocator) {
    let phys_mem_offset = VirtAddr::new(boot_info.physical_memory_offset);
    // SAFETY: Caller guarantees `boot_info` maps all physical memory at
    // `physical_memory_offset` and this function runs at most once.
    let mut mapper = unsafe { init(phys_mem_offset) };
    // SAFETY: Caller guarantees `boot_info.memory_map` is valid and usable
    // frames are free at startup.
    let frame_allocator = unsafe { BootInfoFrameAllocator::init(&boot_info.memory_map) };

    interrupts::without_interrupts(|| {
        *GLOBAL_FRAME_ALLOCATOR.lock() = Some(frame_allocator);
    });

    let mut global_alloc = GlobalFrameAllocator;
    crate::allocator::init_heap(&mut mapper, &mut global_alloc)
        .expect("heap initialization failed");
    crate::keyboard::init_queues();

    (mapper, global_alloc)
}

/// Initialize a new `OffsetPageTable` backed by the active level-4 page table.
///
/// # Safety
/// The caller must guarantee that the complete physical memory is mapped to
/// virtual memory at the passed `physical_memory_offset`. Also, this function
/// must be called at most once to avoid aliasing `&mut` references to the
/// active level-4 page table.
pub unsafe fn init(physical_memory_offset: VirtAddr) -> OffsetPageTable<'static> {
    PHYSICAL_MEMORY_OFFSET.store(physical_memory_offset.as_u64(), Ordering::Release);
    let (l4_frame, _) = Cr3::read();
    KERNEL_L4_FRAME.store(l4_frame.start_address().as_u64(), Ordering::Release);
    // SAFETY: Upheld by the caller's contract on `physical_memory_offset` and
    // single-invocation exclusivity.
    let level_4_table = unsafe { active_level_4_table(physical_memory_offset) };
    // SAFETY: `level_4_table` points to the active L4 table and all physical
    // memory is mapped at `physical_memory_offset`.
    unsafe { OffsetPageTable::new(level_4_table, physical_memory_offset) }
}

/// Returns the master kernel level-4 page table physical frame saved at boot.
pub fn kernel_l4_frame() -> PhysFrame<Size4KiB> {
    let addr = KERNEL_L4_FRAME.load(Ordering::Acquire);
    assert!(addr != 0, "memory::init must run before kernel_l4_frame");
    PhysFrame::containing_address(PhysAddr::new(addr))
}

/// Allocates a new isolated level-4 page table cloning all kernel mappings
/// while clearing `PML4[USER_PML4_INDEX]` so each process owns a private
/// 512 GiB user address space.
///
/// # Safety
/// Must be called after `init_kernel_memory`; returned frame must be owned by
/// a single process address space.
pub unsafe fn create_user_address_space() -> Result<PhysFrame<Size4KiB>, MapToError<Size4KiB>> {
    let mut alloc = GlobalFrameAllocator;
    let new_l4_frame = alloc
        .allocate_frame()
        .ok_or(MapToError::FrameAllocationFailed)?;

    let src_virt =
        phys_to_virt(kernel_l4_frame().start_address()).ok_or(MapToError::FrameAllocationFailed)?;
    let dst_virt =
        phys_to_virt(new_l4_frame.start_address()).ok_or(MapToError::FrameAllocationFailed)?;

    // SAFETY: `src_virt` is the valid 4 KiB master kernel L4 table and
    // `dst_virt` is a freshly allocated exclusive 4 KiB physical frame.
    unsafe {
        core::ptr::copy_nonoverlapping(
            src_virt.as_ptr::<PageTable>(),
            dst_virt.as_mut_ptr::<PageTable>(),
            1,
        );
        let dst_table = &mut *dst_virt.as_mut_ptr::<PageTable>();
        dst_table[USER_PML4_INDEX].set_unused();
    }

    Ok(new_l4_frame)
}

/// Constructs an `OffsetPageTable` targeting any level-4 page table frame.
///
/// # Safety
/// Caller must guarantee exclusive mutable access to `l4_frame`'s page tables
/// for the lifetime of the returned `OffsetPageTable`.
pub unsafe fn mapper_for_l4(l4_frame: PhysFrame<Size4KiB>) -> OffsetPageTable<'static> {
    let phys_offset = VirtAddr::new(PHYSICAL_MEMORY_OFFSET.load(Ordering::Acquire));
    let virt = phys_offset + l4_frame.start_address().as_u64();
    // SAFETY: `virt` is the mapped virtual address of `l4_frame`; caller
    // ensures non-aliasing mutable ownership.
    let table = unsafe { &mut *virt.as_mut_ptr::<PageTable>() };
    // SAFETY: All physical memory is mapped at `phys_offset`.
    unsafe { OffsetPageTable::new(table, phys_offset) }
}

/// Switches the active hardware `CR3` register to `l4_frame`.
///
/// # Safety
/// `l4_frame` must contain all active kernel Ring 0 mappings (code, stacks,
/// GDT/IDT/TSS, kernel heap, and direct physical-memory map).
pub unsafe fn switch_address_space(l4_frame: PhysFrame<Size4KiB>) {
    // SAFETY: Upheld by caller's invariant that `l4_frame` clones kernel L4.
    unsafe {
        Cr3::write(l4_frame, Cr3Flags::empty());
    }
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

/// Converts a physical address into its direct-mapped Ring 0 virtual address.
pub fn phys_to_virt(phys: PhysAddr) -> Option<VirtAddr> {
    let offset = PHYSICAL_MEMORY_OFFSET.load(Ordering::Acquire);
    if offset == 0 {
        return None;
    }
    let addr = offset.checked_add(phys.as_u64())?;
    VirtAddr::try_new(addr).ok()
}

/// Maps a single 4 KiB virtual page for Ring 3 with `USER_ACCESSIBLE` set
/// across all four page-table levels, honoring `writable` and `executable`
/// (`NO_EXECUTE` is set when `!executable` and `EFER.NXE` is enabled).
///
/// # Safety
/// The caller must ensure `page` resides in user address space and does not
/// alias any active kernel mapping.
pub unsafe fn map_user_page_with_flags(
    mapper: &mut OffsetPageTable<'static>,
    frame_allocator: &mut impl FrameAllocator<Size4KiB>,
    page: Page<Size4KiB>,
    writable: bool,
    executable: bool,
) -> Result<PhysFrame<Size4KiB>, MapToError<Size4KiB>> {
    let frame = frame_allocator
        .allocate_frame()
        .ok_or(MapToError::FrameAllocationFailed)?;
    let parent_flags =
        PageTableFlags::PRESENT | PageTableFlags::WRITABLE | PageTableFlags::USER_ACCESSIBLE;
    let mut leaf_flags = PageTableFlags::PRESENT | PageTableFlags::USER_ACCESSIBLE;
    if writable {
        leaf_flags |= PageTableFlags::WRITABLE;
    }
    if !executable && Efer::read().contains(EferFlags::NO_EXECUTE_ENABLE) {
        leaf_flags |= PageTableFlags::NO_EXECUTE;
    }

    // SAFETY: `frame` is a freshly allocated unused physical frame and `page`
    // is verified by the caller to be in user space; flushed immediately.
    unsafe {
        mapper
            .map_to_with_table_flags(page, frame, leaf_flags, parent_flags, frame_allocator)?
            .flush();
    }
    Ok(frame)
}

/// Convenience wrapper mapping an executable user page with optional write access.
///
/// # Safety
/// Same invariants as [`map_user_page_with_flags`].
pub unsafe fn map_user_page(
    mapper: &mut OffsetPageTable<'static>,
    frame_allocator: &mut impl FrameAllocator<Size4KiB>,
    page: Page<Size4KiB>,
    writable: bool,
) -> Result<PhysFrame<Size4KiB>, MapToError<Size4KiB>> {
    // SAFETY: Upheld by caller contract.
    unsafe { map_user_page_with_flags(mapper, frame_allocator, page, writable, true) }
}

fn check_user_mapping(start: VirtAddr, len: usize, require_write: bool) -> bool {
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
    let mut required = PageTableFlags::PRESENT | PageTableFlags::USER_ACCESSIBLE;
    if require_write {
        required |= PageTableFlags::WRITABLE;
    }

    while current <= last_page {
        let Ok(addr) = VirtAddr::try_new(current) else {
            return false;
        };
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

/// Verifies in read-only mode that every 4 KiB page spanned by `[start, start + len)`
/// is `PRESENT | USER_ACCESSIBLE` across all 4 paging levels.
pub fn is_user_readable(start: VirtAddr, len: usize) -> bool {
    check_user_mapping(start, len, false)
}

/// Verifies in read-only mode that every 4 KiB page spanned by `[start, start + len)`
/// is `PRESENT | WRITABLE | USER_ACCESSIBLE` across all 4 paging levels.
pub fn is_user_writable(start: VirtAddr, len: usize) -> bool {
    check_user_mapping(start, len, true)
}

/// An O(1) `FrameAllocator` that hands out usable 4 KiB frames monotonically
/// from the bootloader's E820 memory map.
pub struct BootInfoFrameAllocator {
    memory_map: &'static MemoryMap,
    region_idx: usize,
    next_addr: u64,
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
            region_idx: 0,
            next_addr: 0,
        }
    }
}

// SAFETY: Only yields 4 KiB-aligned frames completely contained within regions
// marked `MemoryRegionType::Usable`, advancing `(region_idx, next_addr)`
// monotonically so no frame is ever returned more than once.
unsafe impl FrameAllocator<Size4KiB> for BootInfoFrameAllocator {
    fn allocate_frame(&mut self) -> Option<PhysFrame> {
        while self.region_idx < self.memory_map.len() {
            let region = self.memory_map[self.region_idx];
            if region.region_type != MemoryRegionType::Usable {
                self.region_idx += 1;
                self.next_addr = 0;
                continue;
            }

            let start = region.range.start_addr();
            let end = region.range.end_addr();
            let addr = self.next_addr.max(start);

            if let Some(next) = addr.checked_add(4096)
                && next <= end
            {
                self.next_addr = next;
                return Some(PhysFrame::containing_address(PhysAddr::new(addr)));
            }

            self.region_idx += 1;
            self.next_addr = 0;
        }
        None
    }
}
