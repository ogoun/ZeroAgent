//! An optional companion built from the same source. Only the build operator
//! chooses this file, never the UI, workspace, SSH server or runtime environment.
use std::{
    env, fs,
    io::{Read, Write},
    path::PathBuf,
};
fn main() {
    println!("cargo:rerun-if-env-changed=ZA_OPERATOR_LINUX_X86_64");
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap()).join("linux-x86_64.gz");
    let Some(path) = env::var_os("ZA_OPERATOR_LINUX_X86_64") else {
        fs::write(out, []).unwrap();
        return;
    };
    let path = PathBuf::from(path);
    assert!(path.is_absolute());
    println!("cargo:rerun-if-changed={}", path.display());
    let mut source = fs::File::open(path).unwrap();
    let mut header = [0; 20];
    source.read_exact(&mut header).unwrap();
    assert_eq!(&header[..6], b"\x7fELF\x02\x01", "expected 64-bit ELF");
    assert_eq!(&header[18..], &[62, 0], "expected x86_64");
    assert!(source.metadata().unwrap().len() <= 512 * 1024 * 1024);
    let mut gz =
        flate2::write::GzEncoder::new(fs::File::create(out).unwrap(), flate2::Compression::fast());
    gz.write_all(&header).unwrap();
    std::io::copy(&mut source, &mut gz).unwrap();
    gz.finish().unwrap();
}
