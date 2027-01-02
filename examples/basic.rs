//! Minimal standalone use of bd-agent.
use bd_agent::Assistant;
use bd_provider::settings::Profile;

fn main() -> bd_agent::Result<()> {
    // Selecting a model and reading the status never start inference.
    let mut session = Assistant::new(Profile::default());
    session.select_model("example-model")?;
    println!("{}", session.status());
    Ok(())
}
