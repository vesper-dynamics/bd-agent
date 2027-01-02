//! What a request is for.
use std::fmt;

/// What a request is for. This selects its instructions and the only
/// [`Reply`](crate::Reply) form it accepts.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Purpose {
    /// Answer a question. Local questions can use tools and propose one change.
    Ask,
    /// Propose one command.
    Edit,
    /// Propose a replacement for the selected part of a command.
    Selection,
    /// Propose the steps of a new plan.
    Plan,
    /// Propose new remaining steps for a plan.
    Adapt,
    /// Explain a command.
    Explain,
    /// Answer from matching lines of a local file.
    Research,
}

impl Purpose {
    /// The command that names this purpose in messages.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Ask => "/ask",
            Self::Edit => "/edit",
            Self::Selection => "/selection",
            Self::Plan => "/plan",
            Self::Adapt => "/adapt",
            Self::Explain => "/explain",
            Self::Research => "/research",
        }
    }
}

impl fmt::Display for Purpose {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}
