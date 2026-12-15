//! # 第一章：应用程序与基本执行环境
//!
//! 本章实现了一个最简单的 RISC-V S 态裸机程序，展示操作系统的最小执行环境。
//!
//! ## 关键概念
//!
//! - `#![no_std]`：不使用 Rust 标准库，改用不依赖操作系统的核心库 `core`
//! - `#![no_main]`：不使用标准的 `main` 入口，自定义裸函数 `_start` 作为入口
//! - 裸函数（naked function）：不生成函数序言/尾声，可在无栈环境下执行
//! - SBI（Supervisor Binary Interface）：S 态软件向 M 态固件请求服务的标准接口
//!
//! 教程阅读建议：
//!
//! - 先看 `_start`：理解无运行时情况下的最小启动流程；
//! - 再看 `rust_main`：理解最小 I/O 路径（SBI 输出 + 关机）；
//! - 最后看 `panic_handler`：理解 no_std 程序的异常收口方式。

// 不使用标准库，因为裸机环境没有操作系统提供系统调用支持
#![no_std]
// 不使用标准入口，因为裸机环境没有 C runtime 进行初始化
#![no_main]
// RISC-V64 架构下启用严格警告和文档检查
#![cfg_attr(target_arch = "riscv64", deny(warnings, missing_docs))]
// 非 RISC-V64 架构允许死代码（用于 cargo publish --dry-run 在主机上通过编译）
#![cfg_attr(not(target_arch = "riscv64"), allow(dead_code))]

// 引入 SBI 调用库，提供 console_putchar（输出字符）和 shutdown（关机）功能
// 启用 nobios 特性后，tg_sbi 内建了 M-mode 启动代码，无需外部 SBI 固件
use tg_sbi::{console_putchar, shutdown};

use core::ptr::NonNull;

use core::alloc::{GlobalAlloc, Layout};
use core::sync::atomic::{AtomicUsize, Ordering};

// GPU 冒烟测试专用的 4 MiB 全局分配区。
const HEAP_SIZE: usize = 4 * 1024 * 1024;

#[repr(align(4096))]
struct HeapArena([u8; HEAP_SIZE]);

static mut HEAP_ARENA: HeapArena = HeapArena([0; HEAP_SIZE]);
static HEAP_NEXT: AtomicUsize = AtomicUsize::new(0);

struct BumpAllocator;

unsafe impl GlobalAlloc for BumpAllocator {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let base = unsafe { core::ptr::addr_of_mut!(HEAP_ARENA.0) as usize };
        let size = layout.size().max(1);
        let align = layout.align();

        let mut current = HEAP_NEXT.load(Ordering::Relaxed);

        loop {
            let Some(current_addr) = base.checked_add(current) else {
                return core::ptr::null_mut();
            };

            let Some(aligned_plus) = current_addr.checked_add(align - 1) else {
                return core::ptr::null_mut();
            };

            let aligned_addr = aligned_plus & !(align - 1);
            let start = aligned_addr - base;

            let Some(end) = start.checked_add(size) else {
                return core::ptr::null_mut();
            };

            if end > HEAP_SIZE {
                return core::ptr::null_mut();
            }

            match HEAP_NEXT.compare_exchange_weak(
                current,
                end,
                Ordering::AcqRel,
                Ordering::Relaxed,
            ) {
                Ok(_) => return aligned_addr as *mut u8,
                Err(next) => current = next,
            }
        }
    }

    unsafe fn dealloc(&self, _ptr: *mut u8, _layout: Layout) {
        // 测试阶段采用线性分配，不单独回收内存。
    }
}

#[global_allocator]
static GLOBAL_ALLOCATOR: BumpAllocator = BumpAllocator;

use virtio_drivers::{
    DeviceType, Hal, MmioTransport, Transport, VirtIOGpu, VirtIOHeader,
};

// 本实验使用固定 DMA 区域，暂不依赖动态堆分配。
const DMA_PAGE_SIZE: usize = 4096;
const DMA_ARENA_SIZE: usize = 16 * 1024 * 1024;

#[repr(align(4096))]
struct DmaArena([u8; DMA_ARENA_SIZE]);

static mut DMA_ARENA: DmaArena = DmaArena([0; DMA_ARENA_SIZE]);
static mut DMA_OFFSET: usize = 0;

struct VirtioHal;

