//! Extensible tool registry for local `/ask` sessions. Read-only observers run
//! with fixed arguments and sanitized output; command and patch proposals stay
//! strictly queued for explicit human review.
mod schema;
use crate::{Host, Metrics, PendingPatch, patch, worker::Worker, workspace};
use bd_context::skills;
use bd_provider::{ToolCall, settings::Endpoint};
pub(crate) use schema::definitions;
use serde::Deserialize;
use serde_json::{Value, json};

pub(crate) struct Outcome {
    pub payload: Value,
    pub proposed: Option<String>,
    pub patch: Option<PendingPatch>,
}

/// Track only successful reads within this question. Keep the original
/// protocol message as evidence and never copy its potentially large payload.
pub(crate) struct Inspections<'a> {
    observed: std::collections::BTreeSet<String>,
    worker: &'a mut Worker,
    endpoint: Option<&'a Endpoint>,
}

impl<'a> Inspections<'a> {
    pub(crate) fn new(
        initial: &[Value],
        worker: &'a mut Worker,
        endpoint: Option<&'a Endpoint>,
    ) -> Self {
        let observed = initial
            .iter()
            .filter(|v| v.get("unavailable").is_none() && !v["data"].is_null())
            .filter_map(|v| v["source"].as_str().map(str::to_owned))
            .collect();
        Self {
            observed,
            worker,
            endpoint,
        }
    }
}

pub(crate) async fn execute(
    host: &impl Host,
    call: &ToolCall,
    question: &str,
    model: &str,
    inspections: &mut Inspections<'_>,
    metrics: &mut Metrics,
) -> Outcome {
    // Zero-argument tools must reject extra keys just like typed tools.
    // A misspelled option is never silently interpreted as access to cwd.
    if matches!(call.name.as_str(), "shell_context" | "git_status")
        && !matches!(serde_json::from_str::<Value>(&call.arguments), Ok(Value::Object(m)) if m.is_empty())
    {
        return Outcome {
            payload: json!({"error":"this tool takes an empty JSON object"}),
            proposed: None,
            patch: None,
        };
    }

    match call.name.as_str() {
        "inspect_host" => run_inspect(host, &call.arguments, question, inspections, metrics).await,
        "read_guide" => run_guide(host, &call.arguments),
        "shell_context" => run_context(host, model).await,
        "read_file" => {
            let cwd = host.working_dir().await;
            Outcome {
                payload: workspace::run_read_file(&cwd, &call.arguments, |h| {
                    let _ = host.heading(h);
                }),
                proposed: None,
                patch: None,
            }
        }
        "search_files" => {
            let cwd = host.working_dir().await;
            Outcome {
                payload: workspace::run_search_files(&cwd, &call.arguments, |h| {
                    let _ = host.heading(h);
                }),
                proposed: None,
                patch: None,
            }
        }
        "git_status" => {
            let cwd = host.working_dir().await;
            Outcome {
                payload: workspace::run_git_status(&cwd, |h| {
                    let _ = host.heading(h);
                })
                .await,
                proposed: None,
                patch: None,
            }
        }
        "git_diff" => {
            let cwd = host.working_dir().await;
            Outcome {
                payload: workspace::run_git_diff(&cwd, &call.arguments, |h| {
                    let _ = host.heading(h);
                })
                .await,
                proposed: None,
                patch: None,
            }
        }
        "propose_patch" => {
            let cwd = host.working_dir().await;
            let (payload, patch) = patch::prepare(&cwd, &call.arguments);
            Outcome {
                payload,
                proposed: None,
                patch,
            }
        }
        "propose_command" => run_propose(host, &call.arguments).await,
        other => Outcome {
            payload: json!({"error": format!("unknown tool: {other}")}),
            proposed: None,
            patch: None,
        },
    }
}

