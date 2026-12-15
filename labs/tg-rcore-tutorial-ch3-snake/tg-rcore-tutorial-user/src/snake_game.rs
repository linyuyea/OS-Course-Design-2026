//! OS3_SNAKE_V1: user-space Snake game, no_std, no kernel-side game logic.
use user_lib::{get_time, sched_yield, write};

const W: i16 = 26;
const H: i16 = 12;
const MAX_LEN: usize = 90;
const FRAME_MS: isize = 270;

#[derive(Clone, Copy, PartialEq, Eq)]
struct Cell { x: i16, y: i16 }

struct Game {
    parts: [Cell; MAX_LEN],
    length: usize,
    food: Cell,
    direction: (i16, i16),
    started: bool,
    alive: bool,
    won: bool,
    seed: u32,
}

impl Game {
    fn new() -> Self {
        let mut parts = [Cell {x:0,y:0}; MAX_LEN];
        parts[0]=Cell{x:5,y:6};
        parts[1]=Cell{x:4,y:6};
        parts[2]=Cell{x:3,y:6};
        Self { parts, length:3, food:Cell{x:17,y:5}, direction:(1,0),
               started:false, alive:true, won:false, seed: 0x91317 }
    }

    fn occupied(&self, c: Cell, count: usize) -> bool {
        self.parts[..count].iter().any(|&p|p==c)
    }

    fn choose_food(&mut self) {
        if self.length == MAX_LEN { self.won = true; self.alive = false; return; }
        for _ in 0..(W as usize * H as usize * 2) {
            self.seed = self.seed.wrapping_mul(1664525).wrapping_add(1013904223);
            let x = (self.seed % W as u32) as i16;
            self.seed = self.seed.wrapping_mul(1664525).wrapping_add(1013904223);
            let y = (self.seed % H as u32) as i16;
            let c = Cell{x,y};
            if !self.occupied(c, self.length) { self.food = c; return; }
        }
        self.won = true;
        self.alive = false;
    }

    fn apply_key(&mut self, byte: u8) -> bool {
        let want = match byte.to_ascii_lowercase() {
            b'w' => (0,-1),
            b's' => (0,1),
            b'a' => (-1,0),
            b'd' => (1,0),
            b'q' => return true,
            b'r' => { *self = Self::new(); return false; },
            b'p' => { if self.alive { self.started = !self.started; } return false; },
            _ => return false,
        };
        if !self.started && self.alive { self.started=true; }
        if want.0 != -self.direction.0 || want.1 != -self.direction.1 {
            self.direction=want;
        }
        false
    }

    fn step(&mut self) {
        if !self.started || !self.alive {return;}
        let next=Cell{x:self.parts[0].x+self.direction.0,
                      y:self.parts[0].y+self.direction.1};
        if next.x<0 || next.x>=W || next.y<0 || next.y>=H {
            self.alive=false;
            return;
        }
        let grow = next==self.food;
        let collisions = if grow {self.length} else {self.length-1};
        if self.occupied(next,collisions) {self.alive=false;return;}
        if grow && self.length < MAX_LEN {self.length+=1;}
        for i in (1..self.length).rev() { self.parts[i]=self.parts[i-1]; }
        self.parts[0]=next;
        if grow {self.choose_food();}
    }
}

fn append(b:&mut [u8], n:&mut usize, piece:&[u8]) {
    let start = *n;
    let end = start + piece.len();
    if end <= b.len() {
        b[start..end].copy_from_slice(piece);
        *n = end;
    }
}
fn decimal(buf:&mut [u8], n:&mut usize, mut value:usize) {
    let mut temp=[0u8;20];
    let mut z=0;
    loop {
        temp[z]=(value%10) as u8+b'0';
        z+=1;value/=10;
        if value==0 {break;}
    }
    while z>0 {z-=1;append(buf,n,&temp[z..z+1]);}
}

fn show(g:&Game, mode:&str) {
    let mut b=[0u8;2048];let mut n=0usize;
    append(&mut b,&mut n,b"\x1b[2J\x1b[H");
    append(&mut b,&mut n,b"OS LAB 3 | USER-SPACE SNAKE | INPUT: ");
    append(&mut b,&mut n,mode.as_bytes());
    append(&mut b,&mut n,b"\r\nW/A/S/D turn  P pause  R restart  Q quit\r\n");
    append(&mut b,&mut n,b"Score: ");decimal(&mut b,&mut n,g.length-3);
    if g.won {append(&mut b,&mut n,b"  | YOU WIN!");}
    else if !g.alive {append(&mut b,&mut n,b"  | GAME OVER - R to restart");}
    else if !g.started {append(&mut b,&mut n,b"  | Press W/A/S/D to start");}
    else {append(&mut b,&mut n,b"  | RUNNING");}
    append(&mut b,&mut n,b"\r\n");
    for y in -1..=H {
        for x in -1..=W {
            let c=if x==-1 || x==W || y==-1 || y==H {b'#'}
                  else if g.parts[0] == (Cell{x,y}) {b'@'}
                  else if g.occupied(Cell{x,y},g.length) {b'o'}
                  else if g.food == (Cell{x,y}) {b'*'}
                  else {b' '};
            append(&mut b,&mut n,&[c]);
        }
        append(&mut b,&mut n,b"\r\n");
    }
    append(&mut b,&mut n,b"@ head  o body  * food\r\n");
    let _=write(1,&b[..n]);
}

// Use the syscall layer's real READ (63), writing into mutable user memory.
// The existing user_lib::read takes &[u8], so we use the raw syscall wrapper.
fn get_key() -> Option<u8> {
    let mut value=0u8;
    let count=unsafe {
        user_lib::native::syscall3(
            user_lib::SyscallId::READ,
            0,
            &mut value as *mut u8 as usize,
            1,
        )
    };
    if count==1 {Some(value)} else {None}
}

pub fn run(mode:&str) -> i32 {
    let mut g=Game::new();
    show(&g,mode);
    let mut last=get_time();
    loop {
        if let Some(key)=get_key() {
            let old_started=g.started;
            if g.apply_key(key) {return 0;}
            if !old_started && g.started {last=get_time();}
            show(&g,mode);
        }
        let now=get_time();
        if g.started && g.alive && now-last>=FRAME_MS {
            g.step();
            show(&g,mode);
            last=now;
        }
        sched_yield();
    }
}
