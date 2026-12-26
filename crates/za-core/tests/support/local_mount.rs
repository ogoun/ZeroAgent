use super::{Path, local_mount_letter};

#[test]
fn mount_roots_only_and_drive_type_must_be_local() {
    use winsafe::co::DRIVE;
    for kind in [DRIVE::FIXED, DRIVE::REMOVABLE] {
        assert_eq!(local_mount_letter(Path::new(r"d:\"), |_| kind), Some(b'D'));
    }
    for kind in [
        DRIVE::REMOTE,
        DRIVE::UNKNOWN,
        DRIVE::NO_ROOT_DIR,
        DRIVE::CDROM,
        DRIVE::RAMDISK,
    ] {
        assert_eq!(local_mount_letter(Path::new(r"D:\"), |_| kind), None);
    }
    for path in [
        r"D:\mount\",
        r"D:",
        r"\\server\share\",
        r"\\?\Volume{example}\",
        r"1:\",
    ] {
        assert_eq!(
            local_mount_letter(Path::new(path), |_| panic!("unexpected drive query")),
            None
        );
    }
}
