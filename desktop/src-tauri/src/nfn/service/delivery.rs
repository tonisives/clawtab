use super::*;
use crate::nfn::store::TELEGRAM_CLOSE_RETRY_MS;

fn remote_enabled(settings: &crate::config::settings::AppSettings, record: &NfnRecord) -> bool {
    if record
        .request
        .channels
        .iter()
        .any(|channel| channel == "mobile")
    {
        return true;
    }
    if !record.request.channel("desktop") {
        return false;
    }
    if record.request.data["event"] == "agent_finished" {
        settings.notify_agent_completion_remote
    } else if record.question_id.is_some() || record.request.data["event"] == "agent_alert" {
        settings.notify_questions_remote
    } else {
        true
    }
}

fn mobile_due(settings: &NfnSettings, platform: &PlatformState, record: &NfnRecord) -> bool {
    if !record.pending()
        || record.ignored
        || record.status == "delivering"
        || record.dismissed_at.is_some()
        || record
            .request
            .expires_at
            .is_some_and(|until| until <= now())
    {
        return false;
    }
    if record
        .request
        .channels
        .iter()
        .any(|channel| channel == "mobile")
    {
        return true;
    }
    if !record.request.channel("desktop") {
        return false;
    }
    settings.mobile_when_idle
        && (platform.screen_sleeping
            || platform.screen_locked
            || (platform.available
                && (!platform.user_active
                    || platform.idle_seconds >= u64::from(settings.idle_seconds)))
            || !cfg!(target_os = "macos"))
}

/// Without input for this long, an open pane no longer counts as being read.
/// Fixed, so a longer `idle_seconds` cannot hide replies from someone who left.
const READING_SECONDS: u64 = 60;

/// Finished-agent messages whose pane is on screen and that no phone has yet.
fn seen_completions(records: &[NfnRecord], viewed: &HashSet<String>) -> Vec<String> {
    records
        .iter()
        .filter(|record| {
            awaiting_idle_delivery(record)
                && record
                    .request
                    .source
                    .pane_id
                    .as_ref()
                    .is_some_and(|pane| viewed.contains(pane))
        })
        .map(|record| record.id.clone())
        .collect()
}

fn awaiting_idle_delivery(record: &NfnRecord) -> bool {
    record.pending()
        && record.request.data["event"] == "agent_finished"
        && !record.deliveries.contains_key("mobile")
        && !record
            .request
            .channels
            .iter()
            .any(|channel| channel == "mobile")
}

fn retryable(record: &NfnRecord, channel: &str) -> bool {
    record.deliveries.get(channel).is_none_or(|delivery| {
        matches!(delivery.status.as_str(), "failed" | "queued" | "sending")
            && now() - delivery.updated_at >= 60_000
    })
}

impl Service {
    /// Runs tmux, so call it off the async threads.
    pub(super) fn viewed_completions(&self, records: &[NfnRecord]) -> Vec<String> {
        if self.platform.lock().idle_seconds >= READING_SECONDS
            || !records.iter().any(awaiting_idle_delivery)
        {
            return Vec::new();
        }
        seen_completions(records, &self.viewed_panes())
    }

    /// The user has read these at the computer, so going idle must not push them.
    pub(super) fn skip_mobile(&self, ids: &[String]) {
        let delivery = MessageDelivery {
            status: "seen".into(),
            updated_at: now(),
            ..Default::default()
        };
        for id in ids {
            if let Err(error) = self.store.save_delivery(id, "mobile", &delivery) {
                log::warn!("[nfn] Could not mark message as seen: {error}");
            }
        }
    }

    pub fn publish_messages(&self, handle: &crate::relay::RelayHandle) {
        let mut records = self.store.pending_page(0).unwrap_or_default();
        for record in self.store.list(0).unwrap_or_default() {
            if !records.iter().any(|existing| existing.id == record.id) {
                records.push(record);
            }
        }
        let mut bytes = 0;
        let records = records
            .into_iter()
            .filter(|record| record.request.channel("mobile") || record.request.channel("desktop"))
            .filter_map(|record| {
                let value = serde_json::to_value(record).ok()?;
                bytes += value.to_string().len();
                (bytes < 1024 * 1024).then_some(value)
            })
            .collect();
        handle.send_messages(records);
    }

