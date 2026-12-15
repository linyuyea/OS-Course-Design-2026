#![no_std]
#![no_main]

extern crate user_lib;

use core::arch::asm;
use core::fmt::{self, Write};
use user_lib::{
    fork, getpid, sleep, waitpid, write, STDOUT,
    println,
};

const IPC_ID: usize = 0x504f4e47;

const WIDTH: i32 = 44;
const HEIGHT: i32 = 16;
const PADDLE: i32 = 5;
const TARGET: u32 = 5;
const FRAME_MS: usize = 150;

// 自定义系统调用封装
fn ipc(op: usize, arg: usize) -> isize {
    let ret: isize;

    unsafe {
        asm!(
            "ecall",
            inlateout("a0") op => ret,
            in("a1") arg,
            in("a7") IPC_ID,
        );
    }

    ret
}

// 子进程：独立处理键盘输入
fn keyboard_process() -> i32 {
    loop {
        // 查询父进程是否要求退出
        if ipc(4, 0) != 0 {
            return 0;
        }

        // 非阻塞轮询键盘
        let raw = ipc(5, 0);

        if raw < 0 {
            return 0;
        }

        if raw > 0 {
            let key = (raw as u8).to_ascii_lowercase();

            if matches!(
                key,
                b'w' | b's' | b'i' | b'k' | b'q'
            ) {
                // 队列满时等待父进程接收
                loop {
                    let result = ipc(1, key as usize);

                    if result == 0 {
                        break;
                    }

                    if result != -2 || ipc(4, 0) != 0 {
                        return 0;
                    }

                    sleep(10);
                }
            }
        }

        sleep(10);
    }
}

// 游戏状态仅由父进程维护
struct Game {
    left: i32,
    right: i32,
    ball_x: i32,
    ball_y: i32,
    dx: i32,
    dy: i32,
    score_left: u32,
    score_right: u32,
    hits: u32,
    messages: u32,
}

impl Game {
    fn new() -> Self {
        Self {
            left: (HEIGHT - PADDLE) / 2,
            right: (HEIGHT - PADDLE) / 2,
            ball_x: WIDTH / 2,
            ball_y: HEIGHT / 2,
            dx: 1,
            dy: 1,
            score_left: 0,
            score_right: 0,
            hits: 0,
            messages: 0,
        }
    }

    // 根据键盘指令移动球拍
    fn control(&mut self, key: u8) {
        match key {
            b'w' => self.left -= 1,
            b's' => self.left += 1,
            b'i' => self.right -= 1,
            b'k' => self.right += 1,
            _ => {}
        }

        self.left = self.left.clamp(
            1, HEIGHT - PADDLE - 1
        );

        self.right = self.right.clamp(
            1, HEIGHT - PADDLE - 1
        );
    }

    // 一轮结束后重新发球
    fn reset_ball(&mut self, direction: i32) {
        self.ball_x = WIDTH / 2;
        self.ball_y = HEIGHT / 2;
        self.dx = direction;

        self.dy = if
            (self.score_left + self.score_right) % 2 == 0
        {
            1
        } else {
            -1
        };
    }

    // 小球运动及二维碰撞检测
    fn tick(&mut self) {
        let mut ny = self.ball_y + self.dy;

        // 上下边界碰撞
        if ny <= 0 || ny >= HEIGHT - 1 {
            self.dy = -self.dy;
            ny = self.ball_y + self.dy;
        }

        let mut nx = self.ball_x + self.dx;

        // 左侧球拍碰撞
        if self.dx < 0
            && nx == 1
            && ny >= self.left
            && ny < self.left + PADDLE
        {
            self.dx = 1;
            nx = self.ball_x + self.dx;
            self.hits += 1;
        }

        // 右侧球拍碰撞
        if self.dx > 0
            && nx == WIDTH - 2
            && ny >= self.right
            && ny < self.right + PADDLE
        {
            self.dx = -1;
            nx = self.ball_x + self.dx;
            self.hits += 1;
        }

        // 越过左边界，右侧玩家得分
        if nx <= 0 {
            self.score_right += 1;
            self.reset_ball(-1);
            return;
        }

        // 越过右边界，左侧玩家得分
        if nx >= WIDTH - 1 {
            self.score_left += 1;
            self.reset_ball(1);
            return;
        }

        self.ball_x = nx;
        self.ball_y = ny;
    }

    fn finished(&self) -> bool {
        self.score_left >= TARGET
            || self.score_right >= TARGET
    }
}

// 固定容量的画面缓冲区
// 一次性输出完整画面，减少终端闪烁
struct Frame {
    data: [u8; 1600],
    len: usize,
}

impl Frame {
    fn new() -> Self {
        Self {
            data: [0; 1600],
            len: 0,
        }
    }
}

impl Write for Frame {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        let end = self.len + s.len();

        if end > self.data.len() {
            return Err(fmt::Error);
        }

        self.data[self.len..end]
            .copy_from_slice(s.as_bytes());

        self.len = end;
        Ok(())
    }
}

