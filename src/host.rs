//! Shell-independent host boundary for `bd-agent`.
//!
//! The host owns Brush execution, raw terminal state, progress spinners,
//! Markdown rendering and read-only host observers. `bd-agent` calls only
//! the narrow methods on [`Host`] and returns typed reviewable proposals.
use crate::Result;
use bd_context::{
    evidence::Page,
    request::{ExternalPacket, Packet},
};
use bd_provider::{
    TurnOutput,
    settings::Endpoint,
    trace::{Call, Capture},
};
use serde_json::Value;
use std::{
    collections::BTreeSet,
    future::Future,
    path::{Path, PathBuf},
    pin::Pin,
};

/// Boxed async future used by [`Host`] trait methods.
pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + 'a>>;

/// Per-operation metadata collected during agent orchestration and local scans.
#[derive(Default)]
pub struct Metrics {
    /// Active payload trace capture when `--trace` is enabled and non-private.
    pub capture: Option<Capture>,
    /// Selected compiled guide identifier, if any.
    pub guide: Option<&'static str>,
    /// How the guide was selected (`explicit`, `match`, `diagnostic`, `pinned_goal`, `follow_up`, `tool`).
    pub guide_route: Option<&'static str>,
    /// Whether a built-in local host inspection ran.
    pub inspection: bool,
    /// Number of distinct inventory sources selected before inference.
    pub inventory_sources: usize,
    /// Validated host review state (patch, command or plan).
    pub review: Option<&'static str>,
    /// Size of the final local chat answer, excluding intermediate tool prose.
    pub answer_bytes: usize,
    /// Total serialized bytes sent to the primary endpoint.
    pub primary_bytes: usize,
    /// Total characters removed or normalized during context cleaning.
    pub sanitized_chars: usize,
    /// Total credential patterns masked in observations or tool outputs.
    pub redacted_tokens: usize,
    /// Separate reasoning bytes received from the primary endpoint.
    pub primary_reasoning_bytes: usize,
    /// Separate reasoning bytes received from the evidence worker.
    pub worker_reasoning_bytes: usize,
    /// Whether the primary hit its output token limit.
    pub output_limit: bool,
    /// Selected local procedure or general planner.
    pub plan_route: Option<&'static str>,
    /// A new planning request followed a reasoning-only cutoff.
    pub plan_retry: bool,
    /// Diagnostic choice ID or a fixed fallback category, never model text.
    pub interpretation: Option<&'static str>,
    /// Number of prior receipts or turns omitted to fit budget.
    pub dropped_receipts: usize,
    /// Evidence worker routing category (`probe`, `research`, `journal`, `small_page`, `diagnostic`).
    pub worker_route: Option<&'static str>,
    /// Serialized bytes sent to the evidence worker.
    pub worker_bytes: usize,
    /// Number of original references or supported notes accepted from the worker.
    pub worker_accepted: usize,
    /// Whether the worker failed and the host used a deterministic local result.
    pub fallback: bool,
    /// Whether bounded session memory or a prior subject was included.
    pub followed: bool,
    /// Total file bytes scanned by `/find` or `/research`.
    pub scanned: Option<u64>,
    /// Total line matches observed in the scan.
    pub matches: u64,
    /// Number of candidate hits retained for ranking or selection.
    pub candidates: usize,
    /// Whether the scan reached EOF without skipped lines.
    pub complete: bool,
}

impl Metrics {
    /// Accumulate sanitization and redaction counts from one prepared packet.
    pub fn account(&mut self, packet: &Packet) {
        self.sanitized_chars += packet.sanitized_chars;
        self.redacted_tokens += packet.redacted_tokens;
    }

    /// Record scan coverage counters from a local evidence page.
    pub fn scan(&mut self, page: &Page) {
        self.scanned = Some(page.scanned);
        self.matches = page.matches;
        self.candidates = page.hits.len();
        self.complete = page.reached_end && page.skipped == 0;
    }
}

