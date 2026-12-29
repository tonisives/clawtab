//! Calls from an agent to its owner's phone.
//!
//! A call is a pending message that also rings. The relay sends the ring, the phone turns speech into
//! text and back, and this module answers what was said with one Claude process per call. What the owner
//! decides goes to the agent as the reply to the message, so declining leaves an ordinary message.
mod context;
mod speech;
mod voice;

use crate::config::settings::AppSettings;
use crate::job_context::JobContext;
use crate::nfn::{NfnRecord, NfnRequest, NfnSource};
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::LazyLock;
use std::time::{Duration, Instant};
use tokio::sync::mpsc;

/// The voice for an unanswered call ends with the ring.
const RING: Duration = Duration::from_secs(75);
/// An answered call without a word from the phone for this long is over.
const SILENCE: Duration = Duration::from_secs(600);
/// A declined agent leaves messages for this long before it can ring again.
const DECLINED: Duration = Duration::from_secs(600);

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct CallSettings {
    /// Pinned agents and jobs may call.
    pub pinned: bool,
    /// Agents allowed or refused one by one, by pane.
    pub agents: HashMap<String, CallGrant>,
    /// The Claude model that talks on the phone.
    pub model: String,
}

impl Default for CallSettings {
    fn default() -> Self {
        Self {
            pinned: true,
            agents: HashMap::new(),
            // The fastest to a first sentence of the models measured, with its answers still right.
            model: "claude-opus-5-5".into(),
        }
    }
}

/// identity tells a pane from a later one that got the same number.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct CallGrant {
    pub identity: String,
    pub allowed: bool,
}

#[derive(Debug, Deserialize)]
#[serde(tag = "op")]
enum CallCommand {
    #[serde(rename = "call_answer")]
    Answer { id: String },
    /// What the owner said. A new turn cuts off the reply to the one before.
    #[serde(rename = "call_say")]
    Say { id: String, turn: u64, text: String },
    #[serde(rename = "call_end")]
    End {
        id: String,
        #[serde(default)]
        reason: String,
    },
}

enum Input {
    Answered,
    Say { turn: u64, text: String },
    End,
}

struct Active {
    id: String,
    pane: Option<String>,
    input: mpsc::UnboundedSender<Input>,
}

static ACTIVE: LazyLock<Mutex<Option<Active>>> = LazyLock::new(Mutex::default);
static DECLINES: LazyLock<Mutex<HashMap<String, Instant>>> = LazyLock::new(Mutex::default);

/// Whether this agent may ring the phone. An own setting for the pane wins over the pin.
pub fn allowed(settings: &AppSettings, source: &NfnSource, identity: Option<&str>) -> bool {
    if let Some(grant) = source
        .pane_id
        .as_ref()
        .and_then(|pane| settings.calls.agents.get(pane))
        .filter(|grant| identity == Some(grant.identity.as_str()))
    {
        return grant.allowed;
    }
    let pinned = |kind: &str, value: &Option<String>| {
        value
            .as_ref()
            .is_some_and(|value| settings.pinned_items.contains(&format!("{kind}:{value}")))
    };
    settings.calls.pinned && (pinned("pane", &source.pane_id) || pinned("job", &source.job_id))
}

/// Decides whether a message sent as a call rings, and writes the line the phone says first.
/// A call that can't ring stays a message, with the reason in data.call.
pub fn prepare(request: &mut NfnRequest, ctx: &JobContext) {
    if !request.data["call"].is_object() {
        return;
    }
    let identity = request
        .source
        .pane_id
        .as_deref()
        .and_then(|pane| crate::shared_state::pane_identity(pane).ok());
    let refused = if !allowed(&ctx.settings.lock(), &request.source, identity.as_deref()) {
        Some("Calls are off for this agent, so this was sent as a message")
    } else if recently_declined(request.source.pane_id.as_deref()) {
        Some("The last call was declined, so this was sent as a message")
    } else if ACTIVE.lock().is_some() {
        Some("Another call is in progress, so this was sent as a message")
    } else if ctx.relay.lock().is_none() {
        Some("This machine is not connected to a relay")
    } else {
        None
    };
    let line = speech::opening(request);
    let agent = speech::agent_name(&request.source);
    let call = &mut request.data["call"];
    call["ring"] = json!(refused.is_none());
    call["line"] = json!(line);
    call["agent"] = json!(agent);
    if let Some(reason) = refused {
        call["reason"] = json!(reason);
    }
}

