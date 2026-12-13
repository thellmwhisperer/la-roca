//! Exercise the public scanner API as a consumer and the CLI in private homes.
#![allow(non_snake_case)]
#[path = "ingesta/account.rs"]
mod account;
#[path = "ingesta/api.rs"]
mod api;
#[path = "ingesta/cli.rs"]
mod cli;
#[path = "ingesta/collapse.rs"]
mod collapse;
#[path = "ingesta/collisions.rs"]
mod collisions;
#[path = "ingesta/compact.rs"]
mod compact;
#[path = "ingesta/domain.rs"]
mod domain;
#[path = "ingesta/fingerprint.rs"]
mod fingerprint;
#[path = "ingesta/hermes.rs"]
mod hermes;
#[path = "ingesta/ids.rs"]
mod ids;
#[path = "ingesta/lab.rs"]
mod lab;
#[path = "ingesta/matrix.rs"]
mod matrix;
#[path = "ingesta/memories.rs"]
mod memories;
#[path = "ingesta/sources.rs"]
mod sources;