/// Streaming UI and trace options passed to [`Host`] transport wrappers.
pub struct ChatOptions<'a> {
    /// Progress spinner stage label.
    pub stage: &'static str,
    /// True when streamed answer prose should be rendered to the terminal.
    pub prose: bool,
    /// Optional per-call trace handle.
    pub trace: Option<&'a mut Call>,
    /// Counter updated with separate reasoning bytes.
    pub reasoning_bytes: &'a mut usize,
}

/// Narrow capability surface supplied by `weft-shell` (or a test double).
///
/// Return transport failures as [`Error::Provider`](crate::Error::Provider), so
/// the agent can recognize an output limit or a server without tools. Report the
/// host's own failures with [`Error::host`](crate::Error::host). Dropping a
/// returned future must stop its work.
pub trait Host: Sync {
    /// Current working directory of the shell.
    fn working_dir(&self) -> BoxFuture<'_, PathBuf>;
    /// Validate that a proposed command is syntactically valid and not a reserved control.
    fn validate_command<'a>(&'a self, command: &'a str) -> BoxFuture<'a, Result<()>>;
    /// Built-in read-only host inspector IDs supported by this host.
    fn inspector_ids(&self) -> &'static [&'static str];
    /// Opt in to deterministic hardware inventory for an explicit local question.
    /// Each returned ID must also appear in the host's inspector registry.
    fn inventory_sources(&self, _question: &str) -> Vec<&'static str> {
        Vec::new()
    }
    /// Opt in to a narrow measurement. Display measured values locally and
    /// return only the projection. One local model can choose a supported note.
    /// Never substitute the full inspector, particularly for journal counts.
    fn diagnostic(
        &self,
        _query: bd_context::skills::Diagnostic,
    ) -> Option<BoxFuture<'_, Result<Value>>> {
        None
    }

    /// Run a read-only built-in host inspector by ID.
    fn inspect<'a>(&'a self, source: &'a str) -> BoxFuture<'a, Result<Value>>;
    /// Rank within an already authorized source. The question is data only.
    fn inspect_for<'a>(
        &'a self,
        source: &'a str,
        _question: &'a str,
    ) -> BoxFuture<'a, Result<Value>> {
        self.inspect(source)
    }
    /// One-line local summary headline for a `boot` journal report.
    fn journal_headline(&self, report: &Value) -> String;
    /// Focus a `boot` journal report onto worker-selected event lines.
    fn journal_focus(&self, report: &mut Value, chosen: Option<&BTreeSet<u64>>);
    /// Scan a local `/research` file query relative to `cwd`.
    fn scan_research<'a>(
        &'a self,
        cwd: &'a Path,
        query: &'a str,
        objective: &'a str,
    ) -> BoxFuture<'a, Result<Page>>;
    /// Attempt a no-model local answer for `/ask` when no model is configured.
    /// Returns `Ok(Some(status))` if handled locally, or `Ok(None)` if a model is required.
    fn local_ask<'a>(
        &'a self,
        question: &'a str,
        metrics: &'a mut Metrics,
    ) -> BoxFuture<'a, Result<Option<String>>>;
    /// Stream a local text-only completion with host progress/Markdown handling.
    fn chat<'a>(
        &'a self,
        endpoint: &'a Endpoint,
        packet: &'a Packet,
        opts: ChatOptions<'a>,
    ) -> BoxFuture<'a, Result<String>>;
    /// Stream a sealed external HTTPS completion with host progress/Markdown handling.
    fn chat_external<'a>(
        &'a self,
        endpoint: &'a Endpoint,
        packet: &'a ExternalPacket,
        opts: ChatOptions<'a>,
    ) -> BoxFuture<'a, Result<String>>;
    /// Stream a local tool-enabled completion with host progress/Markdown handling.
    fn chat_tools<'a>(
        &'a self,
        endpoint: &'a Endpoint,
        packet: &'a Packet,
        opts: ChatOptions<'a>,
    ) -> BoxFuture<'a, Result<TurnOutput>>;
    /// Render a complete answer after a tool-capable round has been validated.
    fn answer(&self, text: &str) -> Result<()> {
        self.line(text)
    }
    /// Emit a styled heading line.
    fn heading(&self, text: &str) -> Result<()>;
    /// Emit a sanitized plain text line.
    fn line(&self, text: &str) -> Result<()>;
}