fn recently_declined(pane: Option<&str>) -> bool {
    let mut declines = DECLINES.lock();
    declines.retain(|_, at| at.elapsed() < DECLINED);
    pane.is_some_and(|pane| declines.contains_key(pane))
}

/// Starts the voice while the phone rings, so it is ready when the call is answered.
pub fn start(record: &NfnRecord, ctx: &JobContext) {
    if record.request.data["call"]["ring"] != true {
        return;
    }
    let (input, received) = mpsc::unbounded_channel();
    *ACTIVE.lock() = Some(Active {
        id: record.id.clone(),
        pane: record.request.source.pane_id.clone(),
        input,
    });
    let (record, ctx) = (record.clone(), ctx.clone());
    tokio::spawn(async move {
        let id = record.id.clone();
        let model = ctx.settings.lock().calls.model.clone();
        let send = |event| emit(&ctx, &id, event);
        if let Err(error) = talk(record, &model, received, &send).await {
            log::warn!("[calls] {id}: {error}");
            send(json!({"event":"error","message":error}));
        }
        let mut active = ACTIVE.lock();
        if active.as_ref().is_some_and(|call| call.id == id) {
            *active = None;
        }
        drop(active);
        emit(&ctx, &id, json!({"event":"ended"}));
    });
}

/// The relay had no phone to ring. The message is still delivered. Returns whether it was a call.
pub fn not_ringing(id: &str) -> bool {
    let active = ACTIVE.lock();
    let call = active.as_ref().filter(|call| call.id == id);
    if let Some(call) = call {
        let _ = call.input.send(Input::End);
    }
    call.is_some()
}

/// The message was answered or dismissed somewhere else, so there is nothing left to call about.
/// A call that was already picked up goes on: the reply may have come from the call itself.
pub fn settled(record: &NfnRecord, ctx: &JobContext) {
    if record.request.data["call"]["ring"] == true
        && (!record.pending() || record.dismissed_at.is_some())
    {
        emit(ctx, &record.id, json!({"event":"settled"}));
    }
}

fn emit(ctx: &JobContext, id: &str, mut event: Value) {
    event["type"] = json!("call_event");
    event["call_id"] = json!(id);
    if let Some(relay) = ctx.relay.lock().as_ref() {
        let _ = relay.send_raw(event.to_string());
    }
}

pub fn is_command(value: &Value) -> bool {
    value["op"]
        .as_str()
        .is_some_and(|op| op.starts_with("call_"))
}

/// Commands from the owner's phone.
pub fn execute(value: Value) -> Result<Value, String> {
    let command: CallCommand = serde_json::from_value(value).map_err(|error| error.to_string())?;
    let (id, input) = match command {
        CallCommand::Answer { id } => (id, Input::Answered),
        CallCommand::Say { id, turn, text } => {
            if text.trim().is_empty() || text.len() > 32 * 1024 {
                return Err("Say something up to 32 KiB".into());
            }
            (id, Input::Say { turn, text })
        }
        CallCommand::End { id, reason } => {
            if reason == "declined" {
                let pane = ACTIVE
                    .lock()
                    .as_ref()
                    .filter(|call| call.id == id)
                    .and_then(|call| call.pane.clone());
                if let Some(pane) = pane {
                    DECLINES.lock().insert(pane, Instant::now());
                }
            }
            (id, Input::End)
        }
    };
    let active = ACTIVE.lock();
    let call = active
        .as_ref()
        .filter(|call| call.id == id)
        .ok_or("This call has ended")?;
    call.input
        .send(input)
        .map_err(|_| "This call has ended".to_string())?;
    Ok(json!({"ok":true}))
}

