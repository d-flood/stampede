//! What removing a Thread or turning an Assistant off does to Automations, shown first and then decided in one step.

use std::{collections::BTreeMap, sync::Arc};

use axum::{Json, extract::{Path as Param, State}, http::StatusCode};
use rusqlite::{Connection, Transaction, params};
use serde::{Deserialize, Serialize};

use super::{Automation, Automations, Belongs, Error, Status, Step, Trigger, approve, broken, delivery::{Delivery, Place, Wanted, verified}, events::arm, pending, refuse, revise, select, sweep};
use crate::{
    AppState,
    assistants::{Assistants, calls::Barred, retire::{Losses, Retiring, keeper, retire}},
    chats::sessions::SessionKey,
    files::{self, Failure},
};

const CHANGED: &str = "Something here changed since you last saw it. Look at it again.";

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
enum Effect {
    Pauses,
    /// It is paused, or waits for approval, already.
    Stays,
    /// It is under way but hasn't acted, so it ends there.
    Stops,
    /// What it sent can't be taken back. Nothing new starts.
    Finishes,
}

/// An Automation that can't go on.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Dependent {
    id: String,
    label: String,
    trigger: Trigger,
    revision: i64,
    status: Status,
    #[serde(skip_serializing_if = "Option::is_none")]
    next_due: Option<i64>,
    effect: Effect,
    /// Whether it could go on by delivering somewhere else.
    redirectable: bool,
}

#[derive(Serialize)]
pub struct Preview {
    #[serde(flatten)]
    losses: Losses,
    automations: Vec<Dependent>,
    /// Names all of the above, so a decision holds only for what the user saw.
    token: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Decision {
    token: String,
    /// Where these Automations deliver from now on, by id: a conversation, or the Devices.
    #[serde(default)]
    redirects: BTreeMap<String, Option<Place>>,
}

impl Automation {
    /// The Threads and conversations it can't act without.
    fn needs(&self) -> impl Iterator<Item = (&str, Option<&SessionKey>)> {
        let report = if let Delivery::Report { to, .. } = &self.delivery { Some(to) } else { None };
        let watched = if let Trigger::Event(watch) = &self.trigger { watch.chat() } else { None };
        let steps = self.steps.iter().filter_map(|step| match step {
            Step::Prompt(prompt) => Some(prompt.to.named()),
            Step::Call(call) => Some((call.thread()?, None)),
            Step::Program(program) => Some((program.thread()?, None)),
            Step::Analysis(analysis) => Some((analysis.thread()?, None)),
            Step::Notify { .. } | Step::Logic(_) => None,
        });
        report.into_iter().chain(watched).map(|target| target.named()).chain(steps)
    }

    /// Why it can't go on, if the user removed a Thread it needs or turned its Assistant off.
    pub(super) fn parted(&self, assistants: &Assistants) -> Option<Barred> {
        let owner = if let Belongs::Assistant(id) = &self.belongs { assistants.off(id) } else { None };
        owner.or_else(|| self.needs().find_map(|(id, session)| assistants.parted(id, session))).map(|reason| Barred { reason, stale: false })
    }

    /// Whether it can't go on without what is leaving.
    fn relies(&self, theirs: &Connection, retiring: &Retiring) -> rusqlite::Result<bool> {
        if matches!((&self.belongs, retiring), (Belongs::Assistant(own), Retiring::Assistant(id)) if own == id) { return Ok(true); }
        for (id, session) in self.needs() {
            let Some(keeper) = keeper(theirs, id, session)? else { continue };
            if match retiring { Retiring::Thread(id) => keeper.thread == *id, Retiring::Assistant(id) => keeper.assistant == *id } { return Ok(true); }
        }
        Ok(false)
    }

