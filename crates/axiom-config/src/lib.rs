//! Configuration.
//!
//! * [`Settings`]: static process settings read from the environment once at startup.
//! * [`Configuration`]: dynamic, typed settings (field model of `axiom-fields`) resolved from
//!   environment variables, then values stored in the database, then defaults. Editable at
//!   runtime through the API; values set in the environment are read-only there.

pub mod core_settings;
pub mod docs;
pub mod dynamic;
pub mod setting;
pub mod settings;

pub use core_settings::core_settings;
pub use docs::{core_settings_markdown, settings_markdown};
pub use dynamic::{
    Change, ConfigError, Configuration, SECRET_PLACEHOLDER, Source, UpdateErrors, parse_env_value,
};
pub use setting::Setting;
pub use settings::{ImportLimits, Settings};
