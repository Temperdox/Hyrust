//! Control: what runs the server, for every view at once. Its settings,
//! accounts, keys, logs and statistics were Hyrust's admin pages until
//! Nexus, Vellum and the booru came to live on the same server and what is
//! changed here changed them too (the owner, 2026-12-17). Devices and
//! Experiments are offered here as well, at the rail's foot.

use eframe::egui::{Context, Rect, Ui};
use hyrust_client::Client;

use crate::accounts::AccountsPage;
use crate::audit::AuditPage;
use crate::keys::KeysPage;
use crate::kit::icon::{self, Icon};
use crate::settings::SettingsPage;
use crate::stats::StatsPage;

/// The pages, as the rail lists them: name, icon, hint.
pub const PAGES: [(&str, &Icon, &str); 5] = [
    ("settings", &icon::COG, "settings: network routes, limits, cookies, the library and its backups"),
    ("accounts", &icon::USERS, "accounts: who signs in, sign-up, invites, kicks and bans"),
    ("keys", &icon::ROUND_KEY, "agents & access keys"),
    ("logs", &icon::AUDIT, "logs: what was done, by whom, with undo; and the server's own log"),
    ("statistics", &icon::BAR_CHART, "statistics"),
];

pub struct ControlPage {
    client: Client,
    on: usize,
    // each made when it is first opened, and kept as it was left
    settings: Option<SettingsPage>,
    accounts: Option<AccountsPage>,
    keys: Option<KeysPage>,
    logs: Option<AuditPage>,
    stats: Option<StatsPage>,
}

impl ControlPage {
    pub fn new(client: Client) -> Self {
        Self { client, on: 0, settings: None, accounts: None, keys: None, logs: None, stats: None }
    }

    pub fn on(&self) -> usize {
        self.on
    }

    pub fn open(&mut self, page: usize) {
        self.on = page.min(PAGES.len() - 1);
    }

    /// Files came or went: the counts are read again.
    pub fn nudge(&mut self) {
        if let Some(stats) = &mut self.stats {
            stats.nudge();
        }
    }

    pub fn status(&self) -> String {
        match self.on {
            0 => self.settings.as_ref().map(SettingsPage::status),
            1 => self.accounts.as_ref().map(AccountsPage::status),
            2 => self.keys.as_ref().map(KeysPage::status),
            3 => self.logs.as_ref().map(AuditPage::status),
            _ => self.stats.as_ref().map(StatsPage::status),
        }
        .unwrap_or_default()
    }

    pub fn ui(&mut self, ui: &mut Ui, space: Rect) {
        let (client, ctx): (Client, Context) = (self.client.clone(), ui.ctx().clone());
        match self.on {
            0 => self.settings.get_or_insert_with(|| SettingsPage::new(client, &ctx)).ui(ui, space),
            1 => self.accounts.get_or_insert_with(|| AccountsPage::new(client, &ctx)).ui(ui, space),
            2 => self.keys.get_or_insert_with(|| KeysPage::new(client, &ctx)).ui(ui, space),
            3 => self.logs.get_or_insert_with(|| AuditPage::new(client, &ctx)).ui(ui, space),
            _ => self.stats.get_or_insert_with(|| StatsPage::new(client, &ctx)).ui(ui, space),
        }
    }
}
