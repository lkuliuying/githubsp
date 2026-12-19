pub mod avatar;
pub mod catalog;
pub mod credentials;
pub mod engine;
pub mod error;
pub mod files;
pub mod history;
pub mod installer;
pub mod intake;
pub mod library;
pub mod limiter;
pub mod logging;
pub mod manager;
pub mod model;
pub mod network;
pub mod network_settings;
pub mod notice;
pub mod paste;
pub mod preflight;
pub mod relocation;
mod route_policy;
pub mod selection;
pub mod software;
pub mod source;
pub mod store;
pub mod store_catalog;
pub mod update_center;
pub mod updates;
pub mod watchlist;
pub mod zip_extract;

#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_v2;
