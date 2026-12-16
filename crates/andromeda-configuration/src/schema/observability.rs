//! The `[observability]` tables: logging and metrics.

use crate::{platform_directories::default_log_directory, schema::feature_mode::FeatureMode};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::{
    borrow::Cow,
    num::NonZeroUsize,
    path::{Path, PathBuf},
};
use strum::{Display, EnumString};

/// Broker log verbosity.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize, Serialize, Display, EnumString, JsonSchema)]
#[serde(rename_all = "kebab-case")]
#[strum(serialize_all = "kebab-case", ascii_case_insensitive)]
#[schemars(description = "The most verbose log level written.")]
pub enum LogLevel {
    /// Error events only.
    #[schemars(description = "Writes errors only.")]
    Error,
    /// Warnings and errors.
    #[schemars(description = "Writes warnings and errors.")]
    Warn,
    /// Operational information.
    #[default]
    #[schemars(description = "Writes operational information, warnings and errors.")]
    Info,
    /// Debug diagnostics.
    #[schemars(description = "Adds debug diagnostics.")]
    Debug,
    /// Full trace diagnostics.
    #[schemars(description = "Adds full trace diagnostics.")]
    Trace,
}

/// Which requests write a line when they are answered.
///
/// Every line is written under the log target `access`, so `RUST_LOG` raises
/// or lowers them apart from every other line, at `info` for a status below
/// 500, `error` for a `500` and `warn` for any other 5xx, a request that missed
/// its deadline among them.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize, Serialize, Display, EnumString, JsonSchema)]
#[serde(rename_all = "kebab-case")]
#[strum(serialize_all = "kebab-case", ascii_case_insensitive)]
#[schemars(
    description = "Which requests write a line, under the `access` log target, when they are answered: `info` for a status below 500, `error` for a `500` and `warn` for any other 5xx."
)]
pub enum LogRequests {
    /// A request answered with a 4xx or 5xx status.
    #[default]
    #[schemars(description = "Writes a line for a request answered with a 4xx or 5xx status, and none for any other.")]
    Errors,
    /// A request answered with a 5xx status.
    #[schemars(description = "Writes a line for a request answered with a 5xx status, and none for any other.")]
    ServerErrors,
    /// Every request.
    #[schemars(description = "Writes a line for every request.")]
    All,
}

/// The on-disk shape of each structured log record.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize, Serialize, Display, EnumString, JsonSchema)]
#[serde(rename_all = "kebab-case")]
#[strum(serialize_all = "kebab-case", ascii_case_insensitive)]
#[schemars(description = "The shape of each record in the log file.")]
pub enum LogFileFormat {
    /// One JSON object per record, carrying the span context alongside the event.
    #[default]
    #[schemars(description = "One JSON record per line, with the current span and the span list.")]
    Json,
    /// One compact JSON object per line, the span context omitted (JSON Lines).
    #[schemars(description = "One compact JSON record per line, without the span fields (JSON Lines).")]
    Jsonl,
}

/// How often the file sink starts a new log file.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize, Serialize, Display, EnumString, JsonSchema)]
#[serde(rename_all = "kebab-case")]
#[strum(serialize_all = "kebab-case", ascii_case_insensitive)]
#[schemars(description = "How often the log file is rotated.")]
pub enum LogRotationInterval {
    /// Rotate once per calendar day.
    #[default]
    #[schemars(description = "Starts a new file once per calendar day.")]
    Daily,
    /// Rotate once per hour.
    #[schemars(description = "Starts a new file once per hour.")]
    Hourly,
}

/// Whether rotated log files are compressed, and with which codec.
///
/// The file sink is driven by `file-rotate`, which compresses only with gzip
/// (through `flate2`). A `Zstd` variant is intentionally absent: adding it would
/// require a different rotating writer rather than a flag, so the enum leaves
/// room for it without promising it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize, Serialize, Display, EnumString, JsonSchema)]
#[serde(rename_all = "kebab-case")]
#[strum(serialize_all = "kebab-case", ascii_case_insensitive)]
#[schemars(description = "Whether rotated log files are compressed.")]
pub enum LogCompression {
    /// Rotated files are kept uncompressed.
    #[schemars(description = "Keeps rotated files uncompressed.")]
    None,
    /// Rotated files are gzip-compressed.
    #[default]
    #[schemars(description = "Compresses rotated files with gzip.")]
    Gzip,
}

