//! Public typed startup integration, separate from the rendering engine.
//!
//! Registration validates configuration and stages one factory; it never parses
//! a template, creates an instance or executes a method. After the host freezes
//! its bootstrap registry, it explicitly creates a renderer or retains the
//! factory in a transient provider. This module does not select routes or scopes.

mod config;
mod error;
mod factory;
mod registration;

pub use config::RenderConfig;
pub use error::AssemblyError;
pub use factory::{RenderFactory, Renderer};
pub use registration::register_renderer;
