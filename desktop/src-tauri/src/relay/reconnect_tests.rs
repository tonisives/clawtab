use super::{reject_busy_request, RelayHandle};
use clawtab_protocol::DesktopMessage;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

fn connection() -> (RelayHandle, mpsc::Receiver<String>) {
    let (tx, rx) = mpsc::channel(1);
    let shutdown = CancellationToken::new();
    let cancel = shutdown.child_token();
    (RelayHandle::new(tx, cancel, shutdown), rx)
}

fn activity(working: bool, at: u64) -> Vec<crate::ipc::AgentActivity> {
    vec![crate::ipc::AgentActivity {
        pane_id: "%58".to_string(),
        last_action_at_ms: Some(at),
        last_input_at_ms: None,
        working,
        asking: false,
        background: false,
        alert: None,
    }]
}

fn send_frame(handle: &RelayHandle) {
    handle.send_message(&DesktopMessage::PtyOutput {
        pane_id: "%58".to_string(),
        data: "ZnJhbWU=".to_string(),
    });
}

#[test]
fn stalled_output_retires_the_socket_without_stopping_reconnects() {
    let (handle, _rx) = connection();
    send_frame(&handle);
    assert!(!handle.cancel.is_cancelled());
    send_frame(&handle);
    assert!(handle.cancel.is_cancelled());
    assert!(!handle.shutdown.is_cancelled());
}

#[test]
fn closed_output_queue_also_allows_reconnection() {
    let (handle, rx) = connection();
    drop(rx);
    send_frame(&handle);
    assert!(handle.cancel.is_cancelled());
    assert!(!handle.shutdown.is_cancelled());
}

