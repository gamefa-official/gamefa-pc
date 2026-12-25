//! gamefa (owner 2026-12-25): Gamefa's app put on a television from here (gamefa-tvinstall), for the phones' screens.
//! The home of this file is ~/gamefa-tvinstall (copied by tvinstall-sync.sh).

use std::sync::Arc;

/// One installation; asked for its state while it runs (JSON: say, percent, open, done, ok, error, log…).
#[derive(uniffi::Object)]
pub struct TvInstall {
    job: gamefa_tvinstall::Job,
}

#[uniffi::export]
impl TvInstall {
    /// `dir`: a folder of the app's own; `ask`: {kind: lg|samsung|android|lg_renew, address, passphrase, app: beside|alone}
    #[uniffi::constructor]
    pub fn start(dir: String, ask: String) -> Arc<Self> {
        Arc::new(TvInstall { job: gamefa_tvinstall::Job::start(&dir, &ask) })
    }

    pub fn state(&self) -> String {
        self.job.state()
    }

    pub fn stop(&self) {
        self.job.stop()
    }
}

/// The TVs of this kind on the home network, as JSON [{address, name, ready}]; a few seconds: never on the main thread.
#[uniffi::export]
pub fn tv_install_find(kind: String) -> String {
    gamefa_tvinstall::find_json(&kind)
}

/// Every kind of TV with the ways to get Gamefa on it, step by step in Persian, as JSON [{name, ways: [{kind, title, who, steps,
/// notes, trial, install, code, renew, apps, apps_note, after}]}]. `port`: this app's own page for TVs (`start_tv_server`).
#[uniffi::export]
pub fn tv_install_ways(port: u16) -> String {
    gamefa_tvinstall::ways_json(port)
}
