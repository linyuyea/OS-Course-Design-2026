#![no_std]
#![no_main]

#[macro_use]
extern crate user_lib;

// 第 13/14 个批处理用户程序只发起一次绘图请求。
#[unsafe(no_mangle)]
extern "C" fn main() -> i32 {
    let piece_id: [u8; 1] = [12];
    // 演示专用写入通道：0x4F53 ('OS')，非通用图形 syscall。
    let result = user_lib::write(0x4F53, &piece_id);
    if result == 1 {
        println!("USER PIECE: 13/14 S-{} submitted", 6);
        0
    } else {
        println!("USER PIECE: 13/14 FAILED, return={}", result);
        1
    }
}
