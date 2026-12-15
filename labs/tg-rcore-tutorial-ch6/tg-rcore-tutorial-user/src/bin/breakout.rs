#![no_std]
#![no_main]
extern crate user_lib;
use user_lib::{print, read, write, sleep, open, close, STDIN, STDOUT, OpenFlags};

const W: usize = 40;
const H: usize = 16;
const PAD: i32 = 9;
const PAD_Y: i32 = H as i32 - 2;
const ALL_BRICKS: u32 = (1 << 24) - 1;

// Fixed little-endian format: magic, version, state fields, checksum.
const SAVE_PATH: &str = "breakout.sav\0";
const MAGIC: u32 = 0x364b5242;
const SAVE_VERSION: u32 = 1;
const SAVE_LEN: usize = 48;

// A 64-byte aligned, 64-byte object cannot cross a 4 KiB page.
// Avoid 4 KiB alignment on the small 8 KiB user stack.
#[repr(align(64))]
struct SaveBuffer([u8; SAVE_LEN + 1]);

struct GameState {
    x: i32, y: i32, dx: i32, dy: i32,
    paddle: i32, bricks: u32, score: u32, lives: u32,
    paused: bool,
}
impl GameState {
    fn new() -> Self {
        Self { x: 20, y: PAD_Y - 1, dx: 1, dy: -1,
               paddle: 16, bricks: ALL_BRICKS, score: 0, lives: 3, paused: false }
    }
    fn reset_ball(&mut self) {
        self.x = self.paddle + PAD / 2;
        self.y = PAD_Y - 1;
        self.dx = 1;
        self.dy = -1;
    }
    fn brick_at(&self, x: i32, y: i32) -> Option<u32> {
        if !(0..W as i32).contains(&x) || !(1..=3).contains(&y) || x % 5 == 4 {
            return None;
        }
        let b = 1u32 << ((y-1)*8 + x/5);
        if self.bricks & b != 0 { Some(b) } else { None }
    }
    fn tick(&mut self) {
        if self.paused || self.lives == 0 || self.bricks == 0 { return; }
        let mut nx = self.x + self.dx;
        let mut ny = self.y + self.dy;
        if nx < 0 || nx >= W as i32 {
            self.dx = -self.dx;
            nx = self.x + self.dx;
        }
        if ny < 0 { self.dy = 1; ny = self.y + 1; }
        if self.dy > 0 && ny == PAD_Y && nx >= self.paddle && nx < self.paddle + PAD {
            self.dy = -1;
            ny = self.y;
            let hit = nx - self.paddle;
            if hit < PAD / 3 { self.dx = -1; }
            if hit >= PAD * 2 / 3 { self.dx = 1; }
        }
        if ny >= H as i32 {
            self.lives -= 1;
            self.reset_ball();
            return;
        }
        if let Some(bit) = self.brick_at(nx, ny) {
            self.bricks &= !bit;
            self.score += 10;
            self.dy = -self.dy;
            ny = self.y;
            nx = self.x;
        }
        self.x = nx;
        self.y = ny;
    }
    fn encode(&self, buf: &mut [u8]) {
        let words = [MAGIC, SAVE_VERSION, self.x as u32, self.y as u32,
            self.dx as u32, self.dy as u32, self.paddle as u32,
            self.bricks, self.score, self.lives, self.paused as u32];
        for (i, word) in words.iter().enumerate() {
            buf[i * 4..i * 4 + 4].copy_from_slice(&word.to_le_bytes());
        }
        let sum = checksum(&buf[..SAVE_LEN - 4]);
        buf[SAVE_LEN - 4..SAVE_LEN].copy_from_slice(&sum.to_le_bytes());
    }
    fn decode(buf: &[u8]) -> Option<Self> {
        if buf.len() != SAVE_LEN { return None; }
        let word = |i: usize| u32::from_le_bytes(buf[i*4..i*4+4].try_into().unwrap());
        if word(0) != MAGIC || word(1) != SAVE_VERSION
            || word(11) != checksum(&buf[..SAVE_LEN-4]) || word(10) > 1 {
            return None;
        }
        let state = Self { x: word(2) as i32, y: word(3) as i32,
            dx: word(4) as i32, dy: word(5) as i32,
            paddle: word(6) as i32, bricks: word(7), score: word(8),
            lives: word(9), paused: word(10) != 0 };
        if !(0..W as i32).contains(&state.x) || !(0..H as i32).contains(&state.y)
            || ![-1, 1].contains(&state.dx) || ![-1, 1].contains(&state.dy)
            || !(0..=W as i32-PAD).contains(&state.paddle)
            || state.bricks & !ALL_BRICKS != 0 || state.lives > 3
            || state.score != (24 - state.bricks.count_ones()) * 10 {
            return None;
        }
        Some(state)
    }
    fn draw(&self, message: &str) {
        print!("\x1b[H\x1b[36;1mBREAKOUT - CH6\x1b[0m\r\n");
        print!("Score: {:3}   Lives: {}   Bricks: {:2}\r\n", self.score, self.lives, self.bricks.count_ones());
        print!("+----------------------------------------+\r\n");
        for y in 0..H {
            let mut line = [b' '; W+4];
            line[0] = b'|'; line[W+1] = b'|'; line[W+2] = b'\r'; line[W+3] = b'\n';
            for x in 0..W {
                line[x+1] = if self.x == x as i32 && self.y == y as i32 { b'o' }
                else if y as i32 == PAD_Y && x as i32 >= self.paddle && (x as i32) < self.paddle + PAD { b'=' }
                else if self.brick_at(x as i32, y as i32).is_some() { b'#' }
                else { b' ' };
            }
            let color = match y { 1 => "\x1b[31m", 2 => "\x1b[33m", 3 => "\x1b[32m", _ => "\x1b[0m" };
            print!("{}", color);
            let _ = write(STDOUT, &line);
        }
        print!("\x1b[0m+----------------------------------------+\r\n");
        print!("A/D: move P: pause R: reset Q: quit\r\nS: save L: load\r\n");
        let status = if self.lives == 0 { "GAME OVER - press R" } else if self.bricks == 0 { "YOU WIN - press R" } else if self.paused { "PAUSED" } else { "PLAYING" };
        print!("\x1b[2K{}\r\n", status);
        print!("\x1b[2K{}\r\n", message);
    }
}

