use super::*;

// Public release fixture. No signing material is needed for tests.
fn signed_linux() -> Header {
    Header {
        manifest: r#"{"files":{"bfg":{"bytes":74810760,"sha256":"04c3da9e1ba9d7806917a12bf9ad5a8e7c3e2f2f7f8f5160374aaa219bea701a"},"zero-agent-relay":{"bytes":5447120,"sha256":"25c830f16e171c077171dbe5704fd21e1608b080a13d5726cd45349185f19937"}},"format":"zeroagent-release-v1","platform":"linux-x86_64","version":"0.0.1"}
"#.into(),
        signature: "-----BEGIN SSH SIGNATURE-----
U1NIU0lHAAAAAQAAADMAAAALc3NoLWVkMjU1MTkAAAAgH9caH3mE3V7gRly1ekcRwuiipZ
oaH4Y+Z7U/WjrQCdkAAAARemVyb2FnZW50LXJlbGVhc2UAAAAAAAAABnNoYTUxMgAAAFMA
AAALc3NoLWVkMjU1MTkAAABAMNXl2HOJ0B8RH2WRwies0zDdA352JszF8X71mdWg8qX+2d
9USf7rYDMefMXnKSc1CxyirCTVmRlammVWn83EBA==
-----END SSH SIGNATURE-----
".into(),
    }
}

#[test]
fn signed_header_binds_platform_version_and_exact_bytes() {
    let v = [0, 0, 1];
    let mut h = signed_linux();
    assert_eq!(h.check(Target::Linux, v).unwrap().bytes, 74810760);
    assert!(h.check(Target::Windows, v).is_err());
    assert!(h.check(Target::Linux, [0, 0, 2]).is_err());
    h.manifest.push(' ');
    assert!(h.check(Target::Linux, v).is_err());
    let mut h = signed_linux();
    h.signature.clear();
    assert!(h.check(Target::Linux, v).is_err());
}

#[test]
fn feed_requires_a_newer_release_and_pinned_header_before_payload() {
    let v = [999, 0, 1];
    let h = signed_linux();
    let mut input = b"BFG1".to_vec();
    for field in [h.manifest, h.signature] {
        input.extend_from_slice(&u16::try_from(field.len()).unwrap().to_be_bytes());
        input.extend_from_slice(field.as_bytes());
    }
    assert!(Distribution::from_reader(input.as_slice(), current()).is_err());
    assert!(Distribution::from_reader(input.as_slice(), v).is_err());
    assert!(Distribution::from_reader(&b"BFG1\xff\xff"[..], v).is_err());
}

#[test]
fn reject_tamper_and_size_mismatch() {
    let info = || File {
        bytes: 3,
        sha256: format!("{:x}", Sha256::digest(b"abc")),
    };
    assert!(Verified::new(info(), b"abc".to_vec(), current()).is_ok());
    for bytes in ["a", "abcd", "abx"] {
        assert!(Verified::new(info(), bytes.as_bytes().to_vec(), current()).is_err());
    }
}

#[test]
#[ignore = "requires both signed release directories in ZA_TEST_OPERATOR_RELEASE/operator-updates"]
fn packaged_releases() {
    let home = std::env::var_os("ZA_TEST_OPERATOR_RELEASE").unwrap();
    for target in [Target::Windows, Target::Linux] {
        let path = Path::new(&home)
            .join("operator-updates")
            .join(target.platform());
        let (_, v) = package(&path, target).unwrap();
        assert!(v.matches(&path.join(target.name())));
        assert!(!v.matches(&path.join("release.json")));
    }
}

#[test]
#[ignore = "requires a paired signed bundle in ZA_TEST_PAIRED_RELEASE"]
fn standalone_and_portable_controllers_serve_both_platforms() {
    let bundle = std::path::PathBuf::from(std::env::var_os("ZA_TEST_PAIRED_RELEASE").unwrap());
    let install = bundle.parent().unwrap().parent().unwrap();
    assert_eq!(
        bundle,
        install.join("versions").join(env!("CARGO_PKG_VERSION"))
    );
    let local = Target::local().unwrap();
    for target in [Target::Windows, Target::Linux] {
        for dir in [&bundle, install] {
            let (_, verified) = find_at(
                &install.join("old-profile"),
                &dir.join(local.name()),
                target,
            )
            .unwrap();
            let path = if target == local {
                bundle.join(local.name())
            } else {
                bundle
                    .join("operator-updates")
                    .join(target.platform())
                    .join(target.name())
            };
            assert!(verified.matches(&path));
        }
    }
}
