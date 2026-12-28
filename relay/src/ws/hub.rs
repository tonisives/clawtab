use std::collections::{HashMap, HashSet};

use serde::Serialize;
use tokio::sync::mpsc;
use uuid::Uuid;

use clawtab_protocol::{
    AgentActivity, ClaudeQuestion, ClientMessage, DesktopMessage, DetectedProcess, ServerMessage,
};

pub struct DesktopConnection {
    pub connection_id: Uuid,
    pub device_id: Uuid,
    pub device_name: String,
    pub tx: mpsc::Sender<String>,
}

pub struct MobileConnection {
    pub connection_id: Uuid,
    pub tx: mpsc::Sender<String>,
}

/// Central in-memory router for all live WebSocket connections.
///
/// One Hub instance per process, shared behind a `RwLock`. Read paths
/// (every forwarded message) take the read lock; only connect/disconnect
/// take the write lock.
pub struct Hub {
    desktops: HashMap<Uuid, Vec<DesktopConnection>>,
    mobiles: HashMap<Uuid, Vec<MobileConnection>>,
    /// Mobile connection IDs currently consuming each desktop PTY stream.
    pty_subscribers: HashMap<(Uuid, String), HashSet<Uuid>>,
    /// Final PTY unsubscriptions that could not be delivered because the
    /// desktop was offline. Replayed when that desktop reconnects.
    pending_pty_releases: HashMap<Uuid, HashSet<String>>,
    /// Cached questions per user, replayed to newly connecting mobiles
    /// and to guests of shared workspaces.
    last_questions: HashMap<Uuid, Vec<ClaudeQuestion>>,
    /// Pane IDs with auto-yes enabled per user (suppresses question
    /// notifications and asking indicators).
    auto_yes_panes: HashMap<Uuid, HashSet<String>>,
    /// Raw JSON of the last AutoYesPanes message, replayed verbatim to mobiles.
    last_auto_yes_panes: HashMap<Uuid, String>,
    /// Last daemon/Desktop process snapshot per user, replayed to mobiles.
    last_detected_processes: HashMap<Uuid, Vec<DetectedProcess>>,
    /// Last authoritative per-pane agent activity snapshot per user.
    last_agent_activity: HashMap<Uuid, Vec<AgentActivity>>,
    /// Last authoritative shared pin order per workspace owner.
    last_pinned_items: HashMap<Uuid, Vec<String>>,
}

impl Hub {
    pub fn new() -> Self {
        Self {
            desktops: HashMap::new(),
            mobiles: HashMap::new(),
            pty_subscribers: HashMap::new(),
            pending_pty_releases: HashMap::new(),
            last_questions: HashMap::new(),
            auto_yes_panes: HashMap::new(),
            last_auto_yes_panes: HashMap::new(),
            last_detected_processes: HashMap::new(),
            last_agent_activity: HashMap::new(),
            last_pinned_items: HashMap::new(),
        }
    }

    pub fn add_desktop(&mut self, user_id: Uuid, conn: DesktopConnection) {
        let device_id = conn.device_id;
        let device_name = conn.device_name.clone();

        if let Some(pane_ids) = self.pending_pty_releases.remove(&user_id) {
            let mut undelivered = HashSet::new();
            for pane_id in pane_ids {
                let msg = ClientMessage::UnsubscribePty {
                    pane_id: pane_id.clone(),
                };
                let delivered = serde_json::to_string(&msg)
                    .ok()
                    .is_some_and(|json| conn.tx.try_send(json).is_ok());
                if !delivered {
                    undelivered.insert(pane_id);
                }
            }
            if !undelivered.is_empty() {
                self.pending_pty_releases.insert(user_id, undelivered);
            }
        }

        let conns = self.desktops.entry(user_id).or_default();
        conns.retain(|existing| existing.device_id != device_id);
        conns.push(conn);

        self.broadcast_to_mobiles(
            user_id,
            &ServerMessage::DesktopStatus {
                device_id: device_id.to_string(),
                device_name,
                online: true,
            },
        );
    }

