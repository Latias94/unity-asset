//! Structured error types and diagnostic context for `unity-asset`.

use std::error::Error as StdError;
use std::fmt;
use std::io;
use thiserror::Error;

/// Unified result alias across the core Unity asset crates.
pub type Result<T> = std::result::Result<T, UnityAssetError>;

/// Structured location context attached to errors when available.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ErrorContext {
    pub source: Option<String>,
    pub offset: Option<u64>,
    pub path_id: Option<i64>,
    pub field: Option<String>,
}

impl ErrorContext {
    pub fn is_empty(&self) -> bool {
        self.source.is_none()
            && self.offset.is_none()
            && self.path_id.is_none()
            && self.field.is_none()
    }
}

impl fmt::Display for ErrorContext {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut first = true;
        let mut sep = |f: &mut fmt::Formatter<'_>| -> fmt::Result {
            if !first {
                f.write_str(", ")?;
            }
            first = false;
            Ok(())
        };
        if let Some(src) = &self.source {
            sep(f)?;
            write!(f, "source={src}")?;
        }
        if let Some(pid) = self.path_id {
            sep(f)?;
            write!(f, "path_id={pid}")?;
        }
        if let Some(off) = self.offset {
            sep(f)?;
            write!(f, "offset=0x{off:x}")?;
        }
        if let Some(field) = &self.field {
            sep(f)?;
            write!(f, "field={field}")?;
        }
        Ok(())
    }
}

/// Unified error type across core, YAML, binary, codec, and environment layers.
#[derive(Error, Debug)]
pub enum UnityAssetError {
    /// I/O error reading or writing files/streams.
    #[error("I/O error: {0}")]
    Io(#[from] io::Error),

    /// Malformed or unexpected Unity file/format syntax.
    #[error("Format error: {0}")]
    Format(String),

    /// Semantic or structural invalid data inside a parsed stream.
    #[error("Invalid data: {0}")]
    InvalidData(String),

    /// Compression or decompression failure.
    #[error("Compression error: {0}")]
    Compression(String),

    /// Requested read/write went past buffer or section bounds.
    #[error("Out of bounds: requested {requested} bytes at offset {offset}, available {available}")]
    OutOfBounds {
        offset: u64,
        requested: u64,
        available: u64,
    },

    /// Configured safety limit exceeded.
    #[error("Limit exceeded ({kind}): value {actual} exceeds limit {limit}")]
    LimitExceeded {
        kind: &'static str,
        actual: u64,
        limit: u64,
    },

    /// Feature, format version, or codec is explicitly unsupported (never fake-Ok).
    #[error("Unsupported: {0}")]
    Unsupported(String),

    /// Value type did not match expected schema/field type.
    #[error("Type mismatch: expected {expected}, got {actual}")]
    TypeMismatch { expected: String, actual: String },

    /// Requested object, property, file, or schema was not found.
    #[error("Not found: {0}")]
    NotFound(String),

    /// Output collision, revision mismatch, or invalid transaction state.
    #[error("Conflict: {0}")]
    Conflict(String),

    /// Contextual wrapper preserving diagnostic metadata and underlying error source.
    #[error("{message}{}", format_ctx(.context))]
    Context {
        message: String,
        context: Box<ErrorContext>,
        #[source]
        source: Box<dyn StdError + Send + Sync + 'static>,
    },
}

fn format_ctx(ctx: &ErrorContext) -> String {
    if ctx.is_empty() {
        String::new()
    } else {
        format!(" [{ctx}]")
    }
}

impl UnityAssetError {
    pub fn format(message: impl Into<String>) -> Self {
        Self::Format(message.into())
    }

    pub fn invalid_data(message: impl Into<String>) -> Self {
        Self::InvalidData(message.into())
    }

    pub fn compression(message: impl Into<String>) -> Self {
        Self::Compression(message.into())
    }

    pub fn unsupported(message: impl Into<String>) -> Self {
        Self::Unsupported(message.into())
    }

    pub fn not_found(message: impl Into<String>) -> Self {
        Self::NotFound(message.into())
    }

    pub fn conflict(message: impl Into<String>) -> Self {
        Self::Conflict(message.into())
    }

    pub fn type_mismatch(expected: impl Into<String>, actual: impl Into<String>) -> Self {
        Self::TypeMismatch {
            expected: expected.into(),
            actual: actual.into(),
        }
    }

    pub fn out_of_bounds(offset: u64, requested: u64, available: u64) -> Self {
        Self::OutOfBounds {
            offset,
            requested,
            available,
        }
    }

    pub fn limit_exceeded(kind: &'static str, actual: u64, limit: u64) -> Self {
        Self::LimitExceeded {
            kind,
            actual,
            limit,
        }
    }

    pub fn with_source<E>(message: impl Into<String>, source: E) -> Self
    where
        E: StdError + Send + Sync + 'static,
    {
        Self::Context {
            message: message.into(),
            context: Box::new(ErrorContext::default()),
            source: Box::new(source),
        }
    }

    pub fn with_context<E>(message: impl Into<String>, context: ErrorContext, source: E) -> Self
    where
        E: StdError + Send + Sync + 'static,
    {
        Self::Context {
            message: message.into(),
            context: Box::new(context),
            source: Box::new(source),
        }
    }
}