/// The structured log file.
///
/// Off by default; on, a second tracing layer writes structured records to a
/// rotating, optionally compressed file, independent of standard output and
/// with its own verbosity.
#[derive(Deserialize, Serialize, JsonSchema, Debug, Clone, PartialEq, Eq)]
#[schemars(deny_unknown_fields)]
#[schemars(description = "The structured log file, written in addition to standard output with a level of its own. `RUST_LOG` does not affect it.")]
pub struct LogFileConfig {
    /// Whether the structured file sink is installed.
    #[schemars(description = "Whether structured records are written to a rotating file.")]
    pub mode: FeatureMode,
    /// The directory the log files are written to. `None` takes the platform
    /// default that [`default_log_directory`] resolves.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(
        title = "path",
        description = "Where the log files are written. Left out, a Linux service outside a user session, a container among them, writes them to `/var/log/andromeda`; in a user session, and on macOS and Windows, they go in an `andromeda` directory in the state directory (`$XDG_STATE_HOME`, or `~/.local/state`), or in the data directory on a platform without one."
    )]
    pub directory: Option<PathBuf>,
    /// The name of the active log file, before the rotation suffix.
    #[schemars(title = "path", description = "The name of the current log file, before the rotation suffix.")]
    pub name: PathBuf,
    /// On-disk record format.
    #[schemars(description = "The shape of each record in the file.")]
    pub format: LogFileFormat,
    /// How often a new log file is started.
    #[schemars(description = "How often a new file is started.")]
    pub rotation: LogRotationInterval,
    /// Whether rotated files are compressed.
    #[schemars(description = "Whether rotated files are compressed.")]
    pub compression: LogCompression,
    /// The most rotated files kept; the oldest is deleted past it. At least
    /// one, since the file being written is one of them.
    #[schemars(description = "The most rotated files kept. Past it, the oldest is deleted.")]
    pub max_retained_files: NonZeroUsize,
    /// Maximum verbosity written to the file, independent of the stdout level.
    #[schemars(description = "The most verbose level written to the file, independent of `observability.log.level`.")]
    pub level: LogLevel,
}

impl LogFileConfig {
    /// The directory the log files are written to: the configured one, or the
    /// platform default.
    #[must_use]
    pub fn resolved_directory(&self) -> Cow<'_, Path> {
        self.directory.as_deref().map_or_else(|| Cow::Owned(default_log_directory()), Cow::Borrowed)
    }
}

impl Default for LogFileConfig {
    // Manual rather than derived: the retained-file count, file name and
    // default codec are non-trivial values a field-wise derive cannot express.
    fn default() -> LogFileConfig {
        LogFileConfig {
            mode: FeatureMode::Disabled,
            directory: None,
            name: PathBuf::from("andromeda.log"),
            format: LogFileFormat::Json,
            rotation: LogRotationInterval::Daily,
            compression: LogCompression::Gzip,
            max_retained_files: NonZeroUsize::MIN.saturating_add(6),
            level: LogLevel::Info,
        }
    }
}

/// What the broker logs, and where.
#[derive(Deserialize, Serialize, Default, JsonSchema, Debug, Clone, PartialEq, Eq)]
#[schemars(deny_unknown_fields)]
#[schemars(description = "What the broker logs, and where.")]
pub struct LogConfig {
    /// The most verbose level written to standard output: `error`, `warn`,
    /// `info`, `debug` or `trace`.
    #[schemars(description = "The most verbose level written to standard output. A `RUST_LOG` environment variable takes precedence when it is set.")]
    pub level: LogLevel,
    /// Which requests write a line when they are answered.
    #[schemars(
        description = "Which requests write a line when they are answered. The default writes one for each request answered with a 4xx or 5xx status and none for any other; `all` writes one for every request. A line names the method, the path without its query, the status and the duration in milliseconds, and carries the request id of the request it was written in."
    )]
    pub requests: LogRequests,
    /// The structured log file.
    #[schemars(description = "The optional structured log file.")]
    pub file: LogFileConfig,
}

/// The Prometheus exporter.
#[derive(Deserialize, Serialize, JsonSchema, Debug, Clone, Copy, PartialEq, Eq)]
#[schemars(deny_unknown_fields)]
#[schemars(description = "Prometheus metrics served at `GET /metrics` on the management endpoints.")]
pub struct PrometheusMetricsConfig {
    /// Whether a Prometheus recorder is installed and `GET /metrics` served.
    #[schemars(description = "Whether metrics are recorded and served at `GET /metrics` on the management endpoints.")]
    pub mode: FeatureMode,
}

impl Default for PrometheusMetricsConfig {
    fn default() -> PrometheusMetricsConfig {
        PrometheusMetricsConfig { mode: FeatureMode::Disabled }
    }
}