impl Hal for VirtioHal {
    fn dma_alloc(pages: usize) -> usize {
        let Some(bytes) = pages.checked_mul(DMA_PAGE_SIZE) else {
            return 0;
        };

        if bytes == 0 {
            return 0;
        }

        unsafe {
            let base = core::ptr::addr_of_mut!(DMA_ARENA.0) as usize;

            let Some(aligned) = DMA_OFFSET.checked_add(DMA_PAGE_SIZE - 1)
            else {
                return 0;
            };

            let offset = aligned & !(DMA_PAGE_SIZE - 1);

            let Some(end) = offset.checked_add(bytes) else {
                return 0;
            };

            if end > DMA_ARENA_SIZE {
                return 0;
            }

            DMA_OFFSET = end;

            let address = base + offset;

            // 每次分配后清零对应的 DMA 内存。
            core::ptr::write_bytes(address as *mut u8, 0, bytes);

            address
        }
    }

    fn dma_dealloc(_paddr: usize, _pages: usize) -> i32 {
        // 本演示中的 DMA 区域采用单调分配，程序退出前不回收。
        // GPU 驱动在演示期间持续存活。
        0
    }

    fn phys_to_virt(paddr: usize) -> usize {
        // 当前程序没有启用分页，使用恒等地址映射。
        paddr
    }

    fn virt_to_phys(vaddr: usize) -> usize {
        vaddr
    }
}


// 七巧板拼图块：坐标采用 0~1000 的归一化坐标。
// letter=0 表示 O，letter=1 表示 S。
// 颜色采用 VirtIO-GPU 要求的 BGRA 字节顺序。
#[derive(Clone, Copy)]
struct TangramPiece {
    letter: u8,
    vertices: [(i32, i32); 4],
    color: [u8; 4],
}

const BG: [u8; 4] = [255, 255, 255, 255];
const RED: [u8; 4] = [13, 24, 199, 255];
const ORANGE: [u8; 4] = [0, 139, 255, 255];
const YELLOW: [u8; 4] = [0, 213, 255, 255];
const GREEN: [u8; 4] = [31, 240, 90, 255];
const BLUE: [u8; 4] = [239, 18, 50, 255];
const CYAN: [u8; 4] = [236, 195, 0, 255];
const PURPLE: [u8; 4] = [224, 75, 233, 255];

// 每个字母由 7 块彩色多边形组成。
// 顶点按照顺时针或逆时针排列，坐标范围为 0~1000。
// 每个字母由 7 块彩色多边形组成。
// 坐标范围为 0~1000。
// 三角形通过重复首顶点适配固定的四顶点数组。
const TANGRAM_PIECES: [TangramPiece; 14] = [
    // ===== O：七块图元，外轮廓对称，内孔近似圆形 =====

    // 顶部
    TangramPiece {
        letter: 0,
        vertices: [(0, 0), (600, 0), (375, 370), (225, 370)],
        color: RED,
    },

    // 右上
    TangramPiece {
        letter: 0,
        vertices: [(600, 0), (600, 500), (450, 500), (375, 370)],
        color: PURPLE,
    },

    // 右下
    TangramPiece {
        letter: 0,
        vertices: [(600, 500), (600, 1000), (375, 630), (450, 500)],
        color: CYAN,
    },

    // 底部右半
    TangramPiece {
        letter: 0,
        vertices: [(600, 1000), (300, 1000), (300, 630), (375, 630)],
        color: BLUE,
    },

    // 底部左半
    TangramPiece {
        letter: 0,
        vertices: [(300, 1000), (0, 1000), (225, 630), (300, 630)],
        color: GREEN,
    },

    // 左下
    TangramPiece {
        letter: 0,
        vertices: [(0, 1000), (0, 500), (150, 500), (225, 630)],
        color: YELLOW,
    },

    // 左上
    TangramPiece {
        letter: 0,
        vertices: [(0, 500), (0, 0), (225, 370), (150, 500)],
        color: ORANGE,
    },

    // ===== S：保持红色左上、紫色右上、橙色左侧的正确方向 =====

    // 顶部左块
    TangramPiece {
        letter: 1,
        vertices: [(0, 0), (300, 0), (390, 180), (0, 180)],
        color: RED,
    },

    // 顶部右块
    TangramPiece {
        letter: 1,
        vertices: [(300, 0), (600, 0), (600, 180), (390, 180)],
        color: PURPLE,
    },

    // 左上连接块
    TangramPiece {
        letter: 1,
        vertices: [(0, 180), (270, 180), (220, 370), (0, 370)],
        color: ORANGE,
    },

    // 中间斜带
    TangramPiece {
        letter: 1,
        vertices: [(0, 370), (390, 370), (600, 600), (180, 600)],
        color: CYAN,
    },

    // 右下连接块
    TangramPiece {
        letter: 1,
        vertices: [(390, 600), (600, 600), (600, 750), (500, 750)],
        color: GREEN,
    },

    // 底部左块
    TangramPiece {
        letter: 1,
        vertices: [(0, 750), (320, 750), (280, 1000), (0, 1000)],
        color: YELLOW,
    },

    // 底部右块
    TangramPiece {
        letter: 1,
        vertices: [(320, 750), (600, 750), (600, 1000), (280, 1000)],
        color: BLUE,
    },
];