    #[allow(clippy::too_many_lines)]
    pub(super) fn dispatch_pending(&self) {
        let Ok(_guard) = self.mutation.try_lock() else {
            return;
        };
        let settings = self.ctx.settings.lock().clone();
        let platform = self.platform.lock().clone();
        for mut record in self.store.pending().unwrap_or_default() {
            if record.status != "pending"
                || record.ignored
                || record.dismissed_at.is_some()
                || record
                    .request
                    .expires_at
                    .is_some_and(|until| until <= now())
            {
                continue;
            }
            if remote_enabled(&settings, &record)
                && mobile_due(&settings.enhanced_notifications, &platform, &record)
                && retryable(&record, "mobile")
            {
                let sent = self.ctx.relay.lock().as_ref().is_some_and(|handle| {
                    handle
                        .send_raw(
                            json!({"type":"message_notification","record":record}).to_string(),
                        )
                        .is_ok()
                });
                if sent {
                    record.deliveries.insert(
                        "mobile".into(),
                        MessageDelivery {
                            status: "queued".into(),
                            updated_at: now(),
                            ..Default::default()
                        },
                    );
                    let _ = self.store.save_delivery(
                        &record.id,
                        "mobile",
                        &record.deliveries["mobile"],
                    );
                }
            }
            if record
                .request
                .channels
                .iter()
                .any(|channel| channel == "telegram")
            {
                let Some(config) = settings
                    .telegram
                    .clone()
                    .filter(|config| !config.bot_token.is_empty())
                else {
                    continue;
                };
                let targets = record
                    .request
                    .telegram_chat_id
                    .map_or_else(|| config.chat_ids.clone(), |chat| vec![chat]);
                for target in targets {
                    let key = format!("telegram:{target}");
                    if !retryable(&record, &key) {
                        continue;
                    }
                    record.deliveries.insert(
                        key.clone(),
                        MessageDelivery {
                            status: "sending".into(),
                            updated_at: now(),
                            target: Some(target),
                            ..Default::default()
                        },
                    );
                    if self
                        .store
                        .save_delivery(&record.id, &key, &record.deliveries[&key])
                        .is_err()
                    {
                        continue;
                    }
                    let Some(service) = service().cloned() else {
                        continue;
                    };
                    let record = record.clone();
                    let token = config.bot_token.clone();
                    tokio::spawn(async move {
                        let result =
                            crate::telegram::send_clawtab_message(&token, target, &record).await;
                        let _guard = service.mutation.lock().await;
                        if let Ok(mut current) = service.store.get(&record.id) {
                            let delivery = current.deliveries.entry(key.clone()).or_default();
                            delivery.updated_at = now();
                            match result {
                                Ok(ids) => {
                                    delivery.status = "sent".into();
                                    delivery.external_id = ids.last().copied();
                                    delivery.external_ids = ids;
                                    delivery.error = None;
                                }
                                Err(error) => {
                                    delivery.status = "failed".into();
                                    delivery.error = Some(error);
                                }
                            }
                            let _ = service.store.save_delivery(&current.id, &key, delivery);
                            service.changed();
                        }
                    });
                }
            }
        }
        let Some(config) = settings.telegram else {
            return;
        };
        let timestamp = now();
        for mut record in self
            .store
            .deliveries_to_close(timestamp)
            .unwrap_or_default()
        {
            if record.pending() && record.dismissed_at.is_none() && !record.ignored {
                continue;
            }
            let keys: Vec<_> = record
                .deliveries
                .keys()
                .filter(|key| key.starts_with("telegram:"))
                .cloned()
                .collect();
            for key in keys {
                let delivery = record.deliveries.get_mut(&key).unwrap();
                if delivery.status != "sent"
                    && !(matches!(delivery.status.as_str(), "close_failed" | "closing")
                        && timestamp.saturating_sub(delivery.updated_at) > TELEGRAM_CLOSE_RETRY_MS)
                {
                    continue;
                }
                let Some(chat) = delivery.target else {
                    continue;
                };
                let ids = delivery.external_ids.clone();
                delivery.status = "closing".into();
                delivery.updated_at = now();
                if self
                    .store
                    .save_delivery(&record.id, &key, delivery)
                    .is_err()
                {
                    continue;
                }
                let Some(service) = service().cloned() else {
                    continue;
                };
                let record = record.clone();
                let config = config.clone();
                tokio::spawn(async move {
                    let mut result = Ok(());
                    for id in ids {
                        if let Err(error) =
                            crate::telegram::clear_clawtab_message(&config.bot_token, chat, id)
                                .await
                        {
                            result = Err(error);
                        }
                    }
                    let _guard = service.mutation.lock().await;
                    if let Ok(mut current) = service.store.get(&record.id) {
                        if let Some(delivery) = current.deliveries.get_mut(&key) {
                            delivery.status = if result.is_ok() {
                                "closed"
                            } else {
                                "close_failed"
                            }
                            .into();
                            delivery.error = result.err();
                            delivery.updated_at = now();
                            let _ = service.store.save_delivery(&current.id, &key, delivery);
                        }
                    }
                });
            }
        }
    }

