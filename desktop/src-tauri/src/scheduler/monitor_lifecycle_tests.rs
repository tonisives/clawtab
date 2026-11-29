use super::*;

#[test]
fn monitor_waits_through_startup_idle_and_query_failure() {
    for sample in [
        Ok(tmux::PaneProcessState::Running),
        Err("temporary inventory failure".into()),
        Ok(tmux::PaneProcessState::Running),
    ] {
        assert_eq!(pane_completion(sample), None);
    }
    assert_eq!(
        pane_completion(Ok(tmux::PaneProcessState::Exited(Some(7)))),
        Some(PaneCompletion::Exited(Some(7)))
    );
    assert_eq!(
        pane_completion(Ok(tmux::PaneProcessState::Exited(None))),
        Some(PaneCompletion::Exited(None))
    );
}

#[test]
fn manually_closed_pane_is_distinct_from_process_exit() {
    assert_eq!(
        pane_completion(Ok(tmux::PaneProcessState::Missing)),
        Some(PaneCompletion::Closed)
    );
}

struct OwnedPane(String);

#[test]
fn guarded_success_requires_real_zero_exit_and_valid_result() {
    assert!(trigger_succeeded(true, Some(0), "valid"));
    for code in [None, Some(7), Some(137)] {
        assert!(!trigger_succeeded(true, code, "valid"));
    }
    for status in ["missing", "not_requested", "invalid_json", "unreadable"] {
        assert!(!trigger_succeeded(true, Some(0), status));
    }
    assert!(trigger_succeeded(false, Some(0), "not_requested"));
}

impl Drop for OwnedPane {
    fn drop(&mut self) {
        let _ = tmux::kill_pane(&self.0);
    }
}

/// Opt-in: creates and removes one test shell alongside an explicitly selected pane.
/// No daemon, agent, emulator, credentials, production history or policy state is used.
#[tokio::test]
#[ignore = "requires CLAWTAB_LIFECYCLE_TEST_PARENT_PANE and tmux event support"]
async fn real_job_events_survive_shell_startup_and_preserve_failed_exit() {
    let policy = clawtab_protocol::JobPolicy::CrmSocialResearch;
    let manager = crate::resource_policy::ResourcePolicyManager::for_tests(Default::default());
    let mut lease = manager.try_acquire(policy).expect("in-memory test lease");
    lease.commit();
    let parent = std::env::var("CLAWTAB_LIFECYCLE_TEST_PARENT_PANE").expect("explicit parent pane");
    assert_eq!(
        tmux::pane_process_state(&parent),
        Ok(tmux::PaneProcessState::Running)
    );
    let output = std::process::Command::new("tmux")
        .args([
            "split-window",
            "-d",
            "-t",
            &parent,
            "-P",
            "-F",
            "#{pane_id}",
            "/bin/sh",
        ])
        .output()
        .expect("create test shell");
    assert!(output.status.success());
    let pane = OwnedPane(
        String::from_utf8(output.stdout)
            .expect("pane ID")
            .trim()
            .to_string(),
    );
    assert!(pane.0.starts_with('%') && pane.0 != parent);
    tmux::retain_exited_pane(&pane.0).expect("retain exact test pane");
    let exit_pane = pane.0.clone();
    let mut exit = tokio::spawn(async move { crate::tmux::wait_for_pane_exit(&exit_pane).await });
    assert!(
        tokio::time::timeout(Duration::from_millis(250), &mut exit)
            .await
            .is_err(),
        "startup shell is still alive"
    );
    let rejected = manager
        .try_acquire(policy)
        .err()
        .expect("second claim rejected during startup");
    assert!(rejected.message.contains("already running"));
    let output_pane = pane.0.clone();
    let mut capture = tokio::spawn(async move {
        crate::tmux::capture_pane_on_activity(&output_pane, CAPTURE_LINES, 1).await
    });
    assert!(
        tokio::time::timeout(Duration::from_millis(250), &mut capture)
            .await
            .is_err(),
        "idle pane should not be captured"
    );
    tmux::send_keys_to_pane(
        "",
        &pane.0,
        "printf 'first\\n'; /bin/sleep 0.1; printf 'second\\n'",
    )
    .expect("write burst to test pane");
    let captured = tokio::time::timeout(Duration::from_secs(4), capture)
        .await
        .expect("output event observed")
        .expect("capture task")
        .expect("pane captured");
    assert!(captured.contains("\nfirst\nsecond\n"), "{captured}");

    tmux::send_keys_to_pane("", &pane.0, "exit 7").expect("exit test pane");
    tokio::time::timeout(Duration::from_secs(4), exit)
        .await
        .expect("true process exit observed")
        .expect("exit task")
        .expect("pane exit event");
    assert_eq!(
        pane_completion(tmux::pane_process_state(&pane.0)),
        Some(PaneCompletion::Exited(Some(7)))
    );
    assert_eq!(
        tmux::pane_process_state(&pane.0),
        Ok(tmux::PaneProcessState::Exited(Some(7)))
    );
    assert!(
        tmux::capture_pane_full(&pane.0).is_ok(),
        "output survives exit"
    );
    assert!(manager
        .try_acquire(policy)
        .err()
        .expect("lease held through collection")
        .message
        .contains("already running"));
    drop(lease);
    assert!(manager
        .try_acquire(policy)
        .err()
        .expect("cooldown after completion")
        .message
        .contains("cooling down"));
}
