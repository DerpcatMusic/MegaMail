//! MegaMail's mail worker and portable core modules, with an isolated MegaMail profile.

pub mod backend;
pub mod cache;
pub mod config;
pub mod conversation;
pub mod datefmt;
pub mod desktop;
pub mod discovery;
pub mod goa;
pub mod i18n;
pub mod invite;
pub mod mail_text;
pub mod markdown;
pub mod models;
pub mod ms_broker;
pub mod mutf7;
pub mod oauth;
pub mod onboarding;
pub mod percent;
pub mod pgp;
pub mod provider_auth;
pub mod query;
pub mod ram_cache;
pub mod rng;
pub mod search;
pub mod unsubscribe;
pub mod verify;
pub mod worker;

pub mod logo {
    pub const USER_AGENT: &str = "MegaMail/0.1";
}
