#![no_std]
#![no_main]

#[macro_use]
extern crate user_lib;

use user_lib::{get_time, getchar, sleep};

const WIDTH: usize = 10;
const HEIGHT: usize = 20;
const FULL_ROW: u16 = (1u16 << WIDTH) - 1;

// I、O、T、S、Z、J、L 七种俄罗斯方块的初始形状
const SHAPES: [[(i32, i32); 4]; 7] = [
    [(0, 1), (1, 1), (2, 1), (3, 1)], // I
    [(1, 0), (2, 0), (1, 1), (2, 1)], // O
    [(1, 0), (0, 1), (1, 1), (2, 1)], // T
    [(1, 0), (2, 0), (0, 1), (1, 1)], // S
    [(0, 0), (1, 0), (1, 1), (2, 1)], // Z
    [(0, 0), (0, 1), (1, 1), (2, 1)], // J
    [(2, 0), (0, 1), (1, 1), (2, 1)], // L
];

const NAMES: [&str; 7] = ["I", "O", "T", "S", "Z", "J", "L"];

#[derive(Clone, Copy)]
struct Piece {
    kind: usize,
    x: i32,
    y: i32,
    rotation: u8,
}

impl Piece {
    fn new(kind: usize) -> Self {
        Self {
            kind,
            x: 3,
            y: 0,
            rotation: 0,
        }
    }

    // 将方块的局部坐标转换为棋盘坐标
    fn cells(&self) -> [(i32, i32); 4] {
        let mut result = [(0, 0); 4];

        for i in 0..4 {
            let (mut x, mut y) = SHAPES[self.kind][i];

            // O 型方块旋转后形状不变
            if self.kind != 1 {
                for _ in 0..self.rotation {
                    let nx = 3 - y;
                    y = x;
                    x = nx;
                }
            }

            result[i] = (self.x + x, self.y + y);
        }

        result
    }
}

struct Game {
    board: [u16; HEIGHT],
    piece: Piece,
    next_kind: usize,
    rng: u32,
    score: u32,
    lines: u32,
    level: u32,
    paused: bool,
    game_over: bool,
}

impl Game {
    fn new() -> Self {
        let mut game = Self {
            board: [0; HEIGHT],
            piece: Piece::new(0),
            next_kind: 0,
            rng: (get_time() as u32) | 1,
            score: 0,
            lines: 0,
            level: 1,
            paused: false,
            game_over: false,
        };

        game.next_kind = game.random_kind();
        game.spawn();
        game
    }

    // 使用简单的 Xorshift 算法随机生成方块种类
    fn random_kind(&mut self) -> usize {
        self.rng ^= self.rng << 13;
        self.rng ^= self.rng >> 17;
        self.rng ^= self.rng << 5;
        (self.rng as usize) % SHAPES.len()
    }

    // 检查方块是否越界或碰到已经固定的方块
    fn can_place(&self, piece: &Piece) -> bool {
        for (x, y) in piece.cells() {
            if x < 0 || x >= WIDTH as i32 || y < 0 || y >= HEIGHT as i32 {
                return false;
            }

            if self.board[y as usize] & (1u16 << (x as usize)) != 0 {
                return false;
            }
        }

        true
    }

    fn spawn(&mut self) {
        let kind = self.next_kind;
        self.next_kind = self.random_kind();
        self.piece = Piece::new(kind);

        if !self.can_place(&self.piece) {
            self.game_over = true;
        }
    }

    // 尝试左右移动或下落
    fn move_piece(&mut self, dx: i32, dy: i32) -> bool {
        let mut candidate = self.piece;
        candidate.x += dx;
        candidate.y += dy;

        if self.can_place(&candidate) {
            self.piece = candidate;
            true
        } else {
            false
        }
    }

    // 顺时针旋转，并尝试简单的左右位置修正
    fn rotate(&mut self) -> bool {
        let original = self.piece;
        let mut candidate = original;
        candidate.rotation = (candidate.rotation + 1) % 4;

        for dx in [0, -1, 1, -2, 2] {
            candidate.x = original.x + dx;

            if self.can_place(&candidate) {
                self.piece = candidate;
                return true;
            }
        }

        false
    }

    // 从底向上检测满行，消除后将上面的行下移
    fn clear_lines(&mut self) -> usize {
        let mut removed = 0;
        let mut y = HEIGHT;

        while y > 0 {
            let row = y - 1;

            if self.board[row] == FULL_ROW {
                for k in (1..=row).rev() {
                    self.board[k] = self.board[k - 1];
                }

                self.board[0] = 0;
                removed += 1;

                // 消除后继续检查当前行
            } else {
                y -= 1;
            }
        }

        removed
    }

