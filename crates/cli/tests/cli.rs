use std::process::Command;
const BINS: [&str; 2] = [env!("CARGO_BIN_EXE_noca"), env!("CARGO_BIN_EXE_noca-rs")];
#[test]
fn native_version() {
    for bin in BINS {
        let out = Command::new(bin)
            .env_remove("NOCA_RS_UPSTREAM")
            .arg("version")
            .output()
            .unwrap();
        assert!(out.status.success());
        assert_eq!(out.stdout, b"noca dev (commit: none, built: unknown)\n");
        assert!(out.stderr.is_empty());
    }
}
#[test]
fn no_silent_success() {
    for bin in BINS {
        for backend in [bin, "relative"] {
            let out = Command::new(bin)
                .env("NOCA_RS_UPSTREAM", backend)
                .arg("status")
                .output()
                .unwrap();
            assert!(!out.status.success());
            assert!(!out.stderr.is_empty());
        }
    }
}
