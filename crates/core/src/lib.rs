//! Everything about a Reqlo request that isn't UI or I/O: the data model,
//! variables, inheritance and turning a saved request into wire bytes.

pub mod check;
pub mod curl;
pub mod export;
pub mod file;
pub mod history;
pub mod inherit;
pub mod model;
pub mod resolve;
pub mod snippet;
pub mod template;

pub use inherit::Ancestors;
pub use model::*;
pub use resolve::{PrepareError, Prepared, prepare};
