#![no_std]
#![no_main]

use libos::{Errno, FD_STDIN, FD_STDOUT, entry, read, write, yield_cpu};

entry!(main);

fn write_all(buf: &[u8]) -> Result<(), Errno> {
    let mut offset = 0usize;
    while offset < buf.len() {
        match write(FD_STDOUT, &buf[offset..]) {
            Ok(0) => return Err(Errno::BrokenPipe),
            Ok(n) => offset += n,
            Err(Errno::WouldBlock) => yield_cpu(),
            Err(err) => return Err(err),
        }
    }
    Ok(())
}

fn main() -> u64 {
    let mut buf = [0u8; 128];
    loop {
        match read(FD_STDIN, &mut buf) {
            Ok(0) => return 0,
            Ok(n) => {
                for b in &mut buf[..n] {
                    b.make_ascii_uppercase();
                }
                if write_all(&buf[..n]).is_err() {
                    return 1;
                }
            }
            Err(Errno::WouldBlock) => yield_cpu(),
            Err(_) => return 1,
        }
    }
}
