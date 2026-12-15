// SPDX-License-Identifier: GPL-3.0-or-later
#![forbid(unsafe_code)]

use std::process::Command;

fn bin_path() -> &'static str {
    env!("CARGO_BIN_EXE_dpkg-scanpackages")
}

#[test]
fn help_prints_usage_and_exits_zero_aaa() {
    // Arrange
    let mut cmd = Command::new(bin_path());
    cmd.arg("--help");

    // Act
    let out = cmd.output().expect("spawn dpkg-scanpackages");

    // Assert
    assert!(out.status.success());
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("Usage: dpkg-scanpackages"));
    assert!(stdout.contains("--multiversion"));
}

#[test]
fn version_prints_debian_version_aaa() {
    // Arrange
    let mut cmd = Command::new(bin_path());
    cmd.arg("--version");

    // Act
    let out = cmd.output().expect("spawn dpkg-scanpackages");

    // Assert
    assert!(out.status.success());
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        "Debian dpkg-scanpackages version 1.22.6.\n"
    );
}

#[test]
fn unknown_option_exits_two_aaa() {
    // Arrange
    let mut cmd = Command::new(bin_path());
    cmd.arg("--no-such-flag");

    // Act
    let out = cmd.output().expect("spawn dpkg-scanpackages");

    // Assert
    assert_eq!(out.status.code(), Some(2));
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("error: Unknown option: no-such-flag"));
    assert!(stderr.contains("Use --help for program usage information."));
}

#[test]
fn wrong_arity_exits_two_aaa() {
    // Arrange — no arguments at all
    let mut cmd = Command::new(bin_path());

    // Act
    let out = cmd.output().expect("spawn dpkg-scanpackages");

    // Assert
    assert_eq!(out.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&out.stderr).contains("one to three arguments expected"));
}

#[test]
fn missing_binary_path_errors_aaa() {
    // Arrange
    let missing = std::env::temp_dir().join(format!("scanpkg-missing-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&missing);
    let mut cmd = Command::new(bin_path());
    cmd.arg(&missing);

    // Act
    let out = cmd.output().expect("spawn dpkg-scanpackages");

    // Assert — perl error()/die exits with $! (ENOTTY=25 on non-tty)
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("binary path"));
    assert!(stderr.contains("not found"));
    assert_ne!(out.status.code(), Some(0));
}

#[test]
fn missing_override_file_errors_aaa() {
    // Arrange
    let d = tempfile::tempdir().unwrap();
    let missing_ov = d.path().join("no-override");
    let mut cmd = Command::new(bin_path());
    cmd.args([d.path().to_str().unwrap(), missing_ov.to_str().unwrap()]);

    // Act
    let out = cmd.output().expect("spawn dpkg-scanpackages");

    // Assert
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("override file"));
    assert!(stderr.contains("not found"));
    assert_ne!(out.status.code(), Some(0));
}

#[test]
fn unsupported_checksum_exits_two_aaa() {
    // Arrange
    let d = tempfile::tempdir().unwrap();
    let mut cmd = Command::new(bin_path());
    cmd.args(["--hash", "md4", d.path().to_str().unwrap()]);

    // Act
    let out = cmd.output().expect("spawn dpkg-scanpackages");

    // Assert
    assert_eq!(out.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&out.stderr).contains("unsupported checksum 'md4'"));
}

#[test]
fn empty_directory_writes_zero_entries_aaa() {
    // Arrange
    let d = tempfile::tempdir().unwrap();
    let mut cmd = Command::new(bin_path());
    cmd.arg(d.path());

    // Act
    let out = cmd.output().expect("spawn dpkg-scanpackages");

    // Assert
    assert!(out.status.success());
    assert!(out.stdout.is_empty());
    assert!(String::from_utf8_lossy(&out.stderr).contains("Wrote 0 entries"));
}
