#![no_std]
#![no_main]

use libos::{
    FD_STDOUT, O_CREATE, O_RDONLY, O_TRUNC, O_WRONLY, abi_version, clock_ticks, close, entry,
    getpid, list_dir, mkdir, open, print, println, read, read_line, spawn, unlink, waitpid, write,
};

entry!(main);

fn split_first_word(input: &str) -> (&str, &str) {
    let trimmed = input.trim();
    match trimmed.find(|c: char| c.is_ascii_whitespace()) {
        Some(idx) => (&trimmed[..idx], trimmed[idx..].trim_start()),
        None => (trimmed, ""),
    }
}

fn cmd_help() {
    println!("Built-in commands:");
    println!("  help                Show this help");
    println!("  ls [path]           List directory entries (default /)");
    println!("  cat <path>          Print file contents");
    println!("  write <path> <txt>  Create/overwrite file with text");
    println!("  mkdir <path>        Create directory");
    println!("  rm <path>           Remove file or empty directory");
    println!("  echo [text]         Print text");
    println!("  clear               Clear screen");
    println!("  uname               Show OS & ABI version");
    println!("  ticks               Show PIT ticks & uptime");
    println!("  pid                 Show current shell PID");
    println!("  run <path>          Execute ELF binary in isolated CR3");
    println!("  exit [code]         Exit shell");
}

fn cmd_ls(arg: &str) {
    let path = if arg.is_empty() { "/" } else { arg };
    let mut buf = [0u8; 1024];
    match list_dir(path, &mut buf) {
        Ok(0) => println!("(empty)"),
        Ok(n) => {
            if let Ok(text) = core::str::from_utf8(&buf[..n]) {
                print!("{text}");
            }
        }
        Err(err) => println!("ls: {path}: {err:?}"),
    }
}

fn cmd_cat(path: &str) {
    if path.is_empty() {
        println!("usage: cat <path>");
        return;
    }
    let fd = match open(path, O_RDONLY) {
        Ok(fd) => fd,
        Err(err) => {
            println!("cat: {path}: {err:?}");
            return;
        }
    };

    let mut buf = [0u8; 256];
    let mut last_byte = b'\n';
    loop {
        match read(fd, &mut buf) {
            Ok(0) => break,
            Ok(n) => {
                let _ = write(FD_STDOUT, &buf[..n]);
                last_byte = buf[n - 1];
            }
            Err(err) => {
                println!("\ncat: read error: {err:?}");
                break;
            }
        }
    }
    if last_byte != b'\n' {
        println!();
    }
    let _ = close(fd);
}

fn cmd_write(args: &str) {
    let (path, content) = split_first_word(args);
    if path.is_empty() {
        println!("usage: write <path> <text>");
        return;
    }
    let fd = match open(path, O_WRONLY | O_CREATE | O_TRUNC) {
        Ok(fd) => fd,
        Err(err) => {
            println!("write: {path}: {err:?}");
            return;
        }
    };
    match write(fd, content.as_bytes()) {
        Ok(n) => println!("wrote {n} bytes to {path}"),
        Err(err) => println!("write: {path}: {err:?}"),
    }
    let _ = close(fd);
}

fn cmd_run(path: &str) {
    if path.is_empty() {
        println!("usage: run <path>");
        return;
    }
    match spawn(path) {
        Ok(child_pid) => match waitpid(child_pid) {
            Ok(code) => println!("[sh] {path} (pid={child_pid}) exited with code {code}"),
            Err(err) => println!("run: waitpid({child_pid}): {err:?}"),
        },
        Err(err) => println!("run: {path}: {err:?}"),
    }
}

fn parse_u64(s: &str) -> Option<u64> {
    if s.is_empty() {
        return None;
    }
    let mut val = 0u64;
    for b in s.bytes() {
        if !b.is_ascii_digit() {
            return None;
        }
        val = val.checked_mul(10)?.checked_add(u64::from(b - b'0'))?;
    }
    Some(val)
}

fn main() -> u64 {
    println!(
        "=== Rust OS Shell (/bin/sh, pid={}, Ring 3, ABI v{}) ===",
        getpid(),
        abi_version()
    );
    println!("Type 'help' for available commands.");

    let mut line_buf = [0u8; 256];
    loop {
        print!("rust-os> ");
        let len = read_line(&mut line_buf);
        let Ok(line) = core::str::from_utf8(&line_buf[..len]) else {
            println!("sh: invalid UTF-8 input");
            continue;
        };
        let (cmd, rest) = split_first_word(line);
        match cmd {
            "" => {}
            "help" => cmd_help(),
            "ls" => cmd_ls(rest),
            "cat" => cmd_cat(rest),
            "write" => cmd_write(rest),
            "mkdir" => {
                if rest.is_empty() {
                    println!("usage: mkdir <path>");
                } else if let Err(err) = mkdir(rest) {
                    println!("mkdir: {rest}: {err:?}");
                }
            }
            "rm" => {
                if rest.is_empty() {
                    println!("usage: rm <path>");
                } else if let Err(err) = unlink(rest) {
                    println!("rm: {rest}: {err:?}");
                }
            }
            "echo" => println!("{rest}"),
            "clear" => {
                let _ = write(FD_STDOUT, b"\x0c");
            }
            "uname" => println!("Rust OS x86_64 bare-metal (Ring 3, ABI v{})", abi_version()),
            "ticks" => {
                let t = clock_ticks();
                println!("ticks={t} ({}.{:02} s)", t / 100, t % 100);
            }
            "pid" => println!("{}", getpid()),
            "run" => cmd_run(rest),
            "exit" => {
                let code = if rest.is_empty() {
                    0
                } else {
                    match parse_u64(rest) {
                        Some(v) => v,
                        None => {
                            println!("exit: invalid numeric code '{rest}'");
                            continue;
                        }
                    }
                };
                println!("[sh] exiting with code {code}");
                return code;
            }
            other if other.starts_with('/') => cmd_run(other),
            other => println!("sh: unknown command '{other}' (type 'help')"),
        }
    }
}