#[test]
fn backpressure_from_busy_response_does_not_sign_out_the_host() {
    let (handle, _rx) = connection();
    send_frame(&handle);
    reject_busy_request(r#"{"id":"retry"}"#, &handle.tx, &handle.cancel);
    assert!(handle.cancel.is_cancelled());
    assert!(!handle.shutdown.is_cancelled());
}

#[test]
fn explicit_disconnect_stops_both_the_socket_and_reconnect_loop() {
    let (handle, _rx) = connection();
    handle.disconnect();
    assert!(handle.cancel.is_cancelled());
    assert!(handle.shutdown.is_cancelled());
}

#[test]
fn activity_is_sent_once_until_it_changes_or_the_connection_is_new() {
    let (handle, mut rx) = connection();
    handle.send_activity(&activity(true, 1));
    assert!(rx.try_recv().is_ok());
    handle.send_activity(&activity(true, 2));
    assert!(rx.try_recv().is_err());
    handle.send_activity(&activity(false, 3));
    assert!(rx.try_recv().is_ok());

    let (reconnected, mut rx) = connection();
    reconnected.send_activity(&activity(false, 3));
    assert!(rx.try_recv().is_ok());
}

fn agents(tokens: u64) -> Vec<clawtab_protocol::DetectedProcess> {
    [("%1", 1), ("%2", tokens)]
        .map(|(pane, tokens)| {
            serde_json::from_value(serde_json::json!({
                "pane_id": pane, "cwd": "/", "version": "", "provider": "claude",
                "can_fork_session": true, "can_send_skills": true, "can_inject_secrets": true,
                "tmux_session": "s", "window_name": "w", "log_lines": "", "token_count": tokens,
            }))
            .unwrap()
        })
        .to_vec()
}

fn next(rx: &mut mpsc::Receiver<String>) -> serde_json::Value {
    rx.try_recv()
        .map(|text| serde_json::from_str(&text).unwrap())
        .unwrap_or_default()
}

#[test]
fn only_changed_agents_are_sent_once_the_relay_accepts_them() {
    let (handle, mut rx) = connection();
    let first = handle.send_processes(agents(1));
    assert_eq!(next(&mut rx)["type"], "detected_processes");
    handle.send_processes(agents(1));
    assert!(next(&mut rx).is_null());

    // A relay without support keeps getting the full list.
    let second = handle.send_processes(agents(2));
    assert_eq!(next(&mut rx)["type"], "detected_processes");
    assert_ne!(first, second);

    handle.accept_updates(true, false);
    let third = handle.send_processes(agents(3));
    let update = next(&mut rx);
    assert_eq!(update["type"], "detected_processes_changed");
    assert_eq!(update["base"], second);
    assert_eq!(update["hash"], third);
    assert_eq!(
        update["processes"],
        serde_json::json!([{"pane_id": "%2", "token_count": 3}])
    );

    handle.resend_processes();
    let full = next(&mut rx);
    assert_eq!(full["type"], "detected_processes");
    assert_eq!(full["hash"], third);
    assert_eq!(full["processes"].as_array().unwrap().len(), 2);
}

#[test]
fn only_changed_messages_are_sent_once_the_relay_accepts_them() {
    let message = |id: &str, status: &str| serde_json::json!({"id": id, "status": status});
    let (handle, mut rx) = connection();
    let first = vec![message("a", "pending"), message("b", "pending")];
    handle.send_messages(first.clone());
    let sent = next(&mut rx);
    assert_eq!(sent["type"], "messages_changed");
    handle.send_messages(first.clone());
    assert!(next(&mut rx).is_null());

    // A relay without support keeps getting the full list.
    let second = vec![message("a", "delivering"), message("b", "pending")];
    handle.send_messages(second);
    let sent = next(&mut rx);
    assert_eq!(sent["type"], "messages_changed");

    handle.accept_updates(false, true);
    handle.send_messages(first.clone());
    let update = next(&mut rx);
    assert_eq!(update["type"], "messages_updated");
    assert_eq!(update["base"], sent["hash"]);
    assert_eq!(update["ids"], serde_json::json!(["a", "b"]));
    assert_eq!(update["records"], serde_json::json!([first[0]]));

    handle.resend_messages();
    let full = next(&mut rx);
    assert_eq!(full["type"], "messages_changed");
    assert_eq!(full["hash"], update["hash"]);
    assert_eq!(full["records"], serde_json::json!(first));
}

fn question(id: &str, text: &str) -> clawtab_protocol::ClaudeQuestion {
    serde_json::from_value(serde_json::json!({
        "pane_id": "%1", "cwd": "/", "tmux_session": "s", "window_name": "w",
        "question_id": id, "context_lines": text, "options": [{"number": "1", "label": "Yes"}],
    }))
    .unwrap()
}

fn wait(handle: &RelayHandle, time: std::time::Duration) {
    if let Some((_, at)) = handle.last_questions.lock().as_mut() {
        *at -= time;
    }
}

#[test]
fn open_questions_are_sent_once_until_they_change() {
    let (handle, mut rx) = connection();
    // A new connection clears questions the relay kept from the last one.
    handle.send_questions(vec![], vec![]);
    assert_eq!(next(&mut rx)["questions"], serde_json::json!([]));

    handle.send_questions(vec![question("a", "blocks in 9:59")], vec![]);
    assert_eq!(next(&mut rx)["questions"][0]["question_id"], "a");
    wait(&handle, super::QUESTION_TEXT_INTERVAL);
    handle.send_questions(vec![question("a", "blocks in 9:59")], vec![]);
    assert!(next(&mut rx).is_null());
    let blinking = question("a", "\u{1b}[2mblocks\u{1b}[0m  in 9:59");
    handle.send_questions(vec![blinking], vec![]);
    assert!(next(&mut rx).is_null());

    handle.send_questions(vec![question("b", "blocks in 9:59")], vec![]);
    assert_eq!(next(&mut rx)["questions"][0]["question_id"], "b");
    handle.send_questions(vec![], vec![]);
    assert_eq!(next(&mut rx)["questions"], serde_json::json!([]));
}

#[test]
fn a_question_countdown_is_sent_at_intervals() {
    let (handle, mut rx) = connection();
    handle.send_questions(vec![question("a", "blocks in 9:59")], vec![]);
    next(&mut rx);
    handle.send_questions(vec![question("a", "blocks in 9:57")], vec![]);
    assert!(next(&mut rx).is_null());
    wait(&handle, super::QUESTION_TEXT_INTERVAL);
    handle.send_questions(vec![question("a", "blocks in 9:29")], vec![]);
    assert_eq!(
        next(&mut rx)["questions"][0]["context_lines"],
        "blocks in 9:29"
    );
}

#[test]
fn questions_are_sent_again_after_an_answer_and_for_waiting_pushes() {
    let (handle, mut rx) = connection();
    let open = || vec![question("a", "text")];
    handle.send_questions(open(), vec![]);
    next(&mut rx);
    handle.question_answered();
    handle.send_questions(open(), vec![]);
    assert_eq!(next(&mut rx)["type"], "claude_questions");

    handle.send_questions(open(), open());
    assert!(next(&mut rx).is_null());
    wait(&handle, super::QUESTION_PUSH_INTERVAL);
    handle.send_questions(open(), open());
    assert_eq!(next(&mut rx)["apns_questions"][0]["question_id"], "a");
}