async fn run_inspect(
    host: &impl Host,
    raw_args: &str,
    question: &str,
    inspections: &mut Inspections<'_>,
    metrics: &mut Metrics,
) -> Outcome {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Args {
        source: String,
    }
    let Ok(Args { source }) = serde_json::from_str(raw_args) else {
        return Outcome {
            payload: json!({"error": "expected {\"source\": \"<inspector>\"}"}),
            proposed: None,
            patch: None,
        };
    };
    let supported = host.inspector_ids();
    let Some(skill) = skills::named(&source).filter(|s| supported.contains(&s.id)) else {
        return Outcome {
            payload: json!({"error": "unsupported inspector, select a source from the offered enum"}),
            proposed: None,
            patch: None,
        };
    };
    if inspections.observed.contains(skill.id) {
        return Outcome {
            payload: json!({"source":skill.id, "already_observed":true,
                "note":"Use the earlier observation in this question."}),
            proposed: None,
            patch: None,
        };
    }
    metrics.inspection = true;
    metrics.guide = Some(skill.id);
    metrics.guide_route = Some("tool");
    let _ = host.heading(&format!("Inspecting {}", skill.id));
    let mut data = host
        .inspect_for(skill.id, question)
        .await
        .unwrap_or_else(|e| json!({"source": skill.id, "unavailable": e.to_string()}));
    if data.get("unavailable").is_none() && !data["data"].is_null() {
        inspections.observed.insert(source);
    }
    if skill.id == "boot"
        && let Some(report) = data.get_mut("data")
    {
        let _ = host.line(&host.journal_headline(report));
        let _ = inspections
            .worker
            .journal(host, inspections.endpoint, report, question, metrics)
            .await;
    }
    Outcome {
        payload: json!({
            "source": skill.id,
            "guide": skill.guide.trim(),
            "observation": data
        }),
        proposed: None,
        patch: None,
    }
}

fn run_guide(host: &impl Host, raw_args: &str) -> Outcome {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Args {
        id: String,
    }
    let Ok(Args { id }) = serde_json::from_str(raw_args) else {
        return Outcome {
            payload: json!({"error": "expected {\"id\": \"<guide>\"}"}),
            proposed: None,
            patch: None,
        };
    };
    match skills::named(&id) {
        Some(skill) => {
            let _ = host.heading(&format!("Reading guide {}", skill.id));
            Outcome {
                payload: json!({"id": skill.id, "summary": skill.summary, "guide": skill.guide.trim()}),
                proposed: None,
                patch: None,
            }
        }
        None => Outcome {
            payload: json!({"error": format!("unknown guide: {id}")}),
            proposed: None,
            patch: None,
        },
    }
}

async fn run_context(host: &impl Host, model: &str) -> Outcome {
    let _ = host.heading("Checking shell context");
    let cwd = host.working_dir().await.to_string_lossy().into_owned();
    Outcome {
        payload: json!({
            "shell": "Weft on Linux, using Brush in Bash mode",
            "cwd": cwd,
            "model": model
        }),
        proposed: None,
        patch: None,
    }
}

async fn run_propose(host: &impl Host, raw_args: &str) -> Outcome {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Args {
        command: String,
        summary: String,
    }
    let Ok(Args { command, summary }) = serde_json::from_str(raw_args) else {
        return Outcome {
            payload: json!({"error": "expected {\"command\": \"...\", \"summary\": \"...\"}"}),
            proposed: None,
            patch: None,
        };
    };
    match host.validate_command(&command).await {
        Ok(()) => Outcome {
            payload: json!({
                "status": "queued_for_review",
                "summary": summary,
                "note": "Command validated and offered to the user for Ctrl+X staging. Do not claim it has run."
            }),
            proposed: Some(command),
            patch: None,
        },
        Err(err) => Outcome {
            payload: json!({"error": format!("command rejected: {err}")}),
            proposed: None,
            patch: None,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unavailable_inspectors_are_not_advertised() {
        for ids in [&[][..], &["unknown"][..]] {
            assert!(
                definitions(ids)
                    .iter()
                    .all(|tool| tool["function"]["name"] != "inspect_host")
            );
        }
    }

    #[test]
    fn tool_definitions_cover_every_supported_inspector() {
        let defs = definitions(&["memory", "processes"]);
        assert_eq!(defs.len(), 9);
        let enum_list = defs[0]["function"]["parameters"]["properties"]["source"]["enum"]
            .as_array()
            .unwrap();
        assert!(enum_list.iter().any(|v| v == "memory"));
        assert!(enum_list.iter().any(|v| v == "processes"));
        assert!(!enum_list.iter().any(|v| v == "project"));
    }
}
