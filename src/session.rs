//! Session state that a host can read or change between operations.
use crate::{Assistant, Error, Metrics, Result, Worker};
use bd_provider::settings::{Profile, is_valid_model};

impl Assistant {
    /// Start a session with a provider profile.
    pub fn new(profile: Profile) -> Self {
        Self {
            profile,
            ..Self::default()
        }
    }

    /// Provider catalog and limits.
    pub fn profile(&self) -> &Profile {
        &self.profile
    }

    /// Replace the provider profile. Question memory stays, so also call
    /// [`reset`](Self::reset) when a different provider becomes active.
    pub fn set_profile(&mut self, profile: Profile) {
        self.profile = profile;
    }

    /// Change the active provider's model. This clears question memory and the
    /// last report. The worker is unaffected.
    pub fn select_model(&mut self, name: &str) -> Result<()> {
        if !is_valid_model(name) {
            return Err(Error::Request("invalid model name".into()));
        }
        self.profile.set_model(name)?;
        self.forget();
        self.clear_report();
        Ok(())
    }

    /// Forget everything except the provider profile and current metrics:
    /// question memory, the worker's state and permission, and the last report.
    pub fn reset(&mut self) {
        self.forget();
        self.worker = Worker::default();
        self.clear_report();
    }

    fn clear_report(&mut self) {
        self.stats.clear();
        self.last_packet.clear();
    }

    /// Show this text in place of the last operation's summary in
    /// [`status`](Self::status).
    pub fn set_summary(&mut self, text: impl Into<String>) {
        self.stats = text.into();
    }

    /// Counters for the current operation.
    pub fn metrics(&self) -> &Metrics {
        &self.metrics
    }

    /// Counters for the current operation, for work that the host does itself.
    pub fn metrics_mut(&mut self) -> &mut Metrics {
        &mut self.metrics
    }

    /// Finish the current operation: take its counters and add the reasoning
    /// totals to the report.
    pub fn take_metrics(&mut self) -> Metrics {
        let metrics = std::mem::take(&mut self.metrics);
        // Worker probes do not replace the last chat packet.
        if metrics.primary_bytes > 0 || metrics.worker_route == Some("diagnostic") {
            self.last_packet.push_str(&format!(
                "\nReasoning bytes · primary {} · worker {}",
                metrics.primary_reasoning_bytes, metrics.worker_reasoning_bytes
            ));
        }
        metrics
    }

    /// Whether the worker may select from boot journal groups.
    pub fn allows_journal(&self) -> bool {
        self.worker.journal_enabled
    }

    /// Let the worker select from boot journal groups for this session, or stop
    /// that. Permission requires a local provider and a configured worker.
    /// Without both it stays off, and the result says whether it is on.
    pub fn set_allows_journal(&mut self, allow: bool) -> bool {
        self.worker.journal_enabled =
            allow && !self.profile.primary().is_external() && self.profile.worker().is_some();
        self.worker.journal_enabled
    }

    /// Describe the worker: model, port, last result and journal permission.
    pub fn worker_status(&self) -> String {
        self.worker.status(self.profile.worker())
    }

    /// Clear question memory. The provider, worker and last report stay.
    pub fn forget(&mut self) {
        self.turns.clear();
        self.inventory.clear();
    }

    /// Format the `/status` multi-line model, budget, session memory and worker report.
    pub fn status(&self) -> String {
        let p = &self.profile.primary();
        let worker = if p.is_external() {
            "CLOUD · explicit text only · worker paused".into()
        } else {
            self.worker.status(self.profile.worker())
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

    pub(crate) fn require_model(&self) -> Result<()> {
        if self.profile.primary().model.is_empty() {
            return Err(Error::NoModel);
        }
        Ok(())
    }
}
