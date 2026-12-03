//! Composition-owned tracing subscriber installation.
//!
//! The broker always logs a compact stream to stdout and, when configured, a
//! second structured stream to a rotating file. Both are assembled and installed
//! here, ahead of any runtime resource being opened.
//!
//! A sink filtered by a level alone keeps no state per span. A directive filter
//! keeps a map of the spans its directives match, shared by every thread, and
//! reads it under a lock each time any span is entered or left; the row stream
//! of a read re-enters the request's span on every poll. So the directive
//! filter is installed only when `RUST_LOG` gives directives.

use andromeda_configuration::{
    broker_config::BrokerConfig,
    schema::{
        feature_mode::FeatureMode,
        observability::{LogCompression, LogFileConfig, LogFileFormat, LogLevel, LogRotationInterval},
    },
};
use file_rotate::{
    ContentLimit,
    FileRotate,
    TimeFrequency,
    compression::Compression,
    suffix::{AppendTimestamp, FileLimit},
};
use std::{
    env,
    fs,
    io::{self, Error as IoError, IsTerminal},
    path::PathBuf,
};
use thiserror::Error;
use tracing_appender::non_blocking::WorkerGuard;
use tracing_subscriber::{
    EnvFilter,
    Layer,
    Registry,
    filter::LevelFilter,
    fmt,
    layer::SubscriberExt,
    util::{SubscriberInitExt, TryInitError},
};

/// Failure while installing composition-owned tracing.
#[derive(Debug, Error)]
pub(crate) enum TracingInitError {
    /// The configured log directory could not be created.
    #[error("the log directory {} could not be created: {source}", .directory.display())]
    LogDirectory {
        /// The directory whose creation failed.
        directory: PathBuf,
        /// The underlying filesystem error.
        source: IoError,
    },
    /// A tracing subscriber was already installed for this process.
    #[error(transparent)]
    Install(#[from] TryInitError),
}

/// Install composition-owned tracing before any runtime resource is opened.
///
/// A compact stdout layer is always installed, honouring `RUST_LOG` and falling
/// back to the configured level. It is coloured only when stdout is a terminal
/// and `NO_COLOR` is unset. When file logging is enabled a second,
/// independently filtered structured layer writes to a rotating file; its
/// [`WorkerGuard`] is returned so the caller can keep the non-blocking appender
/// alive for the process lifetime.
///
/// # Errors
///
/// Returns [`TracingInitError::LogDirectory`] when the file sink's directory
/// cannot be created, and [`TracingInitError::Install`] when a subscriber is
/// already installed for the process.
pub(crate) fn initialize(config: &BrokerConfig) -> Result<Option<WorkerGuard>, TracingInitError> {
    let log = &config.observability.log;
    let stdout_layer = fmt::layer().compact();
    // The formatter's default colours unless `NO_COLOR` is set; a pipe or a file gets plain text regardless.
    let stdout_layer = if io::stdout().is_terminal() {
        stdout_layer
    } else {
        stdout_layer.with_ansi(false)
    };
    let stdout_layer = match StdoutFilter::of(env::var(EnvFilter::DEFAULT_ENV).ok().as_deref(), log.level) {
        StdoutFilter::Directives(filter) => stdout_layer.with_filter(*filter).boxed(),
        StdoutFilter::Level(level) => stdout_layer.with_filter(level).boxed(),
    };

    let (file_layer, guard) = match log.file.mode {
        FeatureMode::Disabled => (None, None),
        FeatureMode::Enabled => {
            let (layer, guard) = build_file_layer(&log.file)?;
            (Some(layer), Some(guard))
        }
    };

    Registry::default().with(file_layer).with(stdout_layer).try_init()?;
    Ok(guard)
}

/// What filters the stdout stream.
#[derive(Debug)]
enum StdoutFilter {
    /// The directives `RUST_LOG` gives, which may match spans and fields.
    Directives(Box<EnvFilter>),
    /// The configured level, for every target.
    Level(LevelFilter),
}

impl StdoutFilter {
    /// The filter of the `RUST_LOG` value `directives` when it is set and
    /// every directive parses, otherwise the configured `level`.
    fn of(directives: Option<&str>, level: LogLevel) -> StdoutFilter {
        directives
            .and_then(|directives| EnvFilter::try_new(directives).ok())
            .map_or(StdoutFilter::Level(level_filter(level)), |filter| StdoutFilter::Directives(Box::new(filter)))
    }
}

/// The filter that passes `level` and every less verbose level, for every
/// target.
const fn level_filter(level: LogLevel) -> LevelFilter {
    match level {
        LogLevel::Error => LevelFilter::ERROR,
        LogLevel::Warn => LevelFilter::WARN,
        LogLevel::Info => LevelFilter::INFO,
        LogLevel::Debug => LevelFilter::DEBUG,
        LogLevel::Trace => LevelFilter::TRACE,
    }
}

/// Build the structured file-logging layer and its flush guard.
///
/// The layer emits JSON records to a [`FileRotate`] writer wrapped in a
/// non-blocking appender, filtered at the file sink's own configured level
/// independently of `RUST_LOG`, by that level alone.
fn build_file_layer(config: &LogFileConfig) -> Result<(Box<dyn Layer<Registry> + Send + Sync>, WorkerGuard), TracingInitError> {
    let directory = config.resolved_directory();
    // Created ahead of `FileRotate::new`, which would otherwise panic internally
    // if the directory could not be made; here the failure is a typed error.
    fs::create_dir_all(&directory).map_err(|source| TracingInitError::LogDirectory {
        directory: directory.to_path_buf(),
        source,
    })?;
    let frequency = match config.rotation {
        LogRotationInterval::Daily => TimeFrequency::Daily,
        LogRotationInterval::Hourly => TimeFrequency::Hourly,
    };
    // `OnRotate(0)` compresses every rotated file, keeping only the live one raw.
    let compression = match config.compression {
        LogCompression::None => Compression::None,
        LogCompression::Gzip => Compression::OnRotate(0),
    };
    let writer = FileRotate::new(
        directory.join(&config.name),
        AppendTimestamp::default(FileLimit::MaxFiles(config.max_retained_files.get())),
        ContentLimit::Time(frequency),
        compression,
        None,
    );
    let (writer, guard) = tracing_appender::non_blocking(writer);
    let filter = level_filter(config.level);
    let layer = fmt::layer().json().with_ansi(false).with_writer(writer);
    let layer = match config.format {
        LogFileFormat::Json => layer.with_span_list(true).with_current_span(true).with_filter(filter).boxed(),
        LogFileFormat::Jsonl => layer.with_span_list(false).with_current_span(false).with_filter(filter).boxed(),
    };
    Ok((layer, guard))
}

#[cfg(test)]
mod tests {
    use crate::logging::{StdoutFilter, level_filter};
    use andromeda_configuration::schema::observability::LogLevel;
    use pretty_assertions::assert_eq;
    use tracing_subscriber::filter::LevelFilter;

