#![no_std]
#![no_main]

#[macro_use]
extern crate user_lib;

use user_lib::{get_time, getchar};

#[unsafe(no_mangle)]
extern "C" fn main() -> i32 {
    println!("\n===== TETRIS INPUT TEST =====");
    println!("Press W / A / S / D or Q.");
    println!("Input test runs for 15 seconds.");
    println!("Press Q to exit early.");

    let start = get_time();
    let mut received = 0usize;

    while get_time() - start < 15_000 {
        let ch = getchar();

        if ch != 0 {
            received += 1;
            println!("KEY = {} (ASCII {})", ch as char, ch);

            if ch == b'q' || ch == b'Q' {
                break;
            }
        }
    }

    println!("Input test finished. Received {} keys.", received);
    0
}
