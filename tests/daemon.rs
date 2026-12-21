use std::process::Command;

#[test]
fn persistent_sessions_workflows_and_failure_boundaries() {
    let output = Command::new("python3")
        .args([
            "scripts/verify_release.py",
            "--binary",
            env!("CARGO_BIN_EXE_weave"),
        ])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn public_api_workflows_and_slow_subscribers() {
    let output = Command::new("python3")
        .args([
            "scripts/verify_api.py",
            "--binary",
            env!("CARGO_BIN_EXE_weave"),
        ])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn layout_recovery() {
    assert!(
        Command::new("python3")
            .args(["scripts/verify_recovery.py", env!("CARGO_BIN_EXE_weave")])
            .status()
            .unwrap()
            .success()
    );
}

#[test]
fn status_attention_and_process_identity() {
    let output = Command::new("python3")
        .args([
            "scripts/verify_attention.py",
            "--binary",
            env!("CARGO_BIN_EXE_weave"),
        ])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn popup_geometry_input_images_lifetimes_and_focus() {
    let output = Command::new("python3")
        .args([
            "scripts/verify_popups.py",
            "--binary",
            env!("CARGO_BIN_EXE_weave"),
        ])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}