    #[test]
    fn each_configured_level_passes_that_level_and_every_less_verbose_one() {
        let levels = [
            (LogLevel::Error, LevelFilter::ERROR),
            (LogLevel::Warn, LevelFilter::WARN),
            (LogLevel::Info, LevelFilter::INFO),
            (LogLevel::Debug, LevelFilter::DEBUG),
            (LogLevel::Trace, LevelFilter::TRACE),
        ];
        for (configured, filter) in levels {
            assert_eq!(level_filter(configured), filter);
        }
    }

    #[test]
    fn without_rust_log_stdout_is_filtered_by_the_configured_level_alone() {
        assert!(matches!(StdoutFilter::of(None, LogLevel::Warn), StdoutFilter::Level(level) if level == LevelFilter::WARN));
    }

    #[test]
    fn rust_log_directives_that_parse_take_the_place_of_the_configured_level() {
        let filter = StdoutFilter::of(Some("andromeda=debug,sqlx=warn"), LogLevel::Error);
        assert!(matches!(filter, StdoutFilter::Directives(directives) if directives.max_level_hint() == Some(LevelFilter::DEBUG)));
    }

    #[test]
    fn rust_log_span_directives_keep_the_directive_filter() {
        assert!(matches!(
            StdoutFilter::of(Some("[http-request]=trace"), LogLevel::Info),
            StdoutFilter::Directives(_)
        ));
    }

    #[test]
    fn rust_log_that_does_not_parse_falls_back_to_the_configured_level() {
        assert!(matches!(
            StdoutFilter::of(Some("andromeda=loudest"), LogLevel::Error),
            StdoutFilter::Level(level) if level == LevelFilter::ERROR
        ));
    }
}
