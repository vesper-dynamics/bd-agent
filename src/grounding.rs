//! Prepare observations authorized by the current human question. Keep
//! previous data, model prose and automatic tool choices out of this phase.
use crate::{Assistant, Host, Result, error::require, prompt, routing};
use bd_context::skills::{self, Skill};
use serde_json::{Value, json};

pub(super) struct Grounding<'a> {
    pub question: &'a str,
    pub guide: Option<&'static Skill>,
    pub observations: Vec<Value>,
    pub inventory: Vec<&'static str>,
    pub diagnostic: Option<skills::Diagnostic>,
    pub focused: bool,
    pub remember: bool,
}

impl Assistant {
    pub(super) async fn ground<'a>(
        &mut self,
        host: &impl Host,
        request: &'a str,
        task: bool,
    ) -> Result<Grounding<'a>> {
        let mut observations = Vec::new();
        let mut question = request;
        let prior = std::mem::take(&mut self.inventory);
        let explicit = prompt::explicit_guide(request)?;
        let mut guide = explicit.map(|(s, q)| {
            question = q;
            s
        });
        let supported = host.inspector_ids();
        // Only the last successful, human-scoped inventory may be refreshed.
        // A cancelled round or unrelated question expires the subject.
        let mut inventory = Vec::new();
        if !task && guide.is_none() {
            // Check the source grant before asking the host for its narrow
            // collector. These projections never enter hardware refresh state.
            if let Some(query) = skills::Diagnostic::from_question(question)
                && supported.contains(&query.source())
                && let Some(read) = host.diagnostic(query)
            {
                let source = query.source();
                self.metrics.guide = Some(source);
                self.metrics.guide_route = Some("diagnostic");
                self.metrics.inspection = true;
                host.heading(&format!("Inspecting {source}"))?;
                let observation = match read.await {
                    Ok(data) => json!({"source":source, "data":data}),
                    // Keep local I/O errors, which can include paths, off the wire.
                    Err(_) => json!({"source":source, "unavailable":true}),
                };
                return Ok(Grounding {
                    question,
                    guide: skills::named(source),
                    observations: vec![observation],
                    diagnostic: Some(query),
                    focused: true,
                    // A process name or volatile measurement should not become
                    // evidence for a later question through an old answer.
                    remember: false,
                    inventory,
                });
            }

            let refresh = skills::refresh_inventory(question, &prior);
            inventory = if refresh {
                prior
            } else {
                host.inventory_sources(question)
            };
            require!(
                Request,
                inventory.len() <= 3
                    && inventory
                        .iter()
                        .all(|id| matches!(*id, "cpu" | "memory" | "graphics")
                            && supported.contains(id)),
                "host cannot supply the requested inventory"
            );
            if !inventory.is_empty() {
                let id = if inventory.len() == 1 {
                    inventory[0]
                } else {
                    "hardware"
                };
                guide = skills::named(id);
                self.metrics.guide = Some(id);
                self.metrics.guide_route = Some(if refresh { "follow_up" } else { "match" });
                self.metrics.followed = refresh;
                self.metrics.inspection = true;
                self.metrics.inventory_sources = inventory.len();
                for source in &inventory {
                    host.heading(&format!("Inspecting {source}"))?;
                    let data = host
                        .inspect_for(source, question)
                        .await
                        .unwrap_or_else(|e| json!({"source":source,"unavailable":e.to_string()}));
                    observations.push(data);
                }
            }
        }
        let basename = !task && guide.is_none() && routing::asks_basename(question);
        if basename {
            host.heading("Checking directory name")?;
            let cwd = host.working_dir().await;
            let name = if cwd == std::path::Path::new("/") {
                Some("/")
            } else {
                cwd.file_name().and_then(|n| n.to_str())
            };
            observations.push(json!({"source":"shell_context", "basename":name}));
        }

        if let Some((skill, _)) = explicit {
            self.metrics.guide = Some(skill.id);
            self.metrics.guide_route = Some("explicit");
            if supported.contains(&skill.id) {
                if !task && matches!(skill.id, "graphics" | "cpu" | "memory") {
                    inventory.push(skill.id);
                }
                self.metrics.inspection = true;
                host.heading(&format!("Inspecting {}", skill.id))?;
                let mut data = host
                    .inspect_for(skill.id, question)
                    .await
                    .unwrap_or_else(|e| json!({"source": skill.id, "unavailable": e.to_string()}));
                if skill.id == "boot"
                    && let Some(report) = data.get_mut("data")
                {
                    host.line(&host.journal_headline(report))?;
                    self.worker
                        .journal(
                            host,
                            self.profile.worker(),
                            report,
                            question,
                            &mut self.metrics,
                        )
                        .await?;
                }
                observations.push(data);
            }
        }

        Ok(Grounding {
            question,
            guide,
            observations,
            diagnostic: None,
            remember: !task,
            focused: basename || (explicit.is_none() && !inventory.is_empty()),
            inventory,
        })
    }
}
