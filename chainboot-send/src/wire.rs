//! YMODEM-1K sender.  Deliberately the same wire protocol lrzsz's `sb` speaks,
//! so that minicom can stand in for this tool at any time.

use anyhow::{bail, Result};
use serialport::SerialPort;
use std::io::ErrorKind;
use std::time::{Duration, Instant};

const SOH: u8 = 0x01;
const STX: u8 = 0x02;
const EOT: u8 = 0x04;
const ACK: u8 = 0x06;
const NAK: u8 = 0x15;
const CAN: u8 = 0x18;
const CRC_MODE: u8 = b'C';
const PAD: u8 = 0x1a;

const MAX_RETRIES: u32 = 10;
const REPLY_TIMEOUT: Duration = Duration::from_secs(10);

pub fn crc16(data: &[u8]) -> u16 {
    let mut crc = 0u16;
    for &b in data {
        crc ^= (b as u16) << 8;
        for _ in 0..8 {
            crc = if crc & 0x8000 != 0 { (crc << 1) ^ 0x1021 } else { crc << 1 };
        }
    }
    crc
}

pub fn crc32(data: &[u8]) -> u32 {
    let mut crc = !0u32;
    for &b in data {
        crc ^= b as u32;
        for _ in 0..8 {
            crc = if crc & 1 != 0 { (crc >> 1) ^ 0xedb8_8320 } else { crc >> 1 };
        }
    }
    !crc
}

/// Reads one byte, echoing anything that is not protocol traffic to stdout so
/// the loader's messages stay visible.
pub fn read_byte(port: &mut dyn SerialPort, deadline: Instant) -> Option<u8> {
    let mut b = [0u8; 1];
    while Instant::now() < deadline {
        match port.read(&mut b) {
            Ok(1) => return Some(b[0]),
            Ok(_) => {}
            Err(e) if e.kind() == ErrorKind::TimedOut => {}
            Err(_) => return None,
        }
    }
    None
}

/// Waits for the loader to start polling 'C'.  That is the handshake: it proves
/// something is alive on the other end and ready to receive.
pub fn wait_for_poll(port: &mut dyn SerialPort, timeout: Duration, echo: &mut Vec<u8>) -> Result<()> {
    let deadline = Instant::now() + timeout;
    loop {
        match read_byte(port, deadline) {
            Some(CRC_MODE) => return Ok(()),
            Some(b) => echo.push(b),
            None => bail!("timed out waiting for the loader to poll 'C' (is it running?)"),
        }
    }
}

pub fn send(port: &mut dyn SerialPort, name: &str, data: &[u8], verbose: bool) -> Result<()> {
    send_header(port, name, data.len())?;
    expect(port, ACK, "block 0")?;
    expect(port, CRC_MODE, "start of data")?;

    let mut seq = 1u8;
    let mut off = 0usize;
    while off < data.len() {
        let len = if data.len() - off <= 128 { 128 } else { 1024 };
        let mut payload = vec![PAD; len];
        let n = len.min(data.len() - off);
        payload[..n].copy_from_slice(&data[off..off + n]);
        send_block(port, seq, &payload)?;
        if verbose {
            eprintln!("block {seq} ({n} bytes)");
        }
        off += n;
        seq = seq.wrapping_add(1);
    }

    // EOT, retried until the receiver acknowledges it rather than NAKs it.
    let mut acked = false;
    for _ in 0..MAX_RETRIES {
        port.write_all(&[EOT])?;
        port.flush()?;
        match reply(port)? {
            ACK => {
                acked = true;
                break;
            }
            NAK => continue,
            b => bail!("unexpected answer {b:#04x} to EOT"),
        }
    }
    if !acked {
        bail!("receiver never acknowledged EOT");
    }

    // Closing an all-zero block 0 ends the batch; both sides now agree the
    // transfer completed.
    expect(port, CRC_MODE, "end of batch")?;
    send_block(port, 0, &[0u8; 128])?;
    Ok(())
}

fn send_header(port: &mut dyn SerialPort, name: &str, size: usize) -> Result<()> {
    let mut payload = vec![0u8; 128];
    let head = format!("{name}\0{size}\0");
    if head.len() > payload.len() {
        bail!("file name too long for a YMODEM header");
    }
    payload[..head.len()].copy_from_slice(head.as_bytes());
    send_block_raw(port, 0, &payload)
}

/// Sends one block and waits for its ACK, retrying on NAK.
fn send_block(port: &mut dyn SerialPort, seq: u8, payload: &[u8]) -> Result<()> {
    for _ in 0..MAX_RETRIES {
        send_block_raw(port, seq, payload)?;
        match reply(port)? {
            ACK => return Ok(()),
            NAK => continue,
            CAN => bail!("receiver canceled the transfer"),
            b => bail!("unexpected answer {b:#04x} to block {seq}"),
        }
    }
    bail!("block {seq} failed after {MAX_RETRIES} attempts")
}

fn send_block_raw(port: &mut dyn SerialPort, seq: u8, payload: &[u8]) -> Result<()> {
    let mut frame = Vec::with_capacity(payload.len() + 5);
    frame.push(if payload.len() == 1024 { STX } else { SOH });
    frame.push(seq);
    frame.push(!seq);
    frame.extend_from_slice(payload);
    frame.extend_from_slice(&crc16(payload).to_be_bytes());
    port.write_all(&frame)?;
    port.flush()?;
    Ok(())
}

fn reply(port: &mut dyn SerialPort) -> Result<u8> {
    let deadline = Instant::now() + REPLY_TIMEOUT;
    match read_byte(port, deadline) {
        Some(b) => Ok(b),
        None => bail!("timed out waiting for the receiver"),
    }
}

fn expect(port: &mut dyn SerialPort, want: u8, what: &str) -> Result<()> {
    let deadline = Instant::now() + REPLY_TIMEOUT;
    while let Some(b) = read_byte(port, deadline) {
        if b == want {
            return Ok(());
        }
        if b == CAN {
            bail!("receiver canceled at {what}");
        }
    }
    bail!("timed out waiting for {what}")
}

/// Tells the loader not to jump, after a CRC mismatch.
pub fn abort(port: &mut dyn SerialPort) -> Result<()> {
    port.write_all(b"A")?;
    port.flush()?;
    Ok(())
}