    fn dependent(self, db: &Connection, theirs: &Connection, retiring: &Retiring) -> rusqlite::Result<Dependent> {
        let analysed = matches!((&self.steps[0], retiring), (Step::Analysis(_), Retiring::Assistant(_)));
        let effect = match self.latest.as_ref().filter(|_| self.running()) {
            Some(latest) if analysed || pending(db, latest.id)?.is_some_and(|pending| !pending.sent) => Effect::Stops,
            Some(_) => Effect::Finishes,
            None if self.status == Status::Scheduled => Effect::Pauses,
            None => Effect::Stays,
        };
        let approved = matches!(self.status, Status::Scheduled | Status::Paused) && self.approved_at.is_some() && !self.running();
        let elsewhere = Automation { delivery: Delivery::Devices, ..self.clone() };
        let redirectable = approved && matches!(self.delivery, Delivery::Report { .. }) && !elsewhere.relies(theirs, retiring)?;
        Ok(Dependent { label: self.label(), id: self.id, trigger: self.trigger, revision: self.revision, status: self.status, next_due: self.next_due, effect, redirectable })
    }
}

fn preview(db: &Connection, theirs: &Connection, assistants: &Assistants, retiring: &Retiring) -> Result<Preview, Error> {
    let leaving = assistants.leaving(retiring).or_else(refuse)?;
    let losses = assistants.losses(theirs, retiring, &leaving)?;
    let mut automations = Vec::new();
    for automation in select(db, "a.status NOT IN ('finished', 'cancelled') ORDER BY a.next_due IS NULL, a.next_due, a.created", [])? {
        if automation.relies(theirs, retiring)? { automations.push(automation.dependent(db, theirs, retiring)?); }
    }
    let mut preview = Preview { losses, automations, token: String::new() };
    preview.token = files::hash(&serde_json::to_vec(&preview).expect("serialize a preview"));
    Ok(preview)
}

/// Has an approved rule deliver elsewhere, which the user approves by choosing where.
fn redirect(db: &Transaction, automation: &Automation, delivery: &Delivery, epics: &crate::epics::Epics, now: i64) -> rusqlite::Result<()> {
    let revision = revise(db, &automation.id, &automation.trigger, &automation.steps, delivery, automation.grace, now)?;
    approve(db, &automation.id, revision, now)?;
    if automation.status == Status::Scheduled { arm(db, &automation.id, &automation.trigger, epics)?; }
    Ok(())
}

impl Automations {
    async fn losses(&self, retiring: Retiring) -> Result<Preview, Failure> {
        let assistants = Arc::clone(&self.conversations.assistants);
        Ok(self.read(move |db| Ok(assistants.consult(|theirs| preview(db, theirs, &assistants, &retiring)))).await??)
    }

    /// Carries out what the user decided on, or nothing if anything they saw has changed.
    async fn retire(&self, retiring: Retiring, Decision { token, redirects }: Decision) -> Result<(), Failure> {
        let assistants = &self.conversations.assistants;
        let held = assistants.hold_still(&retiring).await.map_err(files::failure)?;
        let leaving = assistants.leaving(&retiring).or_else(refuse)?;
        let mut aimed = Vec::new();
        for (id, to) in redirects {
            let automation = self.read(move |db| super::find(db, &id)).await?.ok_or_else(|| (StatusCode::CONFLICT, CHANGED.to_owned()))?;
            let push = matches!(automation.delivery, Delivery::Report { push: true, .. });
            let delivery = verified(self.conversations.verify(&automation.belongs, Wanted::at(to, push)).await)?;
            aimed.push(Automation { delivery, ..automation });
        }
        let (known, now, epics) = (self.conversations.known().await.map_err(broken)?, self.now(), Arc::clone(&self.epics));
        let host = Arc::clone(assistants);
        let leaving = self.write(move |db| {
            for automation in &aimed { automation.standing(&host, &known).or_else(|barred| refuse(barred.reason))?; }
            let dependents = host.commit(|theirs| {
                let Preview { automations, token: current, .. } = preview(db, theirs, &host, &retiring)?;
                if current != token { return refuse(CHANGED); }
                for automation in &aimed {
                    if !automations.iter().any(|dependent| dependent.id == automation.id && dependent.redirectable) { return refuse(CHANGED); }
                    if automation.relies(theirs, &retiring)? { return refuse("That destination is leaving too. Choose another."); }
                }
                retire(theirs, &retiring, &leaving)?;
                Ok(automations)
            })?;
            for automation in &aimed { redirect(db, automation, &automation.delivery, &epics, now)?; }
            sweep(db, &host, &known, now)?;
            // The user just saw why these are held.
            for dependent in dependents { db.execute("UPDATE automations SET held_unseen = 0 WHERE id = ?", params![dependent.id])?; }
            Ok(leaving)
        }).await?;
        drop(held);
        assistants.part(&leaving).await;
        Ok(())
    }
}

pub async fn removal(State(state): State<AppState>, Param(id): Param<String>) -> Result<Json<Preview>, Failure> {
    state.automations.losses(Retiring::Thread(id)).await.map(Json)
}

pub async fn remove(State(state): State<AppState>, Param(id): Param<String>, Json(decision): Json<Decision>) -> Result<StatusCode, Failure> {
    state.automations.retire(Retiring::Thread(id), decision).await.map(|()| StatusCode::NO_CONTENT)
}

pub async fn turning_off(State(state): State<AppState>, Param(id): Param<String>) -> Result<Json<Preview>, Failure> {
    state.automations.losses(Retiring::Assistant(id)).await.map(Json)
}

pub async fn turn_off(State(state): State<AppState>, Param(id): Param<String>, Json(decision): Json<Decision>) -> Result<StatusCode, Failure> {
    state.automations.retire(Retiring::Assistant(id), decision).await.map(|()| StatusCode::NO_CONTENT)
}

pub async fn turn_on(State(state): State<AppState>, Param(id): Param<String>) -> Result<StatusCode, Failure> {
    let found = state.assistants.turn_on(&id).await.map_err(files::failure)?;
    if found { Ok(StatusCode::NO_CONTENT) } else { Err((StatusCode::NOT_FOUND, "This Assistant is no longer set up.".to_owned())) }
}
