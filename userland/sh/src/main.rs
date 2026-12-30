#![no_std]
#![no_main]

use libos::{
    FD_INHERIT, FD_STDOUT, O_CREATE, O_RDONLY, O_TRUNC, O_WRONLY, abi_version, clock_ticks, close,
    entry, getpid, list_dir, mkdir, open, pipe, poweroff, print, println, read, read_line, spawn,
    spawn_async, unlink, waitpid, write,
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
    println!("  <p1> | <p2>         Run two ELF binaries connected via IPC pipe");
    println!("  poweroff            Shut down machine (ACPI)");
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

fn resolve_exec_path(expr: &str) -> Option<&str> {
    let (cmd, rest) = split_first_word(expr);
    if cmd == "run" && !rest.is_empty() {
        Some(rest)
    } else if cmd.starts_with('/') {
        Some(cmd)
    } else {
        None
    }
}

fn cmd_pipeline(left_expr: &str, right_expr: &str) {
    let Some(left_path) = resolve_exec_path(left_expr) else {
        println!("pipe: left side must be an ELF path (e.g. /bin/hello | /bin/upper)");
        return;
    };
    let Some(right_path) = resolve_exec_path(right_expr) else {
        println!("pipe: right side must be an ELF path (e.g. /bin/hello | /bin/upper)");
        return;
    };

    let (read_fd, write_fd) = match pipe() {
        Ok(fds) => fds,
        Err(err) => {
            println!("pipe: failed to create pipe: {err:?}");
            return;
        }
    };

    let left_pid = match spawn_async(left_path, FD_INHERIT, write_fd) {
        Ok(pid) => pid,
        Err(err) => {
            let _ = close(read_fd);
            let _ = close(write_fd);
            println!("pipe: spawn {left_path}: {err:?}");
            return;
        }
    };
    let right_pid = match spawn_async(right_path, read_fd, FD_INHERIT) {
        Ok(pid) => pid,
        Err(err) => {
            let _ = close(read_fd);
            let _ = close(write_fd);
            let _ = waitpid(left_pid);
            println!("pipe: spawn {right_path}: {err:?}");
            return;
        }
    };

    // Parent closes both pipe ends so EOF propagates once `left_pid` exits.
    let _ = close(read_fd);
    let _ = close(write_fd);

    let left_code = waitpid(left_pid);
    let right_code = waitpid(right_pid);
    println!("[sh] pipeline finished: {left_path}={left_code:?}, {right_path}={right_code:?}");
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
        if let Some((left, right)) = line.split_once('|') {
            cmd_pipeline(left, right);
            continue;
        }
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
            "poweroff" => {
                println!("[sh] powering off...");
                poweroff();
            }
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
