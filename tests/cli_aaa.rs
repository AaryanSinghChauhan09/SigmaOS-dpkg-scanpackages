// SPDX-License-Identifier: GPL-3.0-or-later
#![forbid(unsafe_code)]

use std::fs;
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
    assert!(String::from_utf8_lossy(&out.stderr).contains("usage: dpkg-scanpackages"));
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
    assert!(String::from_utf8_lossy(&out.stderr).contains("unknown option"));
}

#[test]
fn missing_directory_exits_one_aaa() {
    // Arrange
    let missing = std::env::temp_dir().join(format!("scanpkg-missing-{}", std::process::id()));
    let _ = fs::remove_dir_all(&missing);
    let mut cmd = Command::new(bin_path());
    cmd.arg(missing);

    // Act
    let out = cmd.output().expect("spawn dpkg-scanpackages");

    // Assert
    assert_eq!(out.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&out.stderr).contains("not a directory"));
}

#[test]
fn missing_override_file_exits_one_aaa() {
    // Arrange
    let d = tempfile::tempdir().unwrap();
    let missing_ov = d.path().join("no-override");
    let mut cmd = Command::new(bin_path());
    cmd.args([d.path(), &missing_ov]);

    // Act
    let out = cmd.output().expect("spawn dpkg-scanpackages");

    // Assert
    assert_eq!(out.status.code(), Some(1));
}
