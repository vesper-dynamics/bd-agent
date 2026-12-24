//! Model orchestration, loopback tool calling, reviewed file patches and
//! evidence selection for Weft.
//!
//! This crate has no access to Brush execution, terminal raw mode or
//! `SubmittedLine`. Every proposed command, patch or plan is returned as a
//! typed [`Reply`] for explicit human review.
#![forbid(unsafe_code)]
#![deny(missing_docs)]

mod chat;
mod grounding;
pub mod host;
mod interpretation;
pub mod patch;
mod planning;
mod project;
pub mod prompt;
mod prose;
mod recipe;
mod reply;
mod routing;
mod send;
mod tools;
pub mod worker;
mod workspace;

use anyhow::{Context, Result, ensure};
use bd_context::{context::Turn, praxis::Task};
use bd_provider::settings::Profile;
pub use host::{BoxFuture, ChatOptions, Host, Metrics};
pub use patch::PendingPatch;
pub use prompt::{adapt_request, explicit_guide, preview, preview_data};
pub use prose::Prose;
pub use reply::Reply;
use serde_json::Value;
pub use worker::Worker;

const MAX_TURNS: usize = 8;
const MAX_TOOL_ROUNDS: usize = 3;
const MAX_TOTAL_TOOLS: usize = 12;

/// Session-scoped AI coordinator managing profile, worker, bounded `/ask`
/// memory and per-operation diagnostics.
#[derive(Default)]
pub struct Assistant {
    /// Telemetry and optional trace capture for the current operation.
    pub metrics: Metrics,
    /// Active provider catalog and limits.
    pub profile: Profile,
    /// Human-readable status summary from the last operation.
    pub stats: String,
    /// Detailed wire breakdown and latency summary of the last primary request.
    pub last_packet: String,
    /// Optional loopback evidence worker state.
    pub worker: Worker,
    turns: Vec<Turn>,
    inventory: Vec<&'static str>,
}

impl Assistant {
    /// Clear bounded `/ask` session memory.
    pub fn forget(&mut self) {
        self.turns.clear();
        self.inventory.clear();
    }

    /// Format the `/status` multi-line model, budget, session memory and worker report.
    pub fn status(&self) -> String {
        let p = &self.profile.primary;
        let worker = if p.external() {
            "CLOUD · explicit text only · worker paused".into()
        } else {
            self.worker.status(self.profile.worker.as_ref())
        };
        let model = if p.model.is_empty() {
            "No model selected"
        } else {
            p.model.as_str()
        };
        let last = if self.stats.is_empty() && p.model.is_empty() {
            "use /model NAME or /help model"
        } else if self.stats.is_empty() {
            "ready"
        } else {
            &self.stats
        };
        let effort = p.budget.reasoning_effort.map_or("default", |e| e.as_str());
        let memory = if self.turns.is_empty() {
            "0 turns".to_owned()
        } else {
            format!("{} exchanges", self.turns.len() / 2)
        };
        format!(
            "{model} · {}\n{} output tokens · reasoning_effort {effort}\nContext  {} tokens · {} input bytes\nSession memory  {memory} · /forget to clear\n{worker}\n{last}{}",
            p.destination.url(),
            p.budget.output_tokens,
            p.budget.context_tokens,
            p.budget.input_limit(),
            self.last_packet
        )
    }

    fn require_model(&self) -> Result<()> {
        ensure!(
            !self.profile.primary.model.is_empty(),
            "No model selected · use /model NAME or /help model"
        );
        Ok(())
    }

    async fn research(&mut self, host: &impl Host, args: &str) -> Result<Value> {
        let (query, objective) = args
            .split_once(" -- ")
            .context("expected MODE PATH PATTERN -- QUESTION")?;
        ensure!(!objective.trim().is_empty(), "missing research question");
        let cwd = host.working_dir().await;
        let page = host.scan_research(&cwd, query, objective).await?;
        self.metrics.scan(&page);
        ensure!(
            page.matches > 0,
            "no observed matches in {} bytes ({} skipped lines)",
            page.scanned,
            page.skipped
        );
        self.worker
            .research(
                host,
                self.profile.worker.as_ref(),
                &page,
                objective,
                &mut self.metrics,
            )
            .await
    }

    /// Run a local loopback request (`/ask`, `/edit`, `/plan`, `/adapt`, `/explain`, `/research`, `/selection`).
    pub async fn ask(
        &mut self,
        host: &impl Host,
        kind: &str,
        request: &str,
        task: Option<&Task>,
    ) -> Result<Reply> {
        ensure!(
            !self.profile.primary.external(),
            "local context requires a loopback provider"
        );
        prompt::validate(request)?;
        // Gather narrow evidence only on the loopback path.
        if kind == "/ask" && !self.profile.primary.model.is_empty() {
            return self.ask_model(host, request, task).await;
        }
        if kind == "/ask" {
            if task.is_some() {
                self.require_model()?;
            }
            if let Some(answer) = prompt::session_fact(request, &self.profile.primary.model) {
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
        if kind == "/research" {
            // Avoid scanning a file for an unavailable model.
            self.require_model()?;
            observations.push(self.research(host, request).await?);
            question = request.split_once(" -- ").context("missing question")?.1;
        }
        let guide = prompt::guide(kind, request, task)?;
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
        if kind == "/plan" && task.is_none() {
            return self.plan(host, question, guide).await;
        }
        let selected = guide.map_or("none", |skill| skill.id);
        let endpoint = &self.profile.primary;
        let system = prompt::instructions(kind, guide, !observations.is_empty(), &endpoint.model);
        let budget = endpoint.budget;
        let packet = budget
            .build(&endpoint.model, &system, question, task, &observations)
            .map_err(anyhow::Error::msg)?;
        self.send(host, kind, packet, selected, "no history").await
    }
}
