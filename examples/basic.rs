//! Minimal standalone use of bd-agent.
use bd_agent::Assistant;

fn main() {
    // Status inspection is local and never starts inference.
    let mut session = Assistant::default();
    session.forget();
    println!("{}", session.status());
}