    pub fn remove_desktop(&mut self, user_id: Uuid, connection_id: Uuid) -> bool {
        let Some(conns) = self.desktops.get_mut(&user_id) else {
            return false;
        };

        let Some(idx) = conns.iter().position(|c| c.connection_id == connection_id) else {
            return false;
        };

        let removed = conns.swap_remove(idx);
        let device_id = removed.device_id;
        let no_desktops = conns.is_empty();

        if no_desktops {
            self.desktops.remove(&user_id);
            self.last_questions.remove(&user_id);
            self.last_detected_processes.remove(&user_id);
            self.last_agent_activity.remove(&user_id);
            self.broadcast_to_mobiles(
                user_id,
                &DesktopMessage::ClaudeQuestions {
                    questions: vec![],
                    apns_questions: None,
                },
            );
            self.broadcast_to_mobiles(
                user_id,
                &DesktopMessage::DetectedProcesses {
                    id: "desktop_offline".to_string(),
                    processes: vec![],
                    hash: None,
                },
            );
            self.broadcast_to_mobiles(user_id, &DesktopMessage::AgentActivity { activity: vec![] });
        }

        self.broadcast_to_mobiles(
            user_id,
            &ServerMessage::DesktopStatus {
                device_id: device_id.to_string(),
                device_name: removed.device_name,
                online: false,
            },
        );
        true
    }

    pub fn add_mobile(&mut self, user_id: Uuid, conn: MobileConnection) {
        if let Some(desktops) = self.desktops.get(&user_id) {
            for desktop in desktops {
                send_serialized(
                    &conn.tx,
                    &ServerMessage::DesktopStatus {
                        device_id: desktop.device_id.to_string(),
                        device_name: desktop.device_name.clone(),
                        online: true,
                    },
                );
            }
        }

        if let Some(questions) = self.last_questions.get(&user_id) {
            send_serialized(
                &conn.tx,
                &DesktopMessage::ClaudeQuestions {
                    questions: questions.clone(),
                    apns_questions: None,
                },
            );
        }

        if let Some(json) = self.last_auto_yes_panes.get(&user_id) {
            let _ = conn.tx.try_send(json.clone());
        }

        if let Some(processes) = self.last_detected_processes.get(&user_id) {
            send_serialized(
                &conn.tx,
                &DesktopMessage::DetectedProcesses {
                    id: "cached_processes".to_string(),
                    processes: processes.clone(),
                    hash: None,
                },
            );
        }

        if let Some(activity) = self.last_agent_activity.get(&user_id) {
            send_serialized(
                &conn.tx,
                &DesktopMessage::AgentActivity {
                    activity: activity.clone(),
                },
            );
        }

        if let Some(items) = self.last_pinned_items.get(&user_id) {
            send_serialized(
                &conn.tx,
                &DesktopMessage::PinnedItems {
                    items: items.clone(),
                },
            );
        }

        self.mobiles.entry(user_id).or_default().push(conn);
    }

    pub fn remove_mobile(&mut self, user_id: Uuid, connection_id: Uuid) {
        let Some(conns) = self.mobiles.get_mut(&user_id) else {
            return;
        };
        conns.retain(|c| c.connection_id != connection_id);
        if conns.is_empty() {
            self.mobiles.remove(&user_id);
        }
    }

    pub fn add_pty_subscription(
        &mut self,
        desktop_user_id: Uuid,
        pane_id: &str,
        connection_id: Uuid,
    ) {
        if let Some(pane_ids) = self.pending_pty_releases.get_mut(&desktop_user_id) {
            pane_ids.remove(pane_id);
            if pane_ids.is_empty() {
                self.pending_pty_releases.remove(&desktop_user_id);
            }
        }
        self.pty_subscribers
            .entry((desktop_user_id, pane_id.to_string()))
            .or_default()
            .insert(connection_id);
    }

    /// Returns true only when the removed connection was the final consumer.
    pub fn remove_pty_subscription(
        &mut self,
        desktop_user_id: Uuid,
        pane_id: &str,
        connection_id: Uuid,
    ) -> bool {
        let key = (desktop_user_id, pane_id.to_string());
        let Some(subscribers) = self.pty_subscribers.get_mut(&key) else {
            return false;
        };
        if !subscribers.remove(&connection_id) || !subscribers.is_empty() {
            return false;
        }
        self.pty_subscribers.remove(&key);
        true
    }