fn checksum(bytes: &[u8]) -> u32 {
    bytes.iter().fold(2166136261u32, |h, &b| (h ^ b as u32).wrapping_mul(16777619))
}

fn save_game(game: &GameState) -> bool {
    let mut buf = SaveBuffer([0; SAVE_LEN + 1]);
    game.encode(&mut buf.0[..SAVE_LEN]);
    let fd = open(SAVE_PATH, OpenFlags::WRONLY | OpenFlags::CREATE | OpenFlags::TRUNC);
    if fd < 0 { return false; }
    let mut pos = 0;
    while pos < SAVE_LEN {
        let n = write(fd as usize, &buf.0[pos..SAVE_LEN]);
        if n <= 0 || n as usize > SAVE_LEN-pos { break; }
        pos += n as usize;
    }
    let closed = close(fd as usize);
    pos == SAVE_LEN && closed == 0
}

fn load_game() -> Option<GameState> {
    let fd = open(SAVE_PATH, OpenFlags::RDONLY);
    if fd < 0 { return None; }
    let mut buf = SaveBuffer([0; SAVE_LEN + 1]);
    let mut pos = 0;
    let mut ok = true;
    while pos < buf.0.len() {
        let n = read(fd as usize, &mut buf.0[pos..]);
        if n == 0 { break; }
        if n < 0 || n as usize > buf.0.len()-pos { ok = false; break; }
        pos += n as usize;
    }
    let closed = close(fd as usize);
    if !ok || pos != SAVE_LEN || closed != 0 { return None; }
    GameState::decode(&buf.0[..SAVE_LEN])
}

#[unsafe(no_mangle)]
pub extern "C" fn main() -> i32 {
    let mut game = GameState::new();
    let mut message = "No save/load operation yet";
    print!("\x1b[2J\x1b[H\x1b[?25l");
    loop {
        // Bounded polling prevents repeated key events from starving the game loop.
        for _ in 0..16 {
            let mut key = [0u8; 1];
            if read(STDIN, &mut key) != 1 { break; }
            match key[0] {
                b'a' | b'A' => game.paddle = (game.paddle - 2).max(0),
                b'd' | b'D' => game.paddle = (game.paddle + 2).min(W as i32-PAD),
                b'p' | b'P' => game.paused = !game.paused,
                b'r' | b'R' => { game = GameState::new(); message = "New game (save retained)"; }
                b's' | b'S' => {
                    message = if save_game(&game) { "SAVE OK: breakout.sav (48 bytes)" }
                              else { "SAVE FAILED" };
                }
                b'l' | b'L' => {
                    if let Some(mut saved) = load_game() {
                        // Freeze the restored state so the player can inspect it.
                        saved.paused = true;
                        game = saved;
                        message = "LOAD OK: restored; P to resume";
                    } else { message = "LOAD FAILED: missing or invalid save"; }
                }
                b'q' | b'Q' => { print!("\x1b[0m\x1b[?25h\x1b[2J\x1b[HGame exited.\r\n"); return 0; }
                _ => {}
            }
        }
        game.tick();
        game.draw(message);
        sleep(100);
    }
}
