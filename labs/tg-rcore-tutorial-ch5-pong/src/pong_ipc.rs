//! 双进程乒乓游戏的进程间通信模块

use spin::Mutex;

/// 自定义游戏通信系统调用编号
pub const SYSCALL_ID: usize = 0x504f4e47;

const CAPACITY: usize = 32;

struct Channel {
    owner: usize,
    child: Option<usize>,
    child_exited: bool,
    stopped: bool,
    queue: [u8; CAPACITY],
    head: usize,
    len: usize,
}

static CHANNEL: Mutex<Option<Channel>> = Mutex::new(None);

/// 在游戏父进程调用 fork 时登记子进程
pub fn on_fork(parent: usize, child: usize) {
    let mut slot = CHANNEL.lock();

    if let Some(ch) = slot.as_mut() {
        if ch.owner == parent && ch.child.is_none() {
            ch.child = Some(child);
        }
    }
}

/// 进程退出时清理或更新通信状态
pub fn on_exit(pid: usize) {
    let mut slot = CHANNEL.lock();

    if slot.as_ref().is_some_and(|ch| ch.owner == pid) {
        *slot = None;
    } else if let Some(ch) = slot.as_mut() {
        if ch.child == Some(pid) {
            ch.child_exited = true;
        }
    }
}

/// 处理游戏通信系统调用
pub fn dispatch(pid: usize, op: usize, arg: usize) -> isize {
    let mut slot = CHANNEL.lock();

    // 0: 创建通信通道
    if op == 0 {
        if slot.is_some() {
            return -1;
        }

        *slot = Some(Channel {
            owner: pid,
            child: None,
            child_exited: false,
            stopped: false,
            queue: [0; CAPACITY],
            head: 0,
            len: 0,
        });
        return 0;
    }

    let Some(ch) = slot.as_mut() else {
        return -1;
    };

    match op {
        // 1: 子进程发送控制指令
        1 if ch.child == Some(pid) && !ch.stopped => {
            if !matches!(arg, 119 | 115 | 105 | 107 | 113) {
                return -1;
            }

            if ch.len == CAPACITY {
                return -2;
            }

            let tail = (ch.head + ch.len) % CAPACITY;
            ch.queue[tail] = arg as u8;
            ch.len += 1;
            0
        }

        // 2: 父进程接收控制指令
        2 if ch.owner == pid => {
            if ch.len == 0 {
                return if ch.child_exited { -2 } else { 0 };
            }

            let value = ch.queue[ch.head];
            ch.head = (ch.head + 1) % CAPACITY;
            ch.len -= 1;
            value as isize
        }

        // 3: 父进程通知子进程停止
        3 if ch.owner == pid => {
            ch.stopped = true;
            0
        }

        // 4: 子进程查询停止状态
        4 if ch.child == Some(pid) => {
            if ch.stopped { 1 } else { 0 }
        }

        // 5: 游戏子进程轮询键盘
        5 if ch.child == Some(pid) && !ch.stopped => {
            const UART_BASE: usize = 0x1000_0000;
            const UART_LSR: usize = UART_BASE + 5;

            // 检查 UART 状态寄存器的 Data Ready 位
            let status = unsafe {
                core::ptr::read_volatile(
                    UART_LSR as *const u8
                )
            };

            // 没有键盘输入时立即返回
            if status & 1 == 0 {
                return 0;
            }

            // 仅在存在数据时读取字符
            let raw = unsafe {
                core::ptr::read_volatile(
                    UART_BASE as *const u8
                )
            };

            raw as isize
        }

        _ => -1,
    }
}
