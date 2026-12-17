//! crossreverse core: bottles, Wine runtimes, graphics backends and the
//! launcher. The design follows CrossOver's architecture (see
//! `docs/crossover-architecture.md`) on top of upstream Wine.

pub mod base;
pub mod bottle;
pub mod compat;
pub mod config;
pub mod crosstie;
pub mod desktop;
pub mod detect;
pub mod diagnose;
pub mod doctor;
pub mod error;
pub mod feed;
pub mod graphics;
pub mod hooks;
pub mod install;
pub mod launcher;
pub mod lnk;
pub mod local;
pub mod lock;
pub mod logs;
pub mod maintenance;
pub mod panels;
pub mod pe;
pub mod provision;
pub mod ratings;
pub mod recipe;
pub mod registry;
pub mod runtime;
pub mod security;
pub mod settings;
pub mod store;
pub mod support;
pub mod template;
pub mod update;
pub mod urlscheme;
pub mod xml;

pub use bottle::{Bottle, WineArch};
pub use error::{Error, Result};
pub use graphics::GraphicsBackend;
pub use launcher::{LaunchOptions, Launcher, PreparedLaunch, RunMode};
pub use runtime::{Component, HostArch, RuntimeRegistry, WineRuntime};
pub use settings::Settings;
pub use store::BottleStore;
