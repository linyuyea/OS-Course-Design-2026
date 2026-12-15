//! 实验二选做：14 个用户程序分批驱动内核 VirtIO-GPU 绘制。
//! 仅供单核、顺序批处理教学演示，不是通用图形系统调用 API。
use core::cell::UnsafeCell;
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



// 不重复 setup_framebuffer()。保存初始化所得 DMA 显存地址，随后逐块修改同一帧缓冲。
// 此演示只有一个 hart、单个批处理循环；任何并发内核都需要额外的互斥保护。
type GpuDevice = VirtIOGpu<'static, VirtioHal, MmioTransport>;

struct GpuState {
    gpu: Option<GpuDevice>,
    frame: *mut u8,
    len: usize,
    width: u32,
    height: u32,
    drawn: usize,
}

struct GpuCell(UnsafeCell<GpuState>);
unsafe impl Sync for GpuCell {}

static GPU_STATE: GpuCell = GpuCell(UnsafeCell::new(GpuState {
    gpu: None,
    frame: core::ptr::null_mut(),
    len: 0,
    width: 0,
    height: 0,
    drawn: 0,
}));

/// 初始化 GPU 并且只清屏一次；初始化失败时打印实际阶段并停止。
pub(crate) fn init_gpu() {
    println!("TANGRAM INIT: discovering VirtIO GPU...");
    let mut found: Option<MmioTransport> = None;
    for slot in 0..8usize {
        let address = 0x1000_1000usize + slot * 0x1000;
        let header = NonNull::new(address as *mut VirtIOHeader).unwrap();
        if let Ok(transport) = unsafe { MmioTransport::new(header) } {
            if transport.device_type() == DeviceType::GPU {
                println!("TANGRAM INIT: GPU at MMIO slot {}", slot);
                found = Some(transport);
                break;
            }
        }
    }
    let transport = found.expect("TANGRAM ERROR: VirtIO GPU not found");
    let mut gpu = VirtIOGpu::<VirtioHal, _>::new(transport)
        .expect("TANGRAM ERROR: GPU init failed");
    let (width, height) = gpu.resolution()
        .expect("TANGRAM ERROR: GPU resolution failed");
    let image_len = (width as usize)
        .checked_mul(height as usize)
        .and_then(|n| n.checked_mul(4))
        .expect("TANGRAM ERROR: framebuffer size overflow");
    let (frame, len) = {
        let pixels = gpu.setup_framebuffer()
            .expect("TANGRAM ERROR: framebuffer setup failed");
        assert!(pixels.len() >= image_len, "TANGRAM ERROR: framebuffer too small");
        for pixel in pixels[..image_len].chunks_exact_mut(4) {
            pixel.copy_from_slice(&BG);
        }
        (pixels.as_mut_ptr(), pixels.len())
    };
    gpu.flush().expect("TANGRAM ERROR: initial flush failed");
    // DMA 帧缓冲地址在 GPU 持有期间有效；设备持久保存到静态存储中。
    unsafe {
        let state = &mut *GPU_STATE.0.get();
        state.frame = frame;
        state.len = len;
        state.width = width;
        state.height = height;
        state.drawn = 0;
        state.gpu = Some(gpu);
    }
    println!("TANGRAM INIT: {}x{}, white background ready", width, height);
}

// 复用实验一的顶点、颜色和扫描线算法；一次只画一块，不清空前面的图块。
fn draw_piece(buf: &mut [u8], scr_w: u32, scr_h: u32, index: usize) {
    let piece = &TANGRAM_PIECES[index];
    let size = (scr_h * 4 / 5).min(scr_w * 2 / 3).max(1);
    let glyph_w = (size * 3 / 5).max(1);
    let gap = (size * 3 / 10).max(1);
    let total_w = glyph_w * 2 + gap;
    let start_x = scr_w.saturating_sub(total_w) / 2;
    let start_y = scr_h.saturating_sub(size) / 2;
    let origin_x = if piece.letter == 0 { start_x } else { start_x + glyph_w + gap };
    let mut mapped = [(0i32, 0i32); 4];
    for (i, pos) in mapped.iter_mut().enumerate() {
        let (nx, ny) = piece.vertices[i];
        *pos = (
            (origin_x as i64 + nx as i64 * size as i64 / 1000) as i32,
            (start_y as i64 + ny as i64 * size as i64 / 1000) as i32,
        );
    }
    fill_polygon(buf, scr_w, scr_h, &mapped, piece.color);
}

/// 内核通过演示专用 write(fd=0x4F53) 接口处理一个图块编号。
pub(crate) fn render_one(index: usize) -> isize {
    if index >= TANGRAM_PIECES.len() { return -1; }
    let state = unsafe { &mut *GPU_STATE.0.get() };
    if state.gpu.is_none() || state.frame.is_null() { return -1; }
    // 控制仅允许按 0,1,...13 顺序绘制，便于与 app0..app13 日志逐项对齐。
    if index != state.drawn { return -1; }
    let framebuffer = unsafe { core::slice::from_raw_parts_mut(state.frame, state.len) };
    draw_piece(framebuffer, state.width, state.height, index);
    if state.gpu.as_mut().unwrap().flush().is_err() { return -1; }
    state.drawn += 1;
    let letter = if index < 7 { "O" } else { "S" };
    println!("TANGRAM DRAW: piece {}/14 ({} #{}) OK", state.drawn, letter, index % 7 + 1);

    // 可重复运行获取阶段截图：TANGRAM_STOP_AFTER=4 或 10；0 表示不中途暂停。
    let stop_after = option_env!("TANGRAM_STOP_AFTER")
        .and_then(|s| s.parse::<usize>().ok())
        .unwrap_or(0);
    if stop_after == state.drawn {
        println!("TANGRAM SNAPSHOT: {}/14 pieces; press Ctrl+C in terminal to stop QEMU", state.drawn);
        loop { core::hint::spin_loop(); }
    }
    1
}
