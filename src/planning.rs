//! One fresh plan, with an optional bounded retry. Reasoning and incomplete
//! output stay out of the next request and can never reach the plan decoder.
use crate::{
    Assistant, Host, Purpose, Reply, Result, project, prompt, recipe::Recipe, reply, send::Wire,
};
use bd_context::{request::Request, skills::Skill};
use bd_provider::{
    OutputLimit,
    settings::{Endpoint, Operation},
};
use std::time::Instant;

impl Assistant {
    pub(super) async fn plan(
        &mut self,
        host: &impl Host,
        goal: &str,
        guide: Option<&Skill>,
    ) -> Result<Reply> {
        let recipe = Recipe::select(goal);
        let (operation, route) = if recipe.is_some() {
            (Operation::FilePlan, "greeting")
        } else if guide.is_some_and(|skill| skill.id == "project") {
            (Operation::Plan, "project")
        } else {
            (Operation::Plan, "general")
        };
        self.metrics.plan_route = Some(route);
        let started = Instant::now();
        let mut endpoint = self.profile.primary().for_operation(operation);
        let selected = guide.map_or("none", |s| s.id);
        let mut retry = false;
        loop {
            let packet = proposal(&endpoint, goal, guide, recipe.is_some(), retry)?;
            let result = self
                .transmit(
                    host,
                    Purpose::Plan,
                    packet,
                    selected,
                    "no history",
                    &endpoint,
                )
                .await;
            match result {
                Ok(answer) => {
                    let parsed = match &recipe {
                        Some(recipe) => recipe.parse(&answer),
                        None if route == "project" => project::parse(&answer),
                        None => reply::parse(Purpose::Plan, &answer),
                    };
                    return Self::validated(host, Purpose::Plan, parsed).await;
                }
                Err(error) => {
                    if !retry
                        && matches!(error.output_limit(), Some(OutputLimit::Thinking))
                        && let Some(next) = self
                            .profile
                            .primary()
                            .plan_retry(endpoint.budget.output_tokens, started.elapsed())
                    {
                        endpoint = next;
                        retry = true;
                        self.metrics.plan_retry = true;
                        self.metrics.output_limit = false;
                        host.line("Planning reached its thinking limit · retrying once within the remaining budget")?;
                        continue;
                    }
                    return Err(error);
                }
            }
        }
    }
}

fn proposal(
    endpoint: &Endpoint,
    goal: &str,
    guide: Option<&Skill>,
    recipe: bool,
    retry: bool,
) -> Result<Wire> {
    let system = match (recipe, retry) {
        (true, false) => r#"Weft builds the requested files and checks. Choose only a friendly greeting for the script. Return exactly one JSON object {"greeting":"Hello, world!"}. One short line, up to 96 bytes. No commands, markup or explanation."#.into(),
        (true, true) => r#"Reply immediately with {"greeting":"Hi!"} or another short greeting as JSON. Weft handles all files."#.into(),
        (false, false) => prompt::instructions(Purpose::Plan, guide, false, &endpoint.model),
        (false, true) => {
            let mut compact = String::from(r#"Plan only. Return JSON {"steps":[{"title":"short","command":"one Brush command","verify":"criterion","check":{"kind":"dir","path":"example"}}]}. Use 1–12 concise steps. Preserve every user constraint. Checks: dir, cwd, file (nonempty), executable (owner), file_contains or file_exact (text, optional executable for exact), env_set (name). Omit check only for human review. Do not claim execution."#);
            if let Some(skill) = guide {
                compact.push('\n');
                compact.push_str(skill.guide.trim());
            }
            compact
        }
    };
    let system = if !recipe && guide.is_some_and(|skill| skill.id == "project") {
        project::instructions(&system)
    } else {
        system
    };
    let packet = endpoint.budget.build(&Request {
        model: &endpoint.model,
        system: &system,
        question: goal,
        task: None,
        observations: &[],
    })?;
    Ok(Wire::Local(packet))
}
