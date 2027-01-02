//! Local chat loop. Task focus is scoped to one question and its tool rounds.
use super::{
    Assistant, ChatOptions, Host, MAX_TOOL_ROUNDS, MAX_TOTAL_TOOLS, MAX_TURNS, PendingPatch, Prose,
    Reply, prompt, routing, tools,
};
use crate::grounding::Grounding;
use crate::{Error, Result, error::require};
use bd_context::request::{ChatRequest, Turn, TurnRole};
use bd_praxis::Task;
use bd_provider::trace::Role;
use serde_json::{Value, json};

impl Assistant {
    pub(super) async fn ask_model(
        &mut self,
        host: &impl Host,
        request: &str,
        task: Option<&Task>,
    ) -> Result<Reply> {
        let started = std::time::Instant::now();
        let Grounding {
            question,
            guide,
            observations,
            inventory,
            focused,
            diagnostic,
            remember,
        } = self.ground(host, request, task.is_some()).await?;
        if let Some(query) = diagnostic {
            return self
                .interpret(host, query, question, &observations[0])
                .await;
        }
        let defs = routing::offered(question, host.inspector_ids(), focused, task.is_some());
        let mut inspections =
            tools::Inspections::new(&observations, &mut self.worker, self.profile.worker());
        let mut tool_messages: Vec<Value> = Vec::new();
        let mut use_tools = true;
        let mut total_calls = 0usize;
        let mut proposed: Option<String> = None;
        let mut pending_patch: Option<PendingPatch> = None;
        let mut final_text = String::new();

        for round in 0..MAX_TOOL_ROUNDS {
            let allow_this_round =
                use_tools && round + 1 < MAX_TOOL_ROUNDS && total_calls < MAX_TOTAL_TOOLS;
            let endpoint = self.profile.primary().clone();
            let history = if task.is_none() && !focused {
                self.turns.as_slice()
            } else {
                &[]
            };
            let mut offered = if allow_this_round {
                defs.as_slice()
            } else {
                &[]
            };
            let compact = routing::compact(&defs, question);
            let packet = loop {
                let system = prompt::ask_instructions(
                    guide,
                    &endpoint.model,
                    !offered.is_empty(),
                    !observations.is_empty() || !tool_messages.is_empty(),
                    task.is_some(),
                );
                let req = ChatRequest {
                    model: &endpoint.model,
                    system: &system,
                    history,
                    question,
                    observations: &observations,
                    tool_messages: &tool_messages,
                    tools: (!offered.is_empty()).then_some(offered),
                    task,
                };
                match endpoint.budget.build_chat(&req) {
                    Ok(packet) => break packet,
                    // Only an oversized request can fit with fewer tools.
                    Err(bd_context::Error::OverBudget) if offered.len() > compact.len() => {
                        offered = &compact
                    }
                    Err(bd_context::Error::OverBudget) if !offered.is_empty() => offered = &[],
                    Err(error) => return Err(Error::Context(error)),
                }
            };
            self.metrics.primary_bytes += packet.body.len();
            self.metrics.dropped_receipts = packet.dropped;
            self.metrics.sanitized_chars += packet.sanitized_chars;
            self.metrics.redacted_tokens += packet.redacted_tokens;
            if !history.is_empty() && packet.dropped < history.len() {
                self.metrics.followed = true;
            }
            let history_label = if history.is_empty() {
                "0 turns".to_owned()
            } else {
                let kept = history.len().saturating_sub(packet.dropped) / 2;
                format!("{kept} turns")
            };
            self.stats = format!(
                "{} / {} wire bytes · {} output tokens · guide {} · {history_label} · {} dropped",
                packet.body.len(),
                endpoint.budget.input_limit(),
                endpoint.budget.output_tokens,
                self.metrics.guide.unwrap_or("model"),
                packet.dropped
            );
            self.last_packet =
                format!("\n{} · {} tools offered", packet.breakdown(), offered.len());
            if round == 0 {
                host.heading(&format!("{} · Ctrl+C cancel", endpoint.model))?;
            }
            let trace = self
                .metrics
                .capture
                .as_mut()
                .and_then(|c| c.begin(Role::Primary, &endpoint, &packet.body));
            let turn = match host
                .chat_tools(
                    &endpoint,
                    &packet,
                    ChatOptions {
                        stage: if proposed.is_some() || pending_patch.is_some() {
                            "Summarizing proposal"
                        } else if !tool_messages.is_empty() {
                            "Reviewing evidence"
                        } else {
                            "Waiting for answer"
                        },
                        // Content can precede a late tool delta. Hold it until
                        // the provider has closed this round without calls.
                        prose: offered.is_empty(),
                        trace,
                        reasoning_bytes: &mut self.metrics.primary_reasoning_bytes,
                    },
                )
                .await
            {
                Ok(turn) => turn,
                Err(error) => {
                    if error.output_limit().is_some() {
                        self.metrics.output_limit = true;
                    }
                    // If the local server rejected the `tools` parameter on round 0, retry once cleanly without tools.
                    if !offered.is_empty()
                        && round == 0
                        && tool_messages.is_empty()
                        && error.rejects_parameters()
                    {
                        use_tools = false;
                        continue;
                    }
                    return Err(error);
                }
            };
            if turn.tool_calls.is_empty() {
                final_text = Prose::clean(&turn.text);
                require!(
                    Answer,
                    !bd_context::clean_text(&final_text, None)
                        .0
                        .trim()
                        .is_empty(),
                    "model returned no final answer"
                );
                self.metrics.answer_bytes = final_text.len();
                if offered.is_empty() {
                    host.line("")?;
                } else {
                    host.answer(&final_text)?;
                }
                break;
            }
            require!(
                Answer,
                turn.tool_calls
                    .iter()
                    .all(|c| offered.iter().any(|def| def["function"]["name"] == c.name)),
                "model requested a tool outside this round's advertised set"
            );
            let wire_calls: Vec<Value> = turn
                .tool_calls
                .iter()
                .map(|c| {
                    json!({
                        "id": c.id,
                        "type": "function",
                        "function": {"name": c.name, "arguments": c.arguments}
                    })
                })
                .collect();
            tool_messages.push(json!({
                "role": "assistant",
                // An unfinished hypothesis is neither evidence nor an answer.
                "content": "",
                "tool_calls": wire_calls
            }));
            for call in &turn.tool_calls {
                if proposed.is_some() || pending_patch.is_some() {
                    tool_messages.push(json!({
                        "role":"tool", "tool_call_id":call.id,
                        "content":json!({"error":"one proposal already pending review"}).to_string()
                    }));
                    continue;
                }
                if total_calls >= MAX_TOTAL_TOOLS {
                    tool_messages.push(json!({
                        "role": "tool",
                        "tool_call_id": call.id,
                        "content": json!({"error": "tool call limit reached for this turn"}).to_string()
                    }));
                    continue;
                }
                total_calls += 1;
                let outcome = tools::execute(
                    host,
                    call,
                    question,
                    &endpoint.model,
                    &mut inspections,
                    &mut self.metrics,
                )
                .await;
                if let Some(cmd) = outcome.proposed {
                    proposed = Some(cmd);
                }
                if let Some(patch) = outcome.patch {
                    pending_patch = Some(patch);
                }
                tool_messages.push(json!({
                    "role": "tool",
                    "tool_call_id": call.id,
                    "content": outcome.payload.to_string()
                }));
            }
            // A validated offer is immutable for this request. Only prose
            // summarizing the outstanding review is still needed.
            use_tools = proposed.is_none() && pending_patch.is_none();
        }

        require!(
            Answer,
            !final_text.trim().is_empty(),
            "tool rounds ended without a final answer"
        );
        self.inventory = inventory;
        let elapsed_ms = started.elapsed().as_millis();
        let bps = final_text
            .len()
            .saturating_mul(1000)
            .checked_div(usize::try_from(elapsed_ms).unwrap_or(1).max(1))
            .unwrap_or(0);
        self.last_packet.push_str(&format!(
            "\nAnswer · {} B · {} ms · {} B/s · {} tool calls",
            final_text.len(),
            elapsed_ms,
            bps,
            total_calls
        ));
        if remember {
            self.turns.push(Turn {
                role: TurnRole::User,
                content: question.to_owned(),
            });
            self.turns.push(Turn {
                role: TurnRole::Assistant,
                content: final_text,
            });
            if self.turns.len() > MAX_TURNS {
                let excess = self.turns.len() - MAX_TURNS;
                self.turns.drain(..excess);
            }
        }
        if let Some(patch) = pending_patch {
            return Ok(Reply::Patch(patch));
        }
        if let Some(command) = proposed {
            return Ok(Reply::Proposal(command));
        }
        Ok(Reply::Answer)
    }
}