    // 方块落地：固定到棋盘、消行、计算分数
    fn lock_piece(&mut self) {
        for (x, y) in self.piece.cells() {
            self.board[y as usize] |= 1u16 << (x as usize);
        }

        let removed = self.clear_lines();

        if removed > 0 {
            // 单消100、双消300、三消500、四消800
            const POINTS: [u32; 5] = [0, 100, 300, 500, 800];

            self.score += POINTS[removed] * self.level;
            self.lines += removed as u32;
            self.level = 1 + self.lines / 10;
        }

        self.spawn();
    }

    fn tick(&mut self) {
        if !self.move_piece(0, 1) {
            self.lock_piece();
        }
    }

    // 直接下落到底部
    fn hard_drop(&mut self) {
        while self.move_piece(0, 1) {
            self.score += 2;
        }

        self.lock_piece();
    }

    // 等级越高，自动下落间隔越短
    fn fall_delay(&self) -> isize {
        let reduction = self.level.saturating_sub(1).saturating_mul(65);
        700u32.saturating_sub(reduction).max(100) as isize
    }

    fn draw(&self) {
        // 清屏并将光标移动到左上角
        print!("\x1b[2J\x1b[H");

        println!("================================");
        println!("           TETRIS OS4");
        println!("================================");
        println!(
            "Score: {}   Lines: {}   Level: {}",
            self.score, self.lines, self.level
        );
        println!();

        // 计算预测落点，用 .. 标记
        let mut ghost = self.piece;

        if !self.game_over {
            loop {
                let mut lower = ghost;
                lower.y += 1;

                if !self.can_place(&lower) {
                    break;
                }

                ghost = lower;
            }
        }

        println!("+--------------------+");

        for y in 0..HEIGHT {
            let mut row = [b' '; WIDTH * 2];

            for x in 0..WIDTH {
                let fixed = self.board[y] & (1u16 << x) != 0;

                let active = !self.game_over
                    && self
                        .piece
                        .cells()
                        .iter()
                        .any(|&(px, py)| px == x as i32 && py == y as i32);

                let predicted = !self.game_over
                    && ghost
                        .cells()
                        .iter()
                        .any(|&(px, py)| px == x as i32 && py == y as i32);

                let i = x * 2;

                if fixed {
                    row[i] = b'#';
                    row[i + 1] = b'#';
                } else if active {
                    row[i] = b'[';
                    row[i + 1] = b']';
                } else if predicted {
                    row[i] = b'.';
                    row[i + 1] = b'.';
                }
            }

            let text = core::str::from_utf8(&row).unwrap();
            println!("|{}|", text);
        }

        println!("+--------------------+");
        println!();
        println!("Next: {}", NAMES[self.next_kind]);

        let preview = Piece {
            kind: self.next_kind,
            x: 0,
            y: 0,
            rotation: 0,
        };

        for y in 0..3 {
            let mut row = [b' '; 8];

            for (px, py) in preview.cells() {
                if py == y && px >= 0 && px < 4 {
                    let i = (px as usize) * 2;
                    row[i] = b'[';
                    row[i + 1] = b']';
                }
            }

            println!("  {}", core::str::from_utf8(&row).unwrap());
        }

        println!();
        println!("A/D: Move    W: Rotate");
        println!("S: Down      SPACE: Drop");
        println!("P: Pause     Q: Quit");

        if self.paused {
            println!("===== PAUSED =====");
        } else if self.game_over {
            println!("===== GAME OVER =====");
            println!("Press R to restart or Q to quit");
        } else {
            println!("Game running...");
        }
    }
}

#[unsafe(no_mangle)]
extern "C" fn main() -> i32 {
    let mut game = Game::new();
    let mut last_fall = get_time();

    // 隐藏光标
    print!("\x1b[?25l");
    game.draw();

    loop {
        let key = getchar();
        let mut changed = false;

        match key {
            b'q' | b'Q' => break,

            b'r' | b'R' if game.game_over => {
                game = Game::new();
                last_fall = get_time();
                changed = true;
            }

            b'p' | b'P' if !game.game_over => {
                game.paused = !game.paused;
                last_fall = get_time();
                changed = true;
            }

            _ if game.game_over || game.paused => {}

            b'a' | b'A' => changed = game.move_piece(-1, 0),

            b'd' | b'D' => changed = game.move_piece(1, 0),

            b'w' | b'W' => changed = game.rotate(),

            b's' | b'S' => {
                if game.move_piece(0, 1) {
                    game.score += 1;
                } else {
                    game.lock_piece();
                }
                changed = true;
            }

            b' ' => {
                game.hard_drop();
                last_fall = get_time();
                changed = true;
            }

            _ => {}
        }

        let now = get_time();

        if !game.paused && !game.game_over
            && now - last_fall >= game.fall_delay()
        {
            game.tick();
            last_fall = now;
            changed = true;
        }

        if changed {
            game.draw();
        }

        sleep(25);
    }

    // 恢复光标
    print!("\x1b[?25h");
    println!("\nTetris finished. Final score: {}", game.score);

    0
}