fn set_pixel(
    buf: &mut [u8],
    width: u32,
    height: u32,
    x: i32,
    y: i32,
    color: [u8; 4],
) {
    if x < 0 || y < 0 || x >= width as i32 || y >= height as i32 {
        return;
    }

    let offset = (y as usize * width as usize + x as usize) * 4;

    if offset + 3 < buf.len() {
        buf[offset..offset + 4].copy_from_slice(&color);
    }
}

// 使用扫描线算法填充凸多边形，不需要动态内存分配。
fn fill_polygon(
    buf: &mut [u8],
    width: u32,
    height: u32,
    points: &[(i32, i32)],
    color: [u8; 4],
) {
    if points.len() < 3 || width == 0 || height == 0 {
        return;
    }

    let mut min_y = points[0].1;
    let mut max_y = points[0].1;

    for &(_, y) in points {
        min_y = min_y.min(y);
        max_y = max_y.max(y);
    }

    let y_start = min_y.max(0);
    let y_end = max_y.min(height as i32);

    for y in y_start..y_end {
        let mut intersections = [0i32; 8];
        let mut count = 0usize;

        for i in 0..points.len() {
            let (x1, y1) = points[i];
            let (x2, y2) = points[(i + 1) % points.len()];

            if (y1 <= y && y < y2) || (y2 <= y && y < y1) {
                if count < intersections.len() {
                    intersections[count] =
                        x1 + (y - y1) * (x2 - x1) / (y2 - y1);
                    count += 1;
                }
            }
        }

        // 对交点排序。
        for i in 1..count {
            let value = intersections[i];
            let mut j = i;

            while j > 0 && intersections[j - 1] > value {
                intersections[j] = intersections[j - 1];
                j -= 1;
            }

            intersections[j] = value;
        }

        // 相邻交点之间的区域属于多边形内部。
        let mut i = 0;

        while i + 1 < count {
            let x_start = intersections[i]
                .min(intersections[i + 1])
                .max(0);

            let x_end = intersections[i]
                .max(intersections[i + 1])
                .min(width as i32 - 1);

            if x_start <= x_end {
                for x in x_start..=x_end {
                    set_pixel(buf, width, height, x, y, color);
                }
            }

            i += 2;
        }
    }
}

fn draw_tangram(buf: &mut [u8], scr_w: u32, scr_h: u32) {
    // 清屏：白色背景。
    for pixel in buf.chunks_exact_mut(4) {
        pixel.copy_from_slice(&BG);
    }

    // 以字母高度为统一缩放基准，字母宽度为高度的约 60%。
    let size = (scr_h * 4 / 5).min(scr_w * 2 / 3).max(1);
    let glyph_w = (size * 3 / 5).max(1);
    let gap = (size * 3 / 10).max(1);
    let total_w = glyph_w * 2 + gap;

    let start_x = scr_w.saturating_sub(total_w) / 2;
    let start_y = scr_h.saturating_sub(size) / 2;

    for piece in TANGRAM_PIECES.iter() {
        let origin_x = if piece.letter == 0 {
            start_x
        } else {
            start_x + glyph_w + gap
        };

        let mut mapped = [(0i32, 0i32); 4];

        for i in 0..4 {
            let (nx, ny) = piece.vertices[i];

            mapped[i] = (
                (origin_x as i64 + nx as i64 * size as i64 / 1000) as i32,
                (start_y as i64 + ny as i64 * size as i64 / 1000) as i32,
            );
        }

        fill_polygon(buf, scr_w, scr_h, &mapped, piece.color);
    }
}


fn print_str(s: &str) {
    for byte in s.as_bytes() {
        console_putchar(*byte);
    }
}

fn print_u32(mut value: u32) {
    if value == 0 {
        console_putchar(b'0');
        return;
    }

    let mut digits = [0u8; 10];
    let mut len = 0;

    while value > 0 {
        digits[len] = b'0' + (value % 10) as u8;
        len += 1;
        value /= 10;
    }

    while len > 0 {
        len -= 1;
        console_putchar(digits[len]);
    }
}

fn fail(message: &str) -> ! {
    print_str(message);
    print_str("\n");
    shutdown(true)
}