// 游戏画面渲染
fn render(game: &Game, parent: isize, child: isize) {
    let mut frame = Frame::new();

    let _ = write!(frame, "\x1b[H");

    let _ = write!(
        frame,
        "\x1b[1;36m   rCore Dual-Process PONG\x1b[0m\r\n"
    );

    let _ = write!(
        frame,
        "   Engine PID: {}  Input PID: {}     \r\n",
        parent, child
    );

    let _ = write!(
        frame,
        "   P1: {}          P2: {}          \r\n",
        game.score_left, game.score_right
    );

    for y in 0..HEIGHT {
        for x in 0..WIDTH {
            let c = if
                (y == 0 || y == HEIGHT - 1)
                && (x == 0 || x == WIDTH - 1)
            {
                '+'
            } else if y == 0 || y == HEIGHT - 1 {
                '-'
            } else if x == 0 || x == WIDTH - 1 {
                '|'
            } else if
                x == game.ball_x && y == game.ball_y
            {
                'O'
            } else if
                x == 1
                && y >= game.left
                && y < game.left + PADDLE
            {
                '#'
            } else if
                x == WIDTH - 2
                && y >= game.right
                && y < game.right + PADDLE
            {
                '#'
            } else if x == WIDTH / 2 && y % 2 == 0 {
                ':'
            } else {
                ' '
            };

            let _ = frame.write_char(c);
        }

        let _ = frame.write_str("\r\n");
    }

    let _ = write!(
        frame,
        "   P1: W/S   P2: I/K   Q: Quit\r\n"
    );

    let _ = write!(
        frame,
        "   IPC messages: {}  Hits: {}       \r\n",
        game.messages, game.hits
    );

    let _ = write!(
        frame,
        "   First to {} points wins.         \r\n",
        TARGET
    );

    write(STDOUT, &frame.data[..frame.len]);
}

// 碰撞和计分的确定性自检
fn physics_test() {
    let mut g = Game::new();

    // 上边界反弹
    g.ball_y = 1;
    g.dy = -1;
    g.tick();
    assert_eq!(g.dy, 1);

    // 左球拍碰撞反弹
    g.ball_x = 2;
    g.ball_y = g.left + 1;
    g.dx = -1;
    g.dy = 1;
    g.tick();
    assert_eq!(g.dx, 1);
    assert_eq!(g.hits, 1);

    // 右球拍碰撞反弹
    g.ball_x = WIDTH - 3;
    g.ball_y = g.right + 1;
    g.dx = 1;
    g.dy = 1;
    g.tick();
    assert_eq!(g.dx, -1);
    assert_eq!(g.hits, 2);

    // 越过左边界
    g.ball_x = 1;
    g.dx = -1;
    g.tick();
    assert_eq!(g.score_right, 1);

    // 越过右边界
    g.ball_x = WIDTH - 2;
    g.dx = 1;
    g.tick();
    assert_eq!(g.score_left, 1);

    // 球拍移动边界
    for _ in 0..HEIGHT {
        g.control(b'w');
        g.control(b'k');
    }

    assert_eq!(g.left, 1);
    assert_eq!(g.right, HEIGHT - PADDLE - 1);
}

#[unsafe(no_mangle)]
pub extern "C" fn main() -> i32 {
    physics_test();

    let parent = getpid() as isize;

    // 创建 IPC 通道
    if ipc(0, 0) != 0 {
        println!("PONG: IPC initialization failed");
        return -1;
    }

    // 创建独立键盘输入子进程
    let child = fork() as isize;

    if child < 0 {
        println!("PONG: fork failed");
        return -1;
    }

    if child == 0 {
        return keyboard_process();
    }

    // 以下逻辑仅由父进程执行
    let mut game = Game::new();
    let mut quit = false;
    let mut input_error = false;

    write(STDOUT, b"\x1b[2J\x1b[H\x1b[?25l");

    while !quit && !game.finished() {
        // 接收子进程发送的所有待处理指令
        loop {
            let message = ipc(2, 0);

            if message == 0 {
                break;
            }

            if message < 0 {
                input_error = true;
                quit = true;
                break;
            }

            game.messages += 1;

            if message as u8 == b'q' {
                quit = true;
                break;
            }

            game.control(message as u8);
        }

        if quit {
            break;
        }

        render(&game, parent, child);
        sleep(FRAME_MS);
        game.tick();
    }

    // 显示最终画面
    render(&game, parent, child);

    // 通知子进程退出
    ipc(3, 0);

    let mut exit_code = 0;
    let dead_pid = waitpid(child, &mut exit_code);

    // 恢复光标
    write(STDOUT, b"\x1b[?25h\r\n");

    println!("============================================");

    if input_error {
        println!("PONG: input process failed");
    } else if game.score_left >= TARGET {
        println!("GAME OVER: Player 1 wins!");
    } else if game.score_right >= TARGET {
        println!("GAME OVER: Player 2 wins!");
    } else {
        println!("Game terminated by player.");
    }

    println!(
        "Final score: {} - {}",
        game.score_left, game.score_right
    );

    println!(
        "IPC messages received: {}",
        game.messages
    );

    println!("Paddle collisions: {}", game.hits);

    println!(
        "Child PID {} reaped, exit code = {}",
        dead_pid, exit_code
    );

    println!("Physics self-test: PASS");

    if !input_error && dead_pid == child && exit_code == 0 {
        println!("PONG dual-process test: PASS");
        0
    } else {
        println!("PONG dual-process test: FAIL");
        -1
    }
}
