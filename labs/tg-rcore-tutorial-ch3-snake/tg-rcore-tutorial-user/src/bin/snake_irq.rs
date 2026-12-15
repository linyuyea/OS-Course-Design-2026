#![no_std]
#![no_main]
#[macro_use]
extern crate user_lib;
#[path = "../snake_game.rs"]
mod snake_game;
#[unsafe(no_mangle)]
extern "C" fn main() -> i32 { snake_game::run("UART INTERRUPT (PLIC)") }
