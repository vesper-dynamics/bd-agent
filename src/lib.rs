//! Model orchestration, loopback tool calling, reviewed file patches and
//! evidence selection for Weft.
//!
//! [`Assistant`] holds one session and runs each request through a [`Host`],
//! which owns observers, display and transport. Every proposed command, patch
//! or plan comes back as a typed [`Reply`] for a person to review. This crate
//! cannot execute commands or reach a terminal.
//!
//! | Item | Purpose |
//! | --- | --- |
//! | [`Assistant`] | Session state and the operations on it |
//! | [`Purpose`] | What a request is for, and so which reply it accepts |
//! | [`Host`] | Capabilities the embedding program supplies |
//! | [`Reply`], [`PendingPatch`] | Results that await review |
//! | [`Metrics`] | Counters for one operation |
//! | [`Error`] | Why there is no reply |
//!
//! Dropping an operation's future cancels it. The transport stops, and so does
//! a Git process started by a tool. Nothing continues in the background.
#![forbid(unsafe_code)]
#![deny(missing_docs)]

mod chat;
mod error;
mod grounding;
mod host;
mod interpretation;
mod patch;
mod planning;
mod project;
mod prompt;
mod prose;
mod purpose;
mod recipe;
mod reply;
mod routing;
mod send;
mod session;
mod tools;
mod worker;
mod workspace;

use bd_context::request::{Request, Turn};
use bd_praxis::Task;
use bd_provider::settings::Profile;
use error::require;
pub use error::{Error, Result};
pub use host::{BoxFuture, ChatOptions, Host, Metrics};
pub use patch::PendingPatch;
pub use prompt::{adapt_request, preview_data};
pub use prose::Prose;
pub use purpose::Purpose;
pub use reply::Reply;
use serde_json::Value;
use worker::Worker;

const MAX_TURNS: usize = 8;
const MAX_TOOL_ROUNDS: usize = 3;
const MAX_TOTAL_TOOLS: usize = 12;

/// One session: provider profile, bounded question memory, evidence worker and
/// the report of the last operation.
#[derive(Default)]
pub struct Assistant {
    metrics: Metrics,
    profile: Profile,
    /// Summary of the last operation.
    stats: String,
    /// Wire breakdown and latency of the last primary request.
    last_packet: String,
    worker: Worker,
    turns: Vec<Turn>,
    inventory: Vec<&'static str>,
}

impl Assistant {
    async fn research(&mut self, host: &impl Host, args: &str) -> Result<Value> {
        let (query, objective) = args
            .split_once(" -- ")
            .ok_or_else(|| Error::Request("expected MODE PATH PATTERN -- QUESTION".into()))?;
        require!(
            Request,
            !objective.trim().is_empty(),
            "missing research question"
        );
        let cwd = host.working_dir().await;
        let page = host.scan_research(&cwd, query, objective).await?;
        self.metrics.scan(&page);
        require!(
            Request,
            page.matches > 0,
            "no observed matches in {} bytes ({} skipped lines)",
            page.scanned,
            page.skipped
        );
        self.worker
            .research(
                host,
                self.profile.worker(),
                &page,
                objective,
                &mut self.metrics,
            )
            .await
    }

    /// Send a request and the local context it needs to the loopback provider.
    ///
    /// `task` is the plan that the request revises or asks about. Refused when
    /// the active provider is external. See [`Assistant::external`].
    pub async fn ask(
        &mut self,
        host: &impl Host,
        purpose: Purpose,
        request: &str,
        task: Option<&Task>,
    ) -> Result<Reply> {
        require!(
            Request,
            !self.profile.primary().is_external(),
            "local context requires a loopback provider"
        );
        prompt::validate(request)?;
        // Gather narrow evidence only on the loopback path.
        if purpose == Purpose::Ask && !self.profile.primary().model.is_empty() {
            return self.ask_model(host, request, task).await;
        }
        if purpose == Purpose::Ask {
            if task.is_some() {
                self.require_model()?;
            }
            if let Some(answer) = prompt::session_fact(request, &self.profile.primary().model) {
                host.line(&answer)?;
                self.stats = "local session identity · 0 wire bytes".into();
                return Ok(Reply::Answer);
            }
            if let Some(status) = host.local_ask(request, &mut self.metrics).await? {
                self.stats = status;
                return Ok(Reply::Answer);
            }
        }
        let mut observations = Vec::new();
        let mut question = request;
        if purpose == Purpose::Research {
            // Avoid scanning a file for an unavailable model.
            self.require_model()?;
            observations.push(self.research(host, request).await?);
            question = request
                .split_once(" -- ")
                .ok_or_else(|| Error::Request("missing question".into()))?
                .1;
        }
        let guide = prompt::guide(purpose, request, task)?;
        if let Some(skill) = guide {
            self.metrics.guide = Some(skill.id);
            self.metrics.guide_route = Some(if request.starts_with('@') {
                "explicit"
            } else if task.is_some_and(|t| t.goal().starts_with('@')) {
                "pinned_goal"
            } else {
                "match"
            });
        }
        self.require_model()?;
        if purpose == Purpose::Plan && task.is_none() {
            return self.plan(host, question, guide).await;
        }
        let selected = guide.map_or("none", |skill| skill.id);
        let endpoint = self.profile.primary();
        let system =
            prompt::instructions(purpose, guide, !observations.is_empty(), &endpoint.model);
        let budget = endpoint.budget;
        let packet = budget.build(&Request {
            model: &endpoint.model,
            system: &system,
            question,
            task,
            observations: &observations,
        })?;
        self.send(host, purpose, packet, selected, "no history")
            .await
    }
}