    /// Release one mobile subscription and notify the desktop once its final
    /// consumer is gone. If no desktop can receive the notification now,
    /// retain it for the next desktop connection.
    pub fn release_pty_subscription(
        &mut self,
        desktop_user_id: Uuid,
        pane_id: &str,
        connection_id: Uuid,
    ) -> bool {
        if !self.remove_pty_subscription(desktop_user_id, pane_id, connection_id) {
            return false;
        }

        let msg = ClientMessage::UnsubscribePty {
            pane_id: pane_id.to_string(),
        };
        if !self.forward_to_desktop(desktop_user_id, &msg) {
            self.pending_pty_releases
                .entry(desktop_user_id)
                .or_default()
                .insert(pane_id.to_string());
        }
        true
    }

    /// Forward a client (mobile) message to the user's desktop app(s).
    /// Returns true if at least one desktop received it.
    pub fn forward_to_desktop(&self, user_id: Uuid, msg: &ClientMessage) -> bool {
        let Ok(json) = serde_json::to_string(msg) else {
            return false;
        };

        let Some(conns) = self.desktops.get(&user_id) else {
            return false;
        };

        if conns.len() != 1 {
            return false;
        }
        conns[0].tx.try_send(json).is_ok()
    }

    pub fn forward_to_device(&self, user: Uuid, device: Uuid, msg: &ClientMessage) -> bool {
        let Some(conn) = self
            .desktops
            .get(&user)
            .and_then(|cs| cs.iter().find(|c| c.device_id == device))
        else {
            return false;
        };
        serde_json::to_string(msg)
            .ok()
            .is_some_and(|json| conn.tx.try_send(json).is_ok())
    }
    pub fn disconnect_mobiles(&mut self, user: Uuid) {
        if let Some(clients) = self.mobiles.remove(&user) {
            for client in clients {
                let _ = client.tx.try_send(crate::machines::CLOSE.into());
            }
        }
    }
    pub fn disconnect_device(&mut self, user: Uuid, device: Uuid) {
        if let Some(conns) = self.desktops.get(&user) {
            for conn in conns.iter().filter(|c| c.device_id == device) {
                let _ = conn.tx.try_send(crate::machines::CLOSE.into());
            }
        }
    }
    /// Send any serializable message to all mobile clients for a user.
    pub fn broadcast_to_mobiles<T: Serialize>(&self, user_id: Uuid, msg: &T) {
        let Ok(json) = serde_json::to_string(msg) else {
            return;
        };
        self.send_raw_to_mobiles(user_id, &json);
    }

    /// Send a raw JSON string to all mobile clients (avoids re-serialization).
    pub fn send_raw_to_mobiles(&self, user_id: Uuid, json: &str) {
        let Some(conns) = self.mobiles.get(&user_id) else {
            return;
        };
        for conn in conns {
            let _ = conn.tx.try_send(json.to_string());
        }
    }

    pub fn has_desktop(&self, user_id: Uuid) -> bool {
        self.desktops
            .get(&user_id)
            .is_some_and(|conns| !conns.is_empty())
    }

    pub fn is_desktop_online(&self, user_id: Uuid, device_id: Uuid) -> bool {
        self.desktops
            .get(&user_id)
            .is_some_and(|conns| conns.iter().any(|c| c.device_id == device_id))
    }

    pub fn set_cached_questions(&mut self, user_id: Uuid, questions: Vec<ClaudeQuestion>) {
        self.last_questions.insert(user_id, questions);
    }

    pub fn set_cached_auto_yes_panes_json(&mut self, user_id: Uuid, json: &str) {
        self.last_auto_yes_panes.insert(user_id, json.to_string());
    }

    pub fn set_cached_detected_processes(
        &mut self,
        user_id: Uuid,
        processes: Vec<DetectedProcess>,
    ) {
        self.last_detected_processes.insert(user_id, processes);
    }

    pub fn cached_detected_processes(&self, user_id: Uuid) -> Vec<DetectedProcess> {
        self.last_detected_processes
            .get(&user_id)
            .cloned()
            .unwrap_or_default()
    }

    pub fn set_cached_agent_activity(&mut self, user_id: Uuid, activity: Vec<AgentActivity>) {
        self.last_agent_activity.insert(user_id, activity);
    }

    pub fn set_cached_pinned_items(&mut self, user_id: Uuid, items: Vec<String>) {
        self.last_pinned_items.insert(user_id, items);
    }

