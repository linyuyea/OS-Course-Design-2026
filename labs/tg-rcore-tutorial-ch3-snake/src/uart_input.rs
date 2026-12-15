//! OS3_SNAKE_V1: UART keyboard driver for QEMU virt (single hart, identity map).
//!
//! Polling mode reads the NS16550A receive register without blocking. In IRQ
//! mode, PLIC routes UART interrupt #10 to S-mode and the handler fills a FIFO.
//! The chapter-3 kernel uses a single hart without nested S-mode interrupts.

#[cfg(feature = "snake_irq")]
use core::cell::UnsafeCell;

const UART: usize = 0x1000_0000;
const UART_RBR: usize = UART;
#[cfg(feature = "snake_irq")]
const UART_IER: usize = UART + 1;
#[cfg(feature = "snake_irq")]
const UART_FCR: usize = UART + 2;
const UART_LSR: usize = UART + 5;

#[cfg(feature = "snake_irq")]
const PLIC_UART_PRIORITY: usize = 0x0c00_0028;
#[cfg(feature = "snake_irq")]
const PLIC_SENABLE: usize = 0x0c00_2080;
#[cfg(feature = "snake_irq")]
const PLIC_STHRESHOLD: usize = 0x0c20_1000;
#[cfg(feature = "snake_irq")]
const PLIC_SCLAIM: usize = 0x0c20_1004;
#[cfg(feature = "snake_irq")]
const UART_IRQ: u32 = 10;

fn poll_uart() -> Option<u8> {
    // SAFETY: identity-mapped UART MMIO, known QEMU virt addresses.
    let status = unsafe { (UART_LSR as *const u8).read_volatile() };
    if status & 1 != 0 {
        Some(unsafe { (UART_RBR as *const u8).read_volatile() })
    } else {
        None
    }
}

#[cfg(feature = "snake_irq")]
const FIFO_SIZE: usize = 128;

#[cfg(feature = "snake_irq")]
struct Fifo {
    data: [u8; FIFO_SIZE],
    head: usize,
    tail: usize,
}

#[cfg(feature = "snake_irq")]
impl Fifo {
    const fn new() -> Self {
        Self { data: [0; FIFO_SIZE], head: 0, tail: 0 }
    }

    fn push(&mut self, key: u8) {
        let next = (self.tail + 1) % FIFO_SIZE;
        if next != self.head {
            self.data[self.tail] = key;
            self.tail = next;
        }
    }

    fn pop(&mut self) -> Option<u8> {
        if self.head == self.tail { return None; }
        let key = self.data[self.head];
        self.head = (self.head + 1) % FIFO_SIZE;
        Some(key)
    }
}

#[cfg(feature = "snake_irq")]
struct SharedFifo(UnsafeCell<Fifo>);

// SAFETY: Single-hart Chapter-3 kernel. S-mode external IRQs are disabled while
// executing the S-mode trap/syscall handler, so producer and consumer don't nest.
#[cfg(feature = "snake_irq")]
unsafe impl Sync for SharedFifo {}

#[cfg(feature = "snake_irq")]
static INPUT: SharedFifo = SharedFifo(UnsafeCell::new(Fifo::new()));

/// Enable 16550A receive interrupts and route UART #10 through PLIC S-context 1.
#[cfg(feature = "snake_irq")]
pub fn init_interrupts() {
    unsafe {
        (PLIC_UART_PRIORITY as *mut u32).write_volatile(1);
        (PLIC_SENABLE as *mut u32).write_volatile(1 << UART_IRQ);
        (PLIC_STHRESHOLD as *mut u32).write_volatile(0);
        (UART_FCR as *mut u8).write_volatile(1); // enable receive FIFO
        (UART_IER as *mut u8).write_volatile(1); // enable receiver data IRQ
        riscv::register::sie::set_sext();
    }
}

/// Claim the external IRQ, drain UART RX data into FIFO, complete PLIC claim.
#[cfg(feature = "snake_irq")]
pub fn handle_irq() {
    let irq = unsafe { (PLIC_SCLAIM as *const u32).read_volatile() };
    if irq == UART_IRQ {
        while let Some(c) = poll_uart() {
            // SAFETY: no nested S-mode external IRQ; only one hart.
            unsafe { (&mut *INPUT.0.get()).push(c); }
        }
    }
    if irq != 0 {
        unsafe { (PLIC_SCLAIM as *mut u32).write_volatile(irq); }
    }
}

/// Nonblocking read: polling mode accesses UART directly; IRQ mode consumes FIFO.
#[cfg(feature = "snake_irq")]
pub fn next_byte() -> Option<u8> {
    // SAFETY: S-mode syscall handler executes without nested S-mode interrupts.
    unsafe { (&mut *INPUT.0.get()).pop() }
}

/// Nonblocking read of NS16550A status/data registers (true polling mode).
#[cfg(all(feature = "snake_poll", not(feature = "snake_irq")))]
pub fn next_byte() -> Option<u8> {
    poll_uart()
}
