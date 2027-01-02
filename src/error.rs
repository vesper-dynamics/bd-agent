//! Why an operation produced no reviewable reply.
use bd_provider::OutputLimit;
use std::{error::Error as StdError, fmt, io};

/// Result of an agent or [`Host`](crate::Host) operation.
pub type Result<T, E = Error> = std::result::Result<T, E>;

/// A failed operation. Nothing was executed and no reply was accepted.
#[derive(Debug)]
#[non_exhaustive]
pub enum Error {
    /// The request needs a model and none is selected.
    NoModel,
    /// The request was refused before a model saw it.
    Request(String),
    /// Context could not be prepared within its limits.
    Context(bd_context::Error),
    /// The model request did not complete.
    Provider {
        /// What failed.
        error: bd_provider::Error,
        /// The host's wording, such as its own command for changing the model.
        message: Option<String>,
    },
    /// The model's answer is empty or breaks the requested form.
    Answer(String),
    /// The model's answer is not the requested JSON.
    Json(serde_json::Error),
    /// A file patch is invalid, stale or unsafe to apply.
    Patch(String),
    /// A filesystem operation failed.
    Io(io::Error),
    /// The host refused or failed one of its own operations.
    Host(Box<dyn StdError + Send + Sync>),
    /// A failure with a description of the step it ended.
    During {
        /// The step that failed.
        message: String,
        /// Why.
        source: Box<Error>,
    },
}

impl Error {
    /// A failure in the host's own work.
    pub fn host(error: impl Into<Box<dyn StdError + Send + Sync>>) -> Self {
        Self::Host(error.into())
    }

    /// The underlying failure, looking through [`Error::During`].
    pub fn cause(&self) -> &Self {
        match self {
            Self::During { source, .. } => source.as_ref().cause(),
            other => other,
        }
    }

    /// The provider failure behind this error, if a model request failed.
    pub fn provider(&self) -> Option<&bd_provider::Error> {
        match self.cause() {
            Self::Provider { error, .. } => Some(error.cause()),
            _ => None,
        }
    }

    /// The output limit behind this error, if one ended the answer.
    pub fn output_limit(&self) -> Option<&OutputLimit> {
        match self.provider()? {
            bd_provider::Error::OutputLimit(limit) => Some(limit),
            _ => None,
        }
    }

    /// Whether the server refused the request's parameters, as one without
    /// tool support does.
    pub(crate) fn rejects_parameters(&self) -> bool {
        matches!(
            self.provider(),
            Some(bd_provider::Error::Status {
                status: 400 | 422,
                ..
            })
        )
    }

    pub(crate) fn during(self, message: impl Into<String>) -> Self {
        Self::During {
            message: message.into(),
            source: Box::new(self),
        }
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoModel => f.write_str("No model selected · use /model NAME or /help model"),
            Self::Request(message)
            | Self::Answer(message)
            | Self::Patch(message)
            | Self::During { message, .. }
            | Self::Provider {
                message: Some(message),
                ..
            } => f.write_str(message),
            Self::Context(error) => error.fmt(f),
            Self::Provider { error, .. } => error.fmt(f),
            Self::Json(error) => error.fmt(f),
            Self::Io(error) => error.fmt(f),
            Self::Host(error) => error.fmt(f),
        }
    }
}

impl StdError for Error {
    /// A variant that shows its contents as the message reports their source
    /// instead, so a printed chain does not repeat itself.
    fn source(&self) -> Option<&(dyn StdError + 'static)> {
        match self {
            Self::NoModel | Self::Request(_) | Self::Answer(_) | Self::Patch(_) => None,
            Self::Context(error) => error.source(),
            Self::Provider { error, .. } => error.source(),
            Self::Json(error) => error.source(),
            Self::Io(error) => error.source(),
            Self::Host(error) => error.source(),
            Self::During { source, .. } => Some(source.as_ref()),
        }
    }
}

impl From<bd_provider::Error> for Error {
    fn from(error: bd_provider::Error) -> Self {
        Self::Provider {
            error,
            message: None,
        }
    }
}

impl From<bd_context::Error> for Error {
    fn from(error: bd_context::Error) -> Self {
        Self::Context(error)
    }
}

impl From<serde_json::Error> for Error {
    fn from(error: serde_json::Error) -> Self {
        Self::Json(error)
    }
}

impl From<io::Error> for Error {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

impl From<rustix::io::Errno> for Error {
    fn from(error: rustix::io::Errno) -> Self {
        Self::Io(error.into())
    }
}

/// Return the named failure unless the condition holds.
macro_rules! require {
    ($kind:ident, $condition:expr, $($message:tt)+) => {
        if !$condition {
            return Err($crate::Error::$kind(format!($($message)+)));
        }
    };
}
pub(crate) use require;

#[test]
fn chains_name_each_failure_once_and_keep_their_type() {
    let limit = || Error::from(bd_provider::Error::from(OutputLimit::Thinking));
    let wrapped = limit().during("See /inspect boot for the local journal groups");
    assert!(matches!(
        wrapped.output_limit(),
        Some(OutputLimit::Thinking)
    ));
    assert_eq!(
        wrapped.source().map(ToString::to_string),
        Some(limit().to_string())
    );
    assert!(limit().source().is_none());
    let status = |status| Error::Provider {
        error: bd_provider::Error::Status {
            status,
            problem: None,
        },
        message: Some("worded by the host".into()),
    };
    assert!(status(422).rejects_parameters() && !status(500).rejects_parameters());
    assert_eq!(status(400).to_string(), "worded by the host");
    // A message that merely mentions a status is not a rejected request.
    assert!(!Error::host("HTTP status 400").rejects_parameters());
}