    pub fn cached_agent_activity(
        &self,
        user_id: Uuid,
        allowed_groups: Option<&[String]>,
    ) -> Vec<AgentActivity> {
        let activity = self
            .last_agent_activity
            .get(&user_id)
            .cloned()
            .unwrap_or_default();
        let Some(groups) = allowed_groups else {
            return activity;
        };
        let allowed_panes: HashSet<&str> = self
            .last_detected_processes
            .get(&user_id)
            .into_iter()
            .flatten()
            .filter(|process| {
                process
                    .matched_group
                    .as_ref()
                    .is_some_and(|group| groups.contains(group))
            })
            .map(|process| process.pane_id.as_str())
            .collect();
        activity
            .into_iter()
            .filter(|item| allowed_panes.contains(item.pane_id.as_str()))
            .collect()
    }

    pub fn set_auto_yes_panes(&mut self, user_id: Uuid, pane_ids: HashSet<String>) {
        let has_auto_yes = !pane_ids.is_empty();
        if pane_ids.is_empty() {
            self.auto_yes_panes.remove(&user_id);
        } else {
            self.auto_yes_panes.insert(user_id, pane_ids.clone());
        }

        // Do not replay a question or an asking indicator that auto-yes will
        // handle. Once a pane is disabled, the desktop's next authoritative
        // snapshot can restore it if the prompt is still present.
        if has_auto_yes {
            if let Some(questions) = self.last_questions.get_mut(&user_id) {
                questions.retain(|question| !pane_ids.contains(&question.pane_id));
            }
            if let Some(activity) = self.last_agent_activity.get_mut(&user_id) {
                for item in activity {
                    if pane_ids.contains(&item.pane_id) {
                        item.asking = false;
                    }
                }
            }
        }
    }

    pub fn is_auto_yes_pane(&self, user_id: Uuid, pane_id: &str) -> bool {
        self.auto_yes_panes
            .get(&user_id)
            .is_some_and(|panes| panes.contains(pane_id))
    }

    /// Replay desktop status and cached state for `owner_id` to a single sender.
    /// Used when a mobile guest connects to a workspace shared by `owner_id`.
    pub fn replay_desktop_state_to(
        &self,
        owner_id: Uuid,
        tx: &mpsc::Sender<String>,
        allowed_groups: Option<&[String]>,
    ) {
        if let Some(desktops) = self.desktops.get(&owner_id) {
            for desktop in desktops {
                send_serialized(
                    tx,
                    &ServerMessage::DesktopStatus {
                        device_id: desktop.device_id.to_string(),
                        device_name: desktop.device_name.clone(),
                        online: true,
                    },
                );
            }
        }
        if let Some(questions) = self.last_questions.get(&owner_id) {
            let questions = match allowed_groups {
                Some(groups) => questions
                    .iter()
                    .filter(|q| {
                        q.matched_group
                            .as_ref()
                            .is_some_and(|group| groups.iter().any(|allowed| allowed == group))
                    })
                    .cloned()
                    .collect(),
                None => questions.clone(),
            };
            send_serialized(
                tx,
                &DesktopMessage::ClaudeQuestions {
                    questions,
                    apns_questions: None,
                },
            );
        }
        if let Some(json) = self.last_auto_yes_panes.get(&owner_id) {
            let _ = tx.try_send(json.clone());
        }
        let activity = self.cached_agent_activity(owner_id, allowed_groups);
        if !activity.is_empty() {
            send_serialized(tx, &DesktopMessage::AgentActivity { activity });
        }
    }
}

