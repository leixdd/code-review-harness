//! reviewer: an in-house AI code reviewer. The folders are the layers,
//! lowest first: `platform` → `shared` → `tools` (with `config`) →
//! `pipeline` → `modules` → the server shell (`server`). See
//! `docs/architecture.md`; `devtools/arch/check-deps.sh` enforces it.

pub mod config;
pub mod modules;
pub mod pipeline;
pub mod platform;
pub mod server;
pub mod shared;
pub mod tools;
