//! Operates the program without a person and without a screen, for trials. Commands come by HTTP, one
//! in each line, and are carried out one after the other:
//!
//! ```text
//! cargo run --features drive --example drive -- [--window] [port]
//! curl --data-binary $'add C:\\photos\nuntil Cropped\nclick Print\nshot page.png' localhost:9315
//! ```

#[path = "../tests/support/hand.rs"]
mod hand;

use fast_image_print::app::{self, window::Main};
use hand::{obey, without_screen};
use slint::{ComponentHandle, Weak};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;

fn main() {
    let options: Vec<String> = std::env::args().skip(1).collect();
    if !options.contains(&"--window".into()) {
        without_screen();
    }
    let port: u16 = options.iter().find_map(|o| o.parse().ok()).unwrap_or(9315);
    let ui = app::open().unwrap();
    let window = ui.as_weak();
    std::thread::spawn(move || serve(port, &window));
    ui.run().unwrap();
    app::finish();
    fast_image_print::shell::leave()
}

fn serve(port: u16, window: &Weak<Main>) {
    for connection in TcpListener::bind(("127.0.0.1", port)).unwrap().incoming().flatten() {
        let mut reader = BufReader::new(&connection);
        let mut length = 0;
        let mut line = String::new();
        while reader.read_line(&mut line).is_ok_and(|n| n > 2) {
            if let Some(n) = line.to_lowercase().strip_prefix("content-length:") {
                length = n.trim().parse().unwrap_or(0);
            }
            line.clear();
        }
        let mut commands = vec![0; length];
        if reader.read_exact(&mut commands).is_err() {
            continue;
        }
        let mut answer = String::new();
        for command in String::from_utf8_lossy(&commands).lines() {
            answer += &obey(command, window);
        }
        let _ = write!(&connection, "HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{answer}", answer.len());
    }
}
