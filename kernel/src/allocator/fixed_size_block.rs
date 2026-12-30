use core::alloc::{GlobalAlloc, Layout};
use core::mem::{align_of, size_of};
use core::ptr::{self, NonNull};

use x86_64::instructions::interrupts;

use super::Locked;

/// Fixed block sizes (must each be a power of two and at least `size_of::<ListNode>()`).
const BLOCK_SIZES: &[usize] = &[8, 16, 32, 64, 128, 256, 512, 1024, 2048];

const _: () = {
    let mut i = 0;
    while i < BLOCK_SIZES.len() {
        let size = BLOCK_SIZES[i];
        assert!(size.is_power_of_two());
        assert!(size >= size_of::<ListNode>());
        assert!(size >= align_of::<ListNode>());
        i += 1;
    }
};

struct ListNode {
    next: Option<&'static mut ListNode>,
}

pub struct FixedSizeBlockAllocator {
    list_heads: [Option<&'static mut ListNode>; BLOCK_SIZES.len()],
    fallback_allocator: linked_list_allocator::Heap,
}

impl Default for FixedSizeBlockAllocator {
    fn default() -> Self {
        Self::new()
    }
}

impl FixedSizeBlockAllocator {
    pub const fn new() -> Self {
        const EMPTY: Option<&'static mut ListNode> = None;
        Self {
            list_heads: [EMPTY; BLOCK_SIZES.len()],
            fallback_allocator: linked_list_allocator::Heap::empty(),
        }
    }

    /// Initialize the allocator with the given mapped heap bounds.
    ///
    /// # Safety
    /// The caller must guarantee that `[heap_start, heap_start + heap_size)`
    /// is mapped, writable, exclusively owned by this allocator, and that
    /// `init` is called at most once.
    pub unsafe fn init(&mut self, heap_start: usize, heap_size: usize) {
        // SAFETY: Upheld by the caller's contract on the mapped heap region.
        unsafe {
            self.fallback_allocator
                .init(heap_start as *mut u8, heap_size);
        }
    }

    fn fallback_alloc(&mut self, layout: Layout) -> *mut u8 {
        match self.fallback_allocator.allocate_first_fit(layout) {
            Ok(ptr) => ptr.as_ptr(),
            Err(()) => ptr::null_mut(),
        }
    }
}

fn list_index(layout: &Layout) -> Option<usize> {
    let required_block_size = layout.size().max(layout.align());
    BLOCK_SIZES.iter().position(|&s| s >= required_block_size)
}

// SAFETY: `Locked` serializes all allocator state mutations through a
// `spin::Mutex` acquired inside `without_interrupts`, preventing data races
// and interrupt-induced deadlocks. Returned pointers come from valid mapped
// heap memory meeting the requested size and alignment.
unsafe impl GlobalAlloc for Locked<FixedSizeBlockAllocator> {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        interrupts::without_interrupts(|| {
            let mut allocator = self.lock();
            match list_index(&layout) {
                Some(index) => match allocator.list_heads[index].take() {
                    Some(node) => {
                        allocator.list_heads[index] = node.next.take();
                        (node as *mut ListNode).cast::<u8>()
                    }
                    None => {
                        let block_size = BLOCK_SIZES[index];
                        let block_align = block_size;
                        let block_layout = Layout::from_size_align(block_size, block_align)
                            .expect("Fixed block size is always a valid power-of-two layout");
                        allocator.fallback_alloc(block_layout)
                    }
                },
                None => allocator.fallback_alloc(layout),
            }
        })
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        interrupts::without_interrupts(|| {
            let mut allocator = self.lock();
            match list_index(&layout) {
                Some(index) => {
                    let new_node = ListNode {
                        next: allocator.list_heads[index].take(),
                    };
                    let new_node_ptr = ptr.cast::<ListNode>();
                    // SAFETY: `ptr` was allocated by `alloc` with at least
                    // `BLOCK_SIZES[index]` bytes and alignment, verified at
                    // compile time to fit an aligned `ListNode`. Exclusive
                    // ownership is transferred back by `GlobalAlloc::dealloc`.
                    unsafe {
                        new_node_ptr.write(new_node);
                        allocator.list_heads[index] = Some(&mut *new_node_ptr);
                    }
                }
                None => {
                    let ptr = NonNull::new(ptr).expect("dealloc called with null pointer");
                    // SAFETY: `ptr` was allocated by `fallback_allocator` with
                    // the same `layout` per the `GlobalAlloc::dealloc` contract.
                    unsafe {
                        allocator.fallback_allocator.deallocate(ptr, layout);
                    }
                }
            }
        });
    }
}