/// Runs one call from the first ring to hanging up.
async fn talk(
    record: NfnRecord,
    model: &str,
    mut input: mpsc::UnboundedReceiver<Input>,
    send: &(dyn Fn(Value) + Sync),
) -> Result<(), String> {
    let source = record.request.source.clone();
    let recent = tokio::task::spawn_blocking(move || context::recent(&source))
        .await
        .map_err(|error| error.to_string())?;
    let mut voice = voice::Voice::start(model, &speech::instructions(&record.request, &recent))?;
    let mut wait = RING;
    loop {
        tokio::select! {
            command = tokio::time::timeout(wait, input.recv()) => match command {
                Ok(Some(Input::Answered)) => wait = SILENCE,
                Ok(Some(Input::Say { turn, text })) => {
                    wait = SILENCE;
                    voice.say(turn, &text).await?;
                }
                Ok(Some(Input::End) | None) | Err(_) => return Ok(()),
            },
            heard = voice.next() => for event in heard? {
                send(describe(&record, event).await);
            },
        }
    }
}

/// The event as the phone gets it. A message to the agent is handed over first.
async fn describe(record: &NfnRecord, event: voice::Event) -> Value {
    match event {
        voice::Event::Say { turn, text } => json!({"event":"say","turn":turn,"text":text}),
        voice::Event::Done { turn } => json!({"event":"done","turn":turn}),
        voice::Event::Failed { turn, message } => {
            json!({"event":"error","turn":turn,"message":message})
        }
        voice::Event::Tell { turn, text } => match tell(record, &text).await {
            Ok(()) => json!({"event":"told","turn":turn,"text":text}),
            Err(error) => {
                log::warn!("[calls] {}: reply not delivered: {error}", record.id);
                json!({"event":"not_told","turn":turn,"text":text,"message":error})
            }
        },
    }
}

/// Hands the agent what the owner decided. The first reply resolves the message; later ones in the same
/// call go to the agent's pane.
async fn tell(record: &NfnRecord, text: &str) -> Result<(), String> {
    let service = crate::nfn::service().ok_or("Message service unavailable")?;
    let get = crate::nfn::NfnCommand::Get {
        id: record.id.clone(),
    };
    let current: NfnRecord =
        serde_json::from_value(service.execute(get).await?).map_err(|error| error.to_string())?;
    if current.pending() {
        service
            .execute(crate::nfn::NfnCommand::Respond {
                id: record.id.clone(),
                action_id: "reply".into(),
                text: Some(text.into()),
                decisions: None,
            })
            .await?;
        return Ok(());
    }
    let pane = record
        .request
        .source
        .pane_id
        .as_deref()
        .ok_or("The agent has no terminal")?;
    crate::agent_plugins::submit_notification_reply(pane, text)
}

/// Turns calls on or off for one agent.
pub fn set_allowed(settings: &Mutex<AppSettings>, pane: &str, allowed: bool) -> Result<(), String> {
    let identity = crate::shared_state::pane_identity(pane)?;
    let mut settings = settings.lock();
    settings
        .calls
        .agents
        .insert(pane.into(), CallGrant { identity, allowed });
    settings.save()
}

