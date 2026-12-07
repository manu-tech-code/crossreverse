use std::io;
use std::path::PathBuf;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("I/O error on {path}: {source}")]
    Io { path: PathBuf, source: io::Error },

    #[error("bottle '{0}' not found")]
    BottleNotFound(String),

    #[error("bottle '{0}' already exists")]
    BottleExists(String),

    #[error("invalid bottle name '{name}': {reason}")]
    InvalidBottleName { name: String, reason: &'static str },

    #[error("no default bottle is set; pass --bottle or run `crossreverse bottle default NAME`")]
    NoDefaultBottle,

    #[error("Wine runtime '{0}' not found; see `crossreverse runtime list`")]
    RuntimeNotFound(String),

    #[error("no Wine runtime available; register one with `crossreverse runtime add NAME PATH`")]
    NoRuntime,

    #[error("'{path}' is not a usable Wine runtime: {reason}")]
    InvalidRuntime { path: PathBuf, reason: String },

    #[error("unknown template '{0}'; see `crossreverse bottle templates`")]
    UnknownTemplate(String),

    #[error("unknown graphics backend '{0}' (expected wined3d, dxvk, dxmt, d3dmetal or moltenvk)")]
    UnknownBackend(String),

    #[error("graphics backend '{backend}' is unusable: {reason}")]
    BackendUnavailable { backend: String, reason: String },

    #[error("component '{0}' is not registered; use `crossreverse component add {0} PATH`")]
    ComponentNotFound(String),

    #[error("{0}")]
    Unsupported(String),

    #[error("command {command} failed: {status}")]
    CommandFailed { command: String, status: String },
}

pub type Result<T> = std::result::Result<T, Error>;

/// Attaches a path to an `io::Error`.
pub(crate) trait IoContext<T> {
    fn at(self, path: impl Into<PathBuf>) -> Result<T>;
}

impl<T> IoContext<T> for io::Result<T> {
    fn at(self, path: impl Into<PathBuf>) -> Result<T> {
        self.map_err(|source| Error::Io {
            path: path.into(),
            source,
        })
    }
}
