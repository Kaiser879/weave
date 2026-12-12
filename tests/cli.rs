use std::process::Command;

#[test]
fn help_names_the_available_slice() {
    let output = Command::new(env!("CARGO_BIN_EXE_weave"))
        .arg("--help")
        .output()
        .unwrap();
    assert!(output.status.success());
    assert!(String::from_utf8_lossy(&output.stdout).contains("backend-probe"));
}

#[test]
fn unknown_command_fails() {
    let output = Command::new(env!("CARGO_BIN_EXE_weave"))
        .arg("not-a-command")
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("unknown arguments"));
}

#[test]
fn native_backend_passes_real_pty_checks() {
    let output = Command::new(env!("CARGO_BIN_EXE_weave"))
        .arg("backend-probe")
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "stdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(String::from_utf8_lossy(&output.stdout).contains("children exit and are reaped"));
}

#[test]
#[ignore = "requires Neovim installed on PATH"]
fn native_backend_preserves_a_real_editor_buffer() {
    let output = Command::new(env!("CARGO_BIN_EXE_weave"))
        .args(["backend-probe", "--editor"])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "stdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        String::from_utf8_lossy(&output.stdout)
            .contains("Neovim alternate screen, buffer, resize, and exit")
    );
}

#[test]
fn prototype_snapshot_has_exact_dimensions_and_ascii_fallback() {
    let output = Command::new(env!("CARGO_BIN_EXE_weave"))
        .args(["prototype", "--snapshot", "80x24", "--ascii"])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let text = String::from_utf8(output.stdout).unwrap();
    assert!(text.is_ascii());
    assert_eq!(text.lines().count(), 24);
    assert!(text.lines().all(|line| line.len() == 80));
    assert!(text.contains("FIXTURE"));
}

#[test]
fn prototype_script_exercises_mixed_presentations_and_nested_restore() {
    let output = Command::new(env!("CARGO_BIN_EXE_weave"))
        .args([
            "prototype",
            "--snapshot",
            "100x25",
            "--minimal",
            "--geometry",
            "--script",
            "next,present,workspace-zoom,zoom,restore,restore",
        ])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let text = String::from_utf8(output.stdout).unwrap();
    assert_eq!(text.lines().count(), 4);
    assert!(
        text.lines()
            .any(|line| line.contains("\tops\t") && line.split('\t').nth(5) == Some("49"))
    );
}

#[test]
fn prototype_rejects_invalid_external_options() {
    for args in [
        vec!["--snapshot", "0x24"],
        vec!["--snapshot", "1001x24"],
        vec!["--snapshot", "bad"],
        vec!["--fps", "0"],
        vec!["--theme", "invalid"],
        vec!["--snapshot", "80x24", "--script", "invalid"],
    ] {
        let output = Command::new(env!("CARGO_BIN_EXE_weave"))
            .arg("prototype")
            .args(args)
            .output()
            .unwrap();
        assert!(!output.status.success());
    }
}
