//! Scratchetti: a Luau scratchpad, built on the Wingine engine and its editor, whose scripts can
//! extend its own interface. It's run by its executable, `scratchetti`; this library is what it's
//! made of, for tests.

pub mod app;
pub mod assistant;
pub mod host;
pub mod workspace;

pub use app::App;
