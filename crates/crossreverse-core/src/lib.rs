//! crossreverse core: bottles, Wine runtimes, graphics backends and the
//! launcher. The design follows CrossOver's architecture (see
//! `docs/crossover-architecture.md`) on top of upstream Wine.

pub mod bottle;
pub mod config;
pub mod error;
pub mod graphics;
pub mod launcher;
pub mod lock;
pub mod runtime;
pub mod settings;
pub mod store;
pub mod template;

pub use bottle::{Bottle, WineArch};
pub use error::{Error, Result};
pub use graphics::GraphicsBackend;
pub use launcher::{LaunchOptions, Launcher, PreparedLaunch, RunMode};
pub use runtime::{Component, RuntimeRegistry, WineRuntime};
pub use settings::Settings;
pub use store::BottleStore;