fn send_serialized<T: Serialize>(tx: &mpsc::Sender<String>, msg: &T) {
    if let Ok(json) = serde_json::to_string(msg) {
        let _ = tx.try_send(json);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use clawtab_protocol::QuestionOption;

    fn mk_channel() -> (mpsc::Sender<String>, mpsc::Receiver<String>) {
        mpsc::channel(512)
    }

    fn mk_question(pane: &str) -> ClaudeQuestion {
        ClaudeQuestion {
            pane_id: pane.to_string(),
            cwd: "/tmp".to_string(),
            tmux_session: String::new(),
            window_name: String::new(),
            question_id: format!("q-{pane}"),
            context_lines: String::new(),
            options: vec![QuestionOption {
                number: "1".to_string(),
                label: "Yes".to_string(),
                selected: false,
                col: 0,
            }],
            input_mode: String::new(),
            requires_manual_answer: false,
            button_row: 0,
            matched_group: None,
            matched_job: None,
        }
    }

    fn mk_process(pane: &str, group: &str) -> DetectedProcess {
        DetectedProcess {
            backend: Default::default(),
            display_name: None,
            pane_title: None,
            execution_id: None,
            pane_id: pane.to_string(),
            cwd: "/tmp".to_string(),
            version: String::new(),
            provider: "codex".to_string(),
            model_id: None,
            agent_effort: None,
            can_fork_session: false,
            can_send_skills: false,
            can_inject_secrets: false,
            tmux_session: String::new(),
            window_name: String::new(),
            matched_group: Some(group.to_string()),
            matched_job: None,
            log_lines: String::new(),
            first_query: None,
            last_query: None,
            last_user_message_at: None,
            session_started_at: None,
            token_count: None,
        }
    }

    #[test]
    fn add_remove_desktop_tracks_presence() {
        let mut hub = Hub::new();
        let user = Uuid::new_v4();
        let connection = Uuid::new_v4();
        let device = Uuid::new_v4();
        let (tx, _rx) = mk_channel();

        assert!(!hub.has_desktop(user));
        hub.add_desktop(
            user,
            DesktopConnection {
                connection_id: connection,
                device_id: device,
                device_name: "laptop".into(),
                tx,
            },
        );
        assert!(hub.has_desktop(user));

        hub.remove_desktop(user, connection);
        assert!(!hub.has_desktop(user));
    }

    #[test]
    fn add_mobile_replays_desktop_status_and_questions() {
        let mut hub = Hub::new();
        let user = Uuid::new_v4();
        let device = Uuid::new_v4();
        let conn_id = Uuid::new_v4();

        let (desktop_tx, _desktop_rx) = mk_channel();
        hub.add_desktop(
            user,
            DesktopConnection {
                connection_id: Uuid::new_v4(),
                device_id: device,
                device_name: "laptop".into(),
                tx: desktop_tx,
            },
        );
        hub.set_cached_questions(user, vec![mk_question("pane-1")]);

        let (mobile_tx, mut mobile_rx) = mk_channel();
        hub.add_mobile(
            user,
            MobileConnection {
                connection_id: conn_id,
                tx: mobile_tx,
            },
        );

        let first = mobile_rx.try_recv().unwrap_or_default();
        assert!(first.contains("desktop_status"), "got {first}");
        let second = mobile_rx.try_recv().unwrap_or_default();
        assert!(second.contains("claude_questions"), "got {second}");
    }

    #[test]
    fn owner_mobile_replays_shared_pins() {
        let mut hub = Hub::new();
        let owner = Uuid::new_v4();
        hub.set_cached_pinned_items(owner, vec!["pane:%7".into(), "job:build".into()]);

        let (tx, mut rx) = mk_channel();
        hub.add_mobile(
            owner,
            MobileConnection {
                connection_id: Uuid::new_v4(),
                tx,
            },
        );

        let pins = rx.try_recv().unwrap_or_default();
        assert!(pins.contains("pinned_items"), "got {pins}");
        assert!(pins.contains("pane:%7"), "got {pins}");
    }

    #[test]
    fn guest_replay_does_not_include_owner_pins() {
        let mut hub = Hub::new();
        let owner = Uuid::new_v4();
        hub.set_cached_pinned_items(owner, vec!["pane:%7".into()]);

        let (tx, mut rx) = mk_channel();
        hub.replay_desktop_state_to(owner, &tx, None);

        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn replay_desktop_state_filters_questions_by_group() {
        let mut hub = Hub::new();
        let owner = Uuid::new_v4();
        let device = Uuid::new_v4();
        let (desktop_tx, _desktop_rx) = mk_channel();
        hub.add_desktop(
            owner,
            DesktopConnection {
                connection_id: Uuid::new_v4(),
                device_id: device,
                device_name: "laptop".into(),
                tx: desktop_tx,
            },
        );

        let mut allowed = mk_question("allowed");
        allowed.matched_group = Some("work".into());
        let mut denied = mk_question("denied");
        denied.matched_group = Some("private".into());
        hub.set_cached_questions(owner, vec![allowed, denied]);

        let (tx, mut rx) = mk_channel();
        hub.replay_desktop_state_to(owner, &tx, Some(&["work".into()]));

        let _status = rx.try_recv().unwrap_or_default();
        let questions = rx.try_recv().unwrap_or_default();
        assert!(questions.contains("q-allowed"), "got {questions}");
        assert!(!questions.contains("q-denied"), "got {questions}");
    }

    #[test]
    fn replay_desktop_state_filters_agent_activity_by_group() {
        let mut hub = Hub::new();
        let owner = Uuid::new_v4();
        hub.set_cached_detected_processes(
            owner,
            vec![
                mk_process("allowed", "work"),
                mk_process("denied", "private"),
            ],
        );
        hub.set_cached_agent_activity(
            owner,
            vec![
                AgentActivity {
                    pane_id: "allowed".into(),
                    working: false,
                    asking: false,
                    background: false,
                    alert: Some("Selected model is at capacity.".into()),
                },
                AgentActivity {
                    pane_id: "denied".into(),
                    working: false,
                    asking: true,
                    background: false,
                    alert: None,
                },
            ],
        );

        let (tx, mut rx) = mk_channel();
        hub.replay_desktop_state_to(owner, &tx, Some(&["work".into()]));

        let activity = rx.try_recv().unwrap_or_default();
        assert!(activity.contains("allowed"), "got {activity}");
        assert!(!activity.contains("denied"), "got {activity}");
        assert!(activity.contains("Selected model is at capacity."), "got {activity}");
    }

    #[test]
    fn forward_to_desktop_returns_false_when_no_desktop() {
        let hub = Hub::new();
        let user = Uuid::new_v4();
        let msg = ClientMessage::ListJobs { id: "x".into() };
        assert!(!hub.forward_to_desktop(user, &msg));
    }

    #[test]
    fn forward_to_desktop_delivers_when_present() {
        let mut hub = Hub::new();
        let user = Uuid::new_v4();
        let (tx, mut rx) = mk_channel();
        hub.add_desktop(
            user,
            DesktopConnection {
                connection_id: Uuid::new_v4(),
                device_id: Uuid::new_v4(),
                device_name: "laptop".into(),
                tx,
            },
        );

        let msg = ClientMessage::ListJobs { id: "x".into() };
        assert!(hub.forward_to_desktop(user, &msg));
        let delivered = rx.try_recv().unwrap_or_default();
        assert!(delivered.contains("list_jobs"), "got {delivered}");
    }

    #[test]
    fn add_desktop_replaces_same_device_connection() {
        let mut hub = Hub::new();
        let user = Uuid::new_v4();
        let device = Uuid::new_v4();
        let old_connection = Uuid::new_v4();
        let new_connection = Uuid::new_v4();
        let (old_tx, mut old_rx) = mk_channel();
        let (new_tx, mut new_rx) = mk_channel();

        hub.add_desktop(
            user,
            DesktopConnection {
                connection_id: old_connection,
                device_id: device,
                device_name: "laptop".into(),
                tx: old_tx,
            },
        );
        hub.add_desktop(
            user,
            DesktopConnection {
                connection_id: new_connection,
                device_id: device,
                device_name: "laptop".into(),
                tx: new_tx,
            },
        );
        hub.remove_desktop(user, old_connection);

        let msg = ClientMessage::ListJobs { id: "x".into() };
        assert!(hub.forward_to_desktop(user, &msg));
        assert!(old_rx.try_recv().is_err());
        let delivered = new_rx.try_recv().unwrap_or_default();
        assert!(delivered.contains("list_jobs"), "got {delivered}");
    }

    #[test]
    fn legacy_dispatch_rejects_multiple_machines() {
        let mut hub = Hub::new();
        let user = Uuid::new_v4();
        let (tx1, mut rx1) = mk_channel();
        let (tx2, mut rx2) = mk_channel();

        hub.add_desktop(
            user,
            DesktopConnection {
                connection_id: Uuid::new_v4(),
                device_id: Uuid::new_v4(),
                device_name: "laptop-1".into(),
                tx: tx1,
            },
        );
        hub.add_desktop(
            user,
            DesktopConnection {
                connection_id: Uuid::new_v4(),
                device_id: Uuid::new_v4(),
                device_name: "laptop-2".into(),
                tx: tx2,
            },
        );

        let msg = ClientMessage::ListJobs { id: "x".into() };
        assert!(!hub.forward_to_desktop(user, &msg));
        assert!(rx1.try_recv().is_err());
        assert!(rx2.try_recv().is_err());
    }

    #[test]
    fn auto_yes_panes_set_and_clear() {
        let mut hub = Hub::new();
        let user = Uuid::new_v4();

        assert!(!hub.is_auto_yes_pane(user, "pane-1"));

        let mut panes = HashSet::new();
        panes.insert("pane-1".to_string());
        hub.set_auto_yes_panes(user, panes);
        assert!(hub.is_auto_yes_pane(user, "pane-1"));
        assert!(!hub.is_auto_yes_pane(user, "pane-2"));

        hub.set_auto_yes_panes(user, HashSet::new());
        assert!(!hub.is_auto_yes_pane(user, "pane-1"));
    }

    #[test]
    fn enabling_auto_yes_clears_cached_questions_and_asking_state() {
        let mut hub = Hub::new();
        let user = Uuid::new_v4();
        hub.set_cached_questions(user, vec![mk_question("pane-1"), mk_question("pane-2")]);
        hub.set_cached_agent_activity(
            user,
            vec![
                AgentActivity {
                    pane_id: "pane-1".into(),
                    working: false,
                    asking: true,
                    background: false,
                    alert: Some("Selected model is at capacity.".into()),
                },
                AgentActivity {
                    pane_id: "pane-2".into(),
                    working: false,
                    asking: true,
                    background: false,
                    alert: None,
                },
            ],
        );

        hub.set_auto_yes_panes(user, HashSet::from(["pane-1".to_string()]));

        assert_eq!(hub.last_questions[&user].len(), 1);
        assert_eq!(hub.last_questions[&user][0].pane_id, "pane-2");
        assert!(!hub.last_agent_activity[&user][0].asking);
        assert!(hub.last_agent_activity[&user][0].alert.is_some());
        assert!(hub.last_agent_activity[&user][1].asking);
    }

    #[test]
    fn pty_stream_is_released_only_after_last_mobile_unsubscribes() {
        let mut hub = Hub::new();
        let desktop_user = Uuid::new_v4();
        let first_mobile = Uuid::new_v4();
        let second_mobile = Uuid::new_v4();

        hub.add_pty_subscription(desktop_user, "%10", first_mobile);
        hub.add_pty_subscription(desktop_user, "%10", second_mobile);

        assert!(!hub.remove_pty_subscription(desktop_user, "%10", first_mobile));
        assert!(hub.remove_pty_subscription(desktop_user, "%10", second_mobile));
        assert!(!hub.remove_pty_subscription(desktop_user, "%10", second_mobile));
    }

    #[test]
    fn pty_subscriptions_are_tracked_per_pane() {
        let mut hub = Hub::new();
        let desktop_user = Uuid::new_v4();
        let mobile = Uuid::new_v4();

        hub.add_pty_subscription(desktop_user, "%10", mobile);
        hub.add_pty_subscription(desktop_user, "%11", mobile);

        assert!(hub.remove_pty_subscription(desktop_user, "%10", mobile));
        assert!(hub.remove_pty_subscription(desktop_user, "%11", mobile));
    }

    #[test]
    fn pty_release_is_replayed_when_desktop_reconnects() {
        let mut hub = Hub::new();
        let desktop_user = Uuid::new_v4();
        let mobile = Uuid::new_v4();

        hub.add_pty_subscription(desktop_user, "%10", mobile);
        assert!(hub.release_pty_subscription(desktop_user, "%10", mobile));

        let (desktop_tx, mut desktop_rx) = mk_channel();
        hub.add_desktop(
            desktop_user,
            DesktopConnection {
                connection_id: Uuid::new_v4(),
                device_id: Uuid::new_v4(),
                device_name: "laptop".into(),
                tx: desktop_tx,
            },
        );

        let release = desktop_rx.try_recv().unwrap_or_default();
        assert!(release.contains("unsubscribe_pty"), "got {release}");
        assert!(release.contains("%10"), "got {release}");
    }

    #[test]
    fn new_pty_subscription_cancels_pending_release() {
        let mut hub = Hub::new();
        let desktop_user = Uuid::new_v4();
        let first_mobile = Uuid::new_v4();

        hub.add_pty_subscription(desktop_user, "%10", first_mobile);
        assert!(hub.release_pty_subscription(desktop_user, "%10", first_mobile));

        hub.add_pty_subscription(desktop_user, "%10", Uuid::new_v4());

        let (desktop_tx, mut desktop_rx) = mk_channel();
        hub.add_desktop(
            desktop_user,
            DesktopConnection {
                connection_id: Uuid::new_v4(),
                device_id: Uuid::new_v4(),
                device_name: "laptop".into(),
                tx: desktop_tx,
            },
        );

        assert!(desktop_rx.try_recv().is_err());
    }
}