/// Whether one agent may call.
pub fn is_allowed(settings: &Mutex<AppSettings>, pane: &str) -> Result<bool, String> {
    let identity = crate::shared_state::pane_identity(pane)?;
    let source = NfnSource {
        pane_id: Some(pane.into()),
        ..Default::default()
    };
    Ok(allowed(&settings.lock(), &source, Some(&identity)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn agent(pane: &str) -> NfnSource {
        NfnSource {
            pane_id: Some(pane.into()),
            ..Default::default()
        }
    }

    #[test]
    fn pinned_agents_and_jobs_may_call_and_others_may_not() {
        let mut settings = AppSettings::default();
        settings.pinned_items = vec!["pane:%1".into(), "job:team/build".into()];
        let job = NfnSource {
            job_id: Some("team/build".into()),
            ..agent("%7")
        };
        assert!(allowed(&settings, &agent("%1"), None));
        assert!(allowed(&settings, &job, None));
        assert!(!allowed(&settings, &agent("%2"), None));
        settings.calls.pinned = false;
        assert!(!allowed(&settings, &agent("%1"), None));
    }

    #[test]
    fn a_pane_setting_wins_over_the_pin_but_not_for_a_reused_pane_number() {
        let mut settings = AppSettings::default();
        settings.pinned_items = vec!["pane:%1".into()];
        for (pane, allow) in [("%1", false), ("%2", true)] {
            settings.calls.agents.insert(
                pane.into(),
                CallGrant {
                    identity: "10:20".into(),
                    allowed: allow,
                },
            );
        }
        assert!(!allowed(&settings, &agent("%1"), Some("10:20")));
        assert!(allowed(&settings, &agent("%2"), Some("10:20")));
        assert!(!allowed(&settings, &agent("%2"), Some("10:99")));
        assert!(allowed(&settings, &agent("%1"), Some("10:99")));
    }

    /// Talks to Claude, so it only runs when asked for, on a machine that is signed in.
    #[tokio::test]
    #[ignore = "uses Claude Code"]
    async fn a_whole_call_with_claude() {
        let mut record: NfnRecord = serde_json::from_value(json!({
            "id":"call","status":"pending","created_at":0,"updated_at":0,"request":{"title":"Can I merge the relay fix?",
            "body":"The relay fix is done. All 212 tests pass. Merging restarts the relay for about ten seconds.",
            "data":{"call":{"about":"The relay fix is done and its tests pass."}}}
        }))
        .unwrap();
        record.request.source.task = Some("Relay fix".into());
        let (input, received) = mpsc::unbounded_channel();
        let (events, mut heard) = mpsc::unbounded_channel();
        let call = tokio::spawn(async move {
            let model = CallSettings::default().model;
            talk(record, &model, received, &move |event| {
                let _ = events.send(event);
            })
            .await
        });
        // The time a phone rings.
        tokio::time::sleep(Duration::from_secs(4)).await;
        input.send(Input::Answered).unwrap();
        let say = |turn, text: &str| {
            println!("owner: {text}");
            let text = text.into();
            input.send(Input::Say { turn, text }).unwrap();
            Instant::now()
        };
        let asked = say(
            1,
            "Tell me everything about it, in as much detail as you can.",
        );
        let first = heard.recv().await.unwrap();
        println!("{} ms: {first}", asked.elapsed().as_millis());
        assert_eq!(
            (&first["event"], &first["turn"]),
            (&json!("say"), &json!(1))
        );
        // Talks over the reply.
        let asked = say(
            2,
            "Stop. Yes, merge it, but wait for the nightly job first.",
        );
        let mut told = None;
        let mut replied = None;
        while let Some(event) = heard.recv().await {
            println!("{} ms: {event}", asked.elapsed().as_millis());
            match event["event"].as_str().unwrap() {
                "say" if event["turn"] == 2 => replied = replied.or(Some(asked.elapsed())),
                // There is no message service here, so handing it over fails after the voice did its part.
                "not_told" => told = event["text"].as_str().map(str::to_lowercase),
                "done" if event["turn"] == 2 => break,
                _ => {}
            }
        }
        assert!(replied.is_some_and(|time| time < Duration::from_secs(8)));
        let told = told.unwrap();
        assert!(told.contains("merg") && told.contains("night"), "{told}");
        // Thinks before saying the rest.
        for (turn, text, finished) in [
            (3, "Well...", false),
            (4, "I'm...", false),
            (5, "And there's one more thing, I think we should", false),
            (6, "tell the team when it's done.", true),
            (7, "Yes.", true),
        ] {
            let asked = say(turn, text);
            let mut said = false;
            while let Some(event) = heard.recv().await {
                println!("{} ms: {event}", asked.elapsed().as_millis());
                said |= event["event"] == "say";
                if event["event"] == "done" {
                    break;
                }
            }
            assert_eq!(said, finished, "{text}");
        }
        input.send(Input::End).unwrap();
        assert_eq!(call.await.unwrap(), Ok(()));
    }

    #[test]
    fn phone_commands_are_strict_and_need_a_running_call() {
        assert!(is_command(&json!({"op":"call_say"})));
        assert!(!is_command(&json!({"op":"respond"})));
        assert!(execute(json!({"op":"call_say","id":"a","turn":1,"text":" "})).is_err());
        assert!(execute(json!({"op":"call_dial","id":"a"})).is_err());
        assert_eq!(
            execute(json!({"op":"call_answer","id":"missing"})).unwrap_err(),
            "This call has ended"
        );
    }
}