    pub async fn mobile_receipt(&self, id: &str, status: &str, error: Option<String>) {
        if !matches!(status, "sent" | "failed") {
            return;
        }
        let _guard = self.mutation.lock().await;
        if let Ok(mut record) = self.store.get(id) {
            if let Some(delivery) = record.deliveries.get_mut("mobile") {
                delivery.status = status.into();
                delivery.updated_at = now();
                delivery.error = error;
                let _ = self.store.save_delivery(&record.id, "mobile", delivery);
                self.broadcast();
            }
        }
    }

    pub async fn telegram_reply(
        &self,
        chat: i64,
        id: Option<&str>,
        external: Option<i64>,
        index: Option<usize>,
        text: Option<String>,
    ) -> Option<Result<Value, String>> {
        let record = if let Some(id) = id {
            self.store.get(id).ok()
        } else {
            let mut records = self.store.pending().unwrap_or_default();
            records.extend(self.store.list(0).unwrap_or_default());
            records.into_iter().find(|record| {
                record.deliveries.values().any(|delivery| {
                    delivery.target == Some(chat)
                        && (delivery.external_id == external
                            || external.is_some_and(|id| delivery.external_ids.contains(&id)))
                })
            })
        }?;
        if !record
            .deliveries
            .values()
            .any(|delivery| delivery.target == Some(chat))
        {
            return Some(Err("Message belongs to another chat".into()));
        }
        if !record.pending() || record.dismissed_at.is_some() {
            return Some(Err("Message already resolved".into()));
        }
        let command = if !record.request.needs_response() {
            NfnCommand::Dismiss { id: record.id }
        } else {
            let action_id = if let Some(index) = index {
                match record.request.actions.get(index) {
                    Some(action) if action.kind == "choice" => action.id.clone(),
                    _ => return Some(Err("Unknown message choice".into())),
                }
            } else {
                "reply".into()
            };
            NfnCommand::Respond {
                id: record.id,
                action_id,
                text,
                decisions: None,
            }
        };
        Some(self.execute(command).await)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn completions_read_at_the_computer_stay_off_the_phone() {
        let mut record = NfnRecord {
            id: "one".into(),
            request: NfnRequest {
                title: "Finished".into(),
                data: json!({"event":"agent_finished"}),
                source: NfnSource {
                    pane_id: Some("%88".into()),
                    ..Default::default()
                },
                ..Default::default()
            },
            status: "pending".into(),
            response: None,
            created_at: 0,
            updated_at: 0,
            read_at: None,
            dismissed_at: None,
            ignored: false,
            error: None,
            question_id: None,
            deliveries: Default::default(),
        };
        let seen = |record: &NfnRecord, pane: &str| {
            !seen_completions(std::slice::from_ref(record), &HashSet::from([pane.into()]))
                .is_empty()
        };
        assert!(seen(&record, "%88"));
        assert!(!seen(&record, "%1"));

        // Questions still need an answer after they have been seen.
        record.request.data = json!({});
        assert!(!seen(&record, "%88"));
        record.request.data = json!({"event":"agent_finished"});
        record.request.channels = vec!["desktop".into(), "mobile".into()];
        assert!(!seen(&record, "%88"));
        record.request.channels.clear();

        assert!(retryable(&record, "mobile"));
        record.deliveries.insert(
            "mobile".into(),
            MessageDelivery {
                status: "seen".into(),
                updated_at: now() - 3_600_000,
                ..Default::default()
            },
        );
        assert!(!retryable(&record, "mobile"));
        assert!(!seen(&record, "%88"));
    }

    #[test]
    fn idle_delivery_keeps_the_same_request_and_stops_after_resolution_or_dismissal() {
        let mut record = NfnRecord {
            id: "one".into(),
            request: NfnRequest {
                title: "Question".into(),
                ..Default::default()
            },
            status: "pending".into(),
            response: None,
            created_at: 0,
            updated_at: 0,
            read_at: Some(1),
            dismissed_at: None,
            ignored: false,
            error: None,
            question_id: None,
            deliveries: Default::default(),
        };
        let settings = NfnSettings::default();
        let mut platform = PlatformState {
            available: true,
            user_active: true,
            ..Default::default()
        };
        if cfg!(target_os = "macos") {
            assert!(!mobile_due(&settings, &platform, &record));
        }
        platform.idle_seconds = 60;
        assert!(mobile_due(&settings, &platform, &record));
        record.ignored = true;
        assert!(!mobile_due(&settings, &platform, &record));
        record.ignored = false;
        platform.idle_seconds = 0;
        platform.screen_locked = true;
        assert!(mobile_due(&settings, &platform, &record));
        platform.screen_locked = false;
        platform.screen_sleeping = true;
        assert!(mobile_due(&settings, &platform, &record));
        let disabled = NfnSettings {
            mobile_when_idle: false,
            ..settings.clone()
        };
        assert!(!mobile_due(&disabled, &platform, &record));
        record.deliveries.insert(
            "mobile".into(),
            MessageDelivery {
                status: "sent".into(),
                updated_at: now(),
                ..Default::default()
            },
        );
        assert!(!retryable(&record, "mobile"));
        record.deliveries.get_mut("mobile").unwrap().status = "queued".into();
        assert!(!retryable(&record, "mobile"));
        record.deliveries.get_mut("mobile").unwrap().updated_at = now() - 61_000;
        assert!(retryable(&record, "mobile"));
        record.dismissed_at = Some(2);
        assert!(!mobile_due(&settings, &platform, &record));
        record.dismissed_at = None;
        record.status = "resolved".into();
        assert!(!mobile_due(&settings, &platform, &record));
        record.status = "pending".into();
        record.request.channels = vec!["telegram".into()];
        assert!(!mobile_due(&settings, &platform, &record));
        record.request.channels = vec!["mobile".into()];
        platform.screen_sleeping = false;
        assert!(mobile_due(&settings, &platform, &record));
        assert!(mobile_due(&disabled, &platform, &record));
        record.request.channels.push("desktop".into());
        record.request.data = json!({"event":"agent_finished"});
        let mut app_settings = crate::config::settings::AppSettings::default();
        app_settings.notify_agent_completion_remote = false;
        assert!(remote_enabled(&app_settings, &record));
        record.request.channels = vec!["desktop".into()];
        assert!(!remote_enabled(&app_settings, &record));
    }
}
