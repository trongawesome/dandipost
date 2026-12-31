//! `dandipost updates`: whether there is a newer Dandipost, and the app's
//! automatic updates (`dandipost_core::updates`). Opens no data. Installing is
//! the app's: it replaces itself, and these programs inside it.

use std::path::Path;

use anyhow::Result;
use clap::{Subcommand, ValueEnum};
use dandipost_core::updates;

use crate::Out;

#[derive(Subcommand)]
pub enum UpdatesCmd {
    /// Ask GitHub for the newest version, and compare it with this one.
    Check,
    /// Whether the app looks once a day and downloads what it finds. With
    /// `on` or `off`: change it.
    Automatic { set: Option<OnOff> },
}

#[derive(Clone, Copy, PartialEq, ValueEnum)]
pub enum OnOff {
    On,
    Off,
}

pub async fn run(root: &Path, out: &Out, cmd: UpdatesCmd) -> Result<()> {
    match cmd {
        UpdatesCmd::Check => {
            let r = updates::look(updates::FEED_URL, env!("CARGO_PKG_VERSION")).await?;
            out.print(&r, || r.in_words())
        }
        UpdatesCmd::Automatic { set } => {
            let s = match set {
                Some(v) => updates::set_automatic(root, v == OnOff::On)?,
                None => updates::settings(root),
            };
            out.print(&serde_json::json!({ "automatic": s.automatic }), || {
                if s.automatic {
                    "Automatic updates are on: the app looks once a day.".into()
                } else {
                    "Automatic updates are off: the app looks only when asked.".into()
                }
            })
        }
    }
}
