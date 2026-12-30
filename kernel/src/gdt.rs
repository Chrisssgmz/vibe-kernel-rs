use spin::Lazy;
use x86_64::VirtAddr;
use x86_64::instructions::segmentation::{CS, SS, Segment};
use x86_64::instructions::tables::load_tss;
use x86_64::structures::gdt::{Descriptor, GlobalDescriptorTable, SegmentSelector};
use x86_64::structures::tss::TaskStateSegment;

pub const DOUBLE_FAULT_IST_INDEX: u16 = 0;

const STACK_SIZE: usize = 4096 * 5;

#[allow(dead_code)]
#[repr(align(16))]
struct KernelStack([u8; STACK_SIZE]);

static mut DOUBLE_FAULT_STACK: KernelStack = KernelStack([0; STACK_SIZE]);
static mut PRIVILEGE_STACK: KernelStack = KernelStack([0; STACK_SIZE]);

#[derive(Debug, Clone, Copy)]
pub struct GdtSelectors {
    pub kernel_code: SegmentSelector,
    pub kernel_data: SegmentSelector,
    pub user_data: SegmentSelector,
    pub user_code: SegmentSelector,
}

struct InternalSelectors {
    public: GdtSelectors,
    tss: SegmentSelector,
}

static TSS: Lazy<TaskStateSegment> = Lazy::new(|| {
    let mut tss = TaskStateSegment::new();
    tss.interrupt_stack_table[DOUBLE_FAULT_IST_INDEX as usize] = {
        // SAFETY: `&raw const DOUBLE_FAULT_STACK` obtains the static address
        // without creating a Rust reference to `static mut` (Edition 2024).
        // `DOUBLE_FAULT_STACK` is 16-byte aligned, has `'static` storage, and
        // is exclusively reserved as the hardware Double Fault IST stack.
        let stack_start = VirtAddr::from_ptr(&raw const DOUBLE_FAULT_STACK);
        stack_start + STACK_SIZE as u64
    };
    tss.privilege_stack_table[0] = {
        // SAFETY: `&raw const PRIVILEGE_STACK` obtains the static address
        // without creating a Rust reference to `static mut` (Edition 2024).
        // `PRIVILEGE_STACK` is 16-byte aligned, `'static`, and exclusively
        // serves as Ring 0 `RSP0` when interrupts/exceptions occur in Ring 3.
        let stack_start = VirtAddr::from_ptr(&raw const PRIVILEGE_STACK);
        stack_start + STACK_SIZE as u64
    };
    tss
});

static GDT: Lazy<(GlobalDescriptorTable, InternalSelectors)> = Lazy::new(|| {
    let mut gdt = GlobalDescriptorTable::new();
    // Exact descriptor order required by the x86_64 `STAR` MSR (`syscall`/`sysretq`):
    //   0x08: kernel_code (Ring 0)
    //   0x10: kernel_data (Ring 0, kernel_code + 8)
    //   0x1B: user_data   (Ring 3)
    //   0x23: user_code   (Ring 3, user_data + 8)
    //   0x28: tss         (16-byte system descriptor)
    let kernel_code = gdt.add_entry(Descriptor::kernel_code_segment());
    let kernel_data = gdt.add_entry(Descriptor::kernel_data_segment());
    let user_data = gdt.add_entry(Descriptor::user_data_segment());
    let user_code = gdt.add_entry(Descriptor::user_code_segment());
    let tss = gdt.add_entry(Descriptor::tss_segment(&TSS));
    (
        gdt,
        InternalSelectors {
            public: GdtSelectors {
                kernel_code,
                kernel_data,
                user_data,
                user_code,
            },
            tss,
        },
    )
});

pub fn init() {
    GDT.0.load();
    // SAFETY: `GDT` has `'static` lifetime and has just been loaded into GDTR.
    // `kernel_code` and `kernel_data` reference valid Ring 0 64-bit segments
    // and `tss` references a valid `'static` TSS with initialized IST[0] and RSP0.
    unsafe {
        CS::set_reg(GDT.1.public.kernel_code);
        SS::set_reg(GDT.1.public.kernel_data);
        load_tss(GDT.1.tss);
    }
}

pub fn selectors() -> GdtSelectors {
    GDT.1.public
}

pub fn privilege_stack_top() -> VirtAddr {
    TSS.privilege_stack_table[0]
}