/// Which exporters the broker's metrics go to, one table each.
#[derive(Deserialize, Serialize, Default, JsonSchema, Debug, Clone, Copy, PartialEq, Eq)]
#[schemars(deny_unknown_fields)]
#[schemars(description = "Which exporters the broker's metrics go to, one table each.")]
pub struct MetricsConfig {
    /// The Prometheus exporter.
    #[schemars(description = "Prometheus metrics served at `GET /metrics` on the management endpoints.")]
    pub prometheus: PrometheusMetricsConfig,
}

/// Logging and metrics.
#[derive(Deserialize, Serialize, Default, JsonSchema, Debug, Clone)]
#[schemars(deny_unknown_fields)]
#[schemars(description = "Logging and metrics.")]
pub struct ObservabilityConfig {
    /// What the broker logs, and where.
    #[schemars(description = "What the broker logs, and where.")]
    pub log: LogConfig,
    /// Which exporters the broker's metrics go to.
    #[schemars(description = "Which exporters the broker's metrics go to, one table each.")]
    pub metrics: MetricsConfig,
}

#[cfg(test)]
mod tests {
    use crate::{
        platform_directories::default_log_directory,
        schema::{
            feature_mode::FeatureMode,
            observability::{LogCompression, LogFileConfig, LogFileFormat, LogRotationInterval, ObservabilityConfig},
        },
    };
    use std::{
        path::{Path, PathBuf},
        str::FromStr,
    };

    #[test]
    fn a_configured_log_directory_is_used_verbatim() {
        let config = LogFileConfig {
            directory: Some(PathBuf::from("/srv/andromeda/logs")),
            ..LogFileConfig::default()
        };
        pretty_assertions::assert_eq!(config.resolved_directory(), Path::new("/srv/andromeda/logs"));
    }

    #[test]
    fn a_log_directory_left_out_resolves_to_the_platform_default() {
        pretty_assertions::assert_eq!(LogFileConfig::default().resolved_directory(), default_log_directory());
    }

    #[test]
    fn file_logging_is_disabled_with_gzip_and_daily_retention_by_default() {
        let config = LogFileConfig::default();
        pretty_assertions::assert_eq!(config.mode, FeatureMode::Disabled);
        pretty_assertions::assert_eq!(config.compression, LogCompression::Gzip);
        pretty_assertions::assert_eq!(config.format, LogFileFormat::Json);
        pretty_assertions::assert_eq!(config.rotation, LogRotationInterval::Daily);
        pretty_assertions::assert_eq!(config.max_retained_files.get(), 7);
        pretty_assertions::assert_eq!(config.directory, None);
    }

    #[test]
    fn zero_retained_files_is_refused() {
        let refused = toml::from_str::<LogFileConfig>(
            "mode = \"enabled\"\nname = \"andromeda.log\"\nformat = \"json\"\nrotation = \"daily\"\ncompression = \"gzip\"\nmax_retained_files = 0\nlevel = \"info\"\n",
        );
        assert!(refused.is_err_and(|error| error.to_string().contains("nonzero")));
    }

    #[test]
    fn the_new_enums_round_trip_kebab_case_through_serde_and_from_str() {
        assert_eq!(sonic_rs::to_string(&FeatureMode::Enabled).expect("serialises"), "\"enabled\"");
        assert_eq!(sonic_rs::to_string(&LogFileFormat::Jsonl).expect("serialises"), "\"jsonl\"");
        assert_eq!(sonic_rs::to_string(&LogRotationInterval::Hourly).expect("serialises"), "\"hourly\"");
        assert_eq!(sonic_rs::to_string(&LogCompression::None).expect("serialises"), "\"none\"");
        assert_eq!(FeatureMode::from_str("enabled").expect("parses"), FeatureMode::Enabled);
        assert_eq!(LogFileFormat::from_str("jsonl").expect("parses"), LogFileFormat::Jsonl);
        assert_eq!(LogRotationInterval::from_str("hourly").expect("parses"), LogRotationInterval::Hourly);
        assert_eq!(LogCompression::from_str("gzip").expect("parses"), LogCompression::Gzip);
    }

    #[test]
    fn the_default_toml_carries_the_file_logging_section() {
        let rendered = toml::to_string(&ObservabilityConfig::default()).expect("the defaults render");
        assert!(rendered.contains("[log.file]"), "{rendered}");
        assert!(rendered.contains("[metrics.prometheus]"), "{rendered}");
        pretty_assertions::assert_eq!(ObservabilityConfig::default().metrics.prometheus.mode, FeatureMode::Disabled);
    }
}
