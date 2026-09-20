//! Plain serial terminal: what the tool turns into once the kernel is running.

use anyhow::Result;
use crossterm::terminal::{disable_raw_mode, enable_raw_mode};
use serialport::SerialPort;
use std::io::{ErrorKind, Read, Write};
use std::thread;

/// Ctrl-C always works, whatever escape key was chosen.  In raw mode it is just
/// a byte and no longer a signal, so without this there would be no way out for
/// anyone whose keyboard cannot produce the escape key.
const CTRL_C: u8 = 0x03;

/// Turns 'q' into Ctrl-Q.  `]` (the default) gives the telnet-style Ctrl-].
pub fn ctrl(c: char) -> u8 {
    (c.to_ascii_uppercase() as u8) & 0x1f
}

/// Spells a control byte the way it is typed, for the banner.
pub fn name(key: u8) -> String {
    format!("Ctrl-{}", (key | 0x40) as char)
}

pub fn monitor(port: &mut dyn SerialPort, escape: u8) -> Result<()> {
    let mut rx = port.try_clone()?;
    thread::spawn(move || {
        let mut buf = [0u8; 512];
        let mut out = std::io::stdout();
        let mut cooked = Vec::with_capacity(1024);
        let mut prev = 0u8;
        loop {
            match rx.read(&mut buf) {
                Ok(0) => {}
                Ok(n) => {
                    cook(&buf[..n], &mut prev, &mut cooked);
                    let _ = out.write_all(&cooked);
                    let _ = out.flush();
                }
                Err(e) if e.kind() == ErrorKind::TimedOut => {}
                Err(_) => break,
            }
        }
    });

    // Raw mode fails when stdin is a pipe; that is fine, it just means nobody
    // is typing.
    let raw = enable_raw_mode().is_ok();
    eprint!("-- terminal attached: {} or Ctrl-C to quit --\r\n", name(escape));
    let result = pump(port, escape);
    if raw {
        disable_raw_mode()?;
    }
    eprint!("\r\n-- terminal detached --\r\n");
    result
}

/// Raw mode switches off the terminal's own LF -> CRLF translation, so a kernel
/// that prints bare newlines would staircase down the screen.  Put the CR back,
/// but only when the sender did not already send one.  `prev` carries the last
/// byte across reads, since a CRLF can straddle two of them.
fn cook(input: &[u8], prev: &mut u8, out: &mut Vec<u8>) {
    out.clear();
    for &b in input {
        if b == b'\n' && *prev != b'\r' {
            out.push(b'\r');
        }
        out.push(b);
        *prev = b;
    }
}

fn pump(port: &mut dyn SerialPort, escape: u8) -> Result<()> {
    let mut stdin = std::io::stdin();
    let mut b = [0u8; 1];
    loop {
        if stdin.read(&mut b)? == 0 || b[0] == escape || b[0] == CTRL_C {
            return Ok(());
        }
        port.write_all(&b)?;
        port.flush()?;
    }
}

#[cfg(test)]
mod tests {
    use super::cook;

    fn run(chunks: &[&[u8]]) -> Vec<u8> {
        let (mut prev, mut buf, mut all) = (0u8, Vec::new(), Vec::new());
        for c in chunks {
            cook(c, &mut prev, &mut buf);
            all.extend_from_slice(&buf);
        }
        all
    }

    #[test]
    fn bare_lf_gets_a_cr() {
        assert_eq!(run(&[b"a\nb\n"]), b"a\r\nb\r\n");
    }

    #[test]
    fn existing_crlf_is_left_alone() {
        assert_eq!(run(&[b"a\r\nb\r\n"]), b"a\r\nb\r\n");
    }

    #[test]
    fn cr_and_lf_split_across_reads() {
        assert_eq!(run(&[b"a\r", b"\nb"]), b"a\r\nb");
    }

    #[test]
    fn lone_cr_is_untouched() {
        assert_eq!(run(&[b"a\rb"]), b"a\rb");
    }
}