/// S 态程序入口点。
///
/// 这是一个裸函数（naked function），放置在 `.text.entry` 段，
/// 链接脚本将其安排在地址 `0x80200000`。
///
/// 裸函数不生成函数序言和尾声，因此可以在没有栈的情况下执行。
/// 它完成两件事：
/// 1. 设置栈指针 `sp`，指向栈顶（栈从高地址向低地址增长）
/// 2. 跳转到 Rust 主函数 `rust_main`
#[cfg(target_arch = "riscv64")]
#[unsafe(naked)]
#[unsafe(no_mangle)]
#[unsafe(link_section = ".text.entry")]
unsafe extern "C" fn _start() -> ! {
    // 栈大小：4 KiB
    const STACK_SIZE: usize = 4096;

    // 在 .bss.uninit 段中分配栈空间
    #[unsafe(link_section = ".bss.uninit")]
    static mut STACK: [u8; STACK_SIZE] = [0u8; STACK_SIZE];

    core::arch::naked_asm!(
        "la sp, {stack} + {stack_size}", // 将 sp 设置为栈顶地址
        "j  {main}",                      // 跳转到 rust_main
        stack_size = const STACK_SIZE,
        stack      =   sym STACK,
        main       =   sym rust_main,
    )
}

/// S 态主函数：打印 "Hello, world!" 并关机。
///
/// 通过 SBI 的 `console_putchar` 逐字节输出字符串，
/// 然后调用 `shutdown` 正常关机退出 QEMU。
extern "C" fn rust_main() -> ! {
    print_str("VirtIO GPU smoke test starting...\n");

    // QEMU virt 平台预留了 8 个 VirtIO MMIO 设备槽位。
    // 逐个检查设备头，找到设备类型为 GPU 的槽位。
    let mut found: Option<MmioTransport> = None;

    for slot in 0..8usize {
        let address = 0x1000_1000usize + slot * 0x1000;

        let header = NonNull::new(address as *mut VirtIOHeader)
            .unwrap();

        if let Ok(transport) = unsafe { MmioTransport::new(header) } {
            if transport.device_type() == DeviceType::GPU {
                print_str("VirtIO GPU found at MMIO slot ");
                print_u32(slot as u32);
                print_str("\n");

                found = Some(transport);
                break;
            }
        }
    }

    let transport = match found {
        Some(transport) => transport,
        None => fail("ERROR: VirtIO GPU not found\n"),
    };

    let mut gpu = match VirtIOGpu::<VirtioHal, _>::new(transport) {
        Ok(gpu) => gpu,
        Err(_) => fail("ERROR: GPU initialization failed\n"),
    };

    let (width, height) = match gpu.resolution() {
        Ok(resolution) => resolution,
        Err(_) => fail("ERROR: cannot read GPU resolution\n"),
    };

    print_str("GPU resolution: ");
    print_u32(width);
    print_str(" x ");
    print_u32(height);
    print_str("\n");

    let Some(image_len) = (width as usize)
        .checked_mul(height as usize)
        .and_then(|n| n.checked_mul(4))
    else {
        fail("ERROR: framebuffer size overflow\n");
    };

    {
        let framebuffer = match gpu.setup_framebuffer() {
            Ok(framebuffer) => framebuffer,
            Err(_) => fail("ERROR: framebuffer setup failed\n"),
        };

        if framebuffer.len() < image_len {
            fail("ERROR: framebuffer is too small\n");
        }

        draw_tangram(framebuffer, width, height);
    }

    if gpu.flush().is_err() {
        fail("ERROR: GPU framebuffer flush failed\n");
    }

    print_str("SUCCESS: framebuffer flush completed\n");
    print_str("Keep QEMU running to inspect the display.\n");

    // 保持设备和图形窗口存活，方便截图检查。
    loop {
        core::hint::spin_loop();
    }
}

/// panic 处理函数。
///
/// `#![no_std]` 环境下必须自行实现。发生 panic 时以异常状态关机。
#[panic_handler]
fn panic(_info: &core::panic::PanicInfo) -> ! {
    shutdown(true) // true 表示异常关机
}

/// 非 RISC-V64 架构的占位模块。
///
/// 提供 `main` 等符号，使得在主机平台（如 x86_64）上也能通过编译，
/// 满足 `cargo publish --dry-run` 和 `cargo test` 的需求。
#[cfg(not(target_arch = "riscv64"))]
mod stub {
    /// 主机平台占位入口
    #[unsafe(no_mangle)]
    pub extern "C" fn main() -> i32 {
        0
    }

    /// C 运行时占位
    #[unsafe(no_mangle)]
    pub extern "C" fn __libc_start_main() -> i32 {
        0
    }

    /// Rust 异常处理人格占位
    #[unsafe(no_mangle)]
    pub extern "C" fn rust_eh_personality() {}
}
