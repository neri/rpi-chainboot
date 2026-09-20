//! YMODEM-1K receiver, wire compatible with lrzsz's `sb` (and therefore with
//! minicom / picocom / TeraTerm) so that the host side is a convenience rather
//! than a requirement.
//!
//! The handshake and the completion check that the design asks for both fall
//! out of the standard sequence:
//!
//!   * we poll 'C' - that tells the sender we exist and are ready;
//!   * block 0 carries the name and size - that tells us the sender exists and
//!     what it is about to send;
//!   * EOT/ACK plus the closing empty block 0 make both sides agree that the
//!     transfer finished.

use crate::crc::crc16;
use crate::uart::Uart;

const SOH: u8 = 0x01;
const STX: u8 = 0x02;
const EOT: u8 = 0x04;
const ACK: u8 = 0x06;
const NAK: u8 = 0x15;
const CAN: u8 = 0x18;
const CRC_MODE: u8 = b'C';

const POLL_INTERVAL_US: u64 = 3_000_000;
const BYTE_TIMEOUT_US: u64 = 1_000_000;
const BLOCK_TIMEOUT_US: u64 = 10_000_000;
const CLOSE_TIMEOUT_US: u64 = 3_000_000;
const MAX_ERRORS: u32 = 10;

pub enum Error {
    Canceled,
    TooLarge,
    BadSequence,
    TooManyErrors,
}

impl Error {
    pub fn msg(&self) -> &'static str {
        match self {
            Error::Canceled => "canceled-by-sender",
            Error::TooLarge => "image-too-large",
            Error::BadSequence => "block-out-of-sequence",
            Error::TooManyErrors => "too-many-errors",
        }
    }
}

pub struct Transfer {
    pub len: usize,
    pub name_len: usize,
}

enum Frame {
    Block(u8, usize),
    Eot,
    Cancel,
    Bad,
}

/// Receives one file straight into `dst`, which is at most `max` bytes long.
/// The name goes into `name`; the returned `name_len` says how much of it is valid.
pub fn receive(u: &Uart, dst: *mut u8, max: usize, name: &mut [u8]) -> Result<Transfer, Error> {
    let mut blk = [0u8; 1024];
    let mut errors = 0u32;

    // Poll 'C' until the sender answers with block 0.  No overall timeout: the
    // board may well sit here for minutes waiting for a human.
    let (name_len, size) = loop {
        u.putc(CRC_MODE);
        match next_frame(u, &mut blk, POLL_INTERVAL_US) {
            None => continue,
            Some(Frame::Block(0, len)) => break parse_header(&blk[..len], name),
            Some(Frame::Cancel) => return Err(Error::Canceled),
            // A bad or out-of-place first block: keep polling, 'C' makes the
            // sender retransmit block 0 without dropping out of CRC mode.
            Some(_) => {
                errors += 1;
                if errors > MAX_ERRORS {
                    return cancel(u, Error::TooManyErrors);
                }
            }
        }
    };

    if size > max {
        return cancel(u, Error::TooLarge);
    }
    u.putc(ACK);
    u.putc(CRC_MODE);

    let mut expected = 1u8;
    let mut got = 0usize;
    errors = 0;
    loop {
        match next_frame(u, &mut blk, BLOCK_TIMEOUT_US) {
            Some(Frame::Block(seq, len)) => {
                if seq == expected.wrapping_sub(1) {
                    u.putc(ACK); // our previous ACK was lost; re-ACK and drop it
                    continue;
                }
                if seq != expected || got + len > max {
                    return cancel(u, Error::BadSequence);
                }
                unsafe { core::ptr::copy_nonoverlapping(blk.as_ptr(), dst.add(got), len) };
                got += len;
                expected = expected.wrapping_add(1);
                errors = 0;
                u.putc(ACK);
            }
            Some(Frame::Eot) => {
                // Classic two-stage EOT: NAK the first one, ACK the repeat.
                // Senders that only send one EOT are happy with the ACK too.
                u.putc(NAK);
                let _ = next_frame(u, &mut blk, BYTE_TIMEOUT_US * 2);
                u.putc(ACK);
                break;
            }
            Some(Frame::Cancel) => return Err(Error::Canceled),
            Some(Frame::Bad) | None => {
                u.putc(NAK);
                errors += 1;
                if errors > MAX_ERRORS {
                    return cancel(u, Error::TooManyErrors);
                }
            }
        }
    }

    // Close the batch: the sender answers our 'C' with an empty block 0.
    u.putc(CRC_MODE);
    if let Some(Frame::Block(0, _)) = next_frame(u, &mut blk, CLOSE_TIMEOUT_US) {
        u.putc(ACK);
    }

    // Block 0 gives the exact length; without it fall back to what we received,
    // padding included.
    let len = if size > 0 { size } else { got };
    Ok(Transfer { len, name_len })
}

fn next_frame(u: &Uart, blk: &mut [u8; 1024], timeout_us: u64) -> Option<Frame> {
    let len: usize = loop {
        match u.read(timeout_us) {
            None => return None,
            Some(Err(())) => return Some(Frame::Bad),
            Some(Ok(SOH)) => break 128,
            Some(Ok(STX)) => break 1024,
            Some(Ok(EOT)) => return Some(Frame::Eot),
            Some(Ok(CAN)) => return Some(Frame::Cancel),
            Some(Ok(_)) => continue, // noise between frames
        }
    };

    let mut seq = [0u8; 2];
    let mut sum = [0u8; 2];
    if !fill(u, &mut seq) || seq[0] != !seq[1] {
        return Some(Frame::Bad);
    }
    if !fill(u, &mut blk[..len]) || !fill(u, &mut sum) {
        return Some(Frame::Bad);
    }
    if crc16(&blk[..len]) != u16::from_be_bytes(sum) {
        return Some(Frame::Bad);
    }
    Some(Frame::Block(seq[0], len))
}

fn fill(u: &Uart, buf: &mut [u8]) -> bool {
    for b in buf.iter_mut() {
        match u.read(BYTE_TIMEOUT_US) {
            Some(Ok(v)) => *b = v,
            _ => return false,
        }
    }
    true
}

/// Block 0 payload is `name\0<size> <modtime> <mode> ...\0`, NUL padded.
fn parse_header(b: &[u8], name: &mut [u8]) -> (usize, usize) {
    let mut n = 0;
    while n < b.len() && b[n] != 0 {
        if n < name.len() {
            name[n] = b[n];
        }
        n += 1;
    }
    let name_len = if n < name.len() { n } else { name.len() };

    let mut i = n + 1;
    while i < b.len() && b[i] == b' ' {
        i += 1;
    }
    let mut size = 0usize;
    while i < b.len() && b[i].is_ascii_digit() {
        size = size * 10 + (b[i] - b'0') as usize;
        i += 1;
    }
    (name_len, size)
}

fn cancel(u: &Uart, e: Error) -> Result<Transfer, Error> {
    for _ in 0..8 {
        u.putc(CAN);
    }
    // Let whatever the sender still has in flight drain away, so the next
    // attempt does not start in the middle of someone else's block.
    while u.read(BYTE_TIMEOUT_US).is_some() {}
    Err(e)
}
