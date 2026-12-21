//! Use the same binary as zigcc.exe and zigar.exe in the optional Windows-to-Linux test build.
use std::env;
use std::process::{self, Command};

fn main() {
    let mut zig = Command::new(env::var_os("ZA_ZIG").expect("ZA_ZIG must point to zig.exe"));
    let exe = env::current_exe().unwrap();
    if exe.file_stem().unwrap() == "zigar" {
        zig.arg("ar");
    } else {
        zig.args(["cc", "-target", "x86_64-linux-musl"]);
    }
    // cc-rs detects clang and emits the Rust spelling, which Zig rejects.
    let args = env::args_os()
        .skip(1)
        .filter(|a| a != "--target=x86_64-unknown-linux-musl");
    let status = zig.args(args).status().expect("failed to start Zig");
    process::exit(status.code().unwrap_or(1));
}
