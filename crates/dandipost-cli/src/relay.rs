//! `dandipost relay ...`: publishing while the computer is off, through a relay
//! in the person's own Cloudflare account (additions 0.19). The Cloudflare
//! token is read from stdin (`--token-from-stdin`) or `DANDIPOST_CLOUDFLARE_TOKEN`,
//! never from a flag, and is kept only in the OS keychain.

use std::io::Read as _;

use anyhow::{Result, bail};
use clap::Subcommand;
use dandipost_core::Dandipost;
use dandipost_core::messages::Msg;
use dandipost_core::relay::{RelayStatus, setup_guide};

use crate::Out;

#[derive(Subcommand)]
pub enum RelayCmd {
    /// What the relay is doing: version, last check-in, posts it holds.
    Status,
    /// How to set it up: the steps and the Cloudflare token link.
    Guide,
    /// Set up the relay in your Cloudflare account and test it.
    Setup {
        /// Read the Cloudflare token from stdin (else `DANDIPOST_CLOUDFLARE_TOKEN`).
        #[arg(long)]
        token_from_stdin: bool,
        /// The account to use, when the token can use several.
        #[arg(long)]
        account: Option<String>,
        /// Replace a relay that another workspace or computer set up in this
        /// account: that one stops, and what it holds is lost.
        #[arg(long)]
        replace: bool,
    },
    /// Reach the relay, run its self-test and bring results home.
    Check,
    /// Deploy the relay this Dandipost carries (same keys, same storage).
    Update,
    /// Take every post back, then delete the relay and what it stored.
    Remove {
        /// Required: removing deletes the relay from your Cloudflare account.
        #[arg(long)]
        yes: bool,
    },
    /// When the relay can't be reached (deleted in Cloudflare, key revoked,
    /// account lost): stop using it and take every post and reply channel
    /// back here without it confirming. Tries the normal removal first.
    Forget {
        /// Required: if the relay is still running it may still send what
        /// it holds, so a post could go out twice.
        #[arg(long)]
        yes: bool,
    },
    /// "Use the relay when possible": on or off.
    Auto {
        #[arg(value_parser = ["on", "off"])]
        state: String,
    },
    /// Where a post is sent from, and why.
    Route { post_id: String },
}

/// What forgetting means, said before it is done.
pub const FORGET_EXPLAINS: &str = "Forgetting stops Dandipost from talking to the relay and takes every post and comment-reply channel it holds back to this computer WITHOUT the relay confirming. If the relay is in fact still running, it may still send what it holds, and a post could go out twice. Posts whose time has passed or is within the next hour come back as needing review; later ones are scheduled here again. Dandipost tries the normal removal first and deletes the relay from Cloudflare if it still can.";

fn status_lines(s: &RelayStatus) -> String {
    if !s.set_up {
        return "No relay is set up. Run `dandipost relay guide` to see how.".into();
    }
    let mut l = vec![
        format!("Relay: {}", s.url.as_deref().unwrap_or("?")),
        format!(
            "Version: {}{}",
            s.deployed_version
                .map(|v| v.to_string())
                .unwrap_or("?".into()),
            if s.update_available {
                format!(
                    " (version {} is available: dandipost relay update)",
                    s.bundled_version
                )
            } else {
                String::new()
            }
        ),
        format!(
            "Use the relay when possible: {}",
            if s.auto { "on" } else { "off" }
        ),
        format!(
            "Last check-in: {}",
            s.last_contact
                .map(|d| d.to_rfc3339())
                .unwrap_or("not yet".into())
        ),
        format!("Posts it holds: {}", s.posts_held),
        format!(
            "Next post: {}",
            s.next_run.as_deref().unwrap_or("nothing waiting")
        ),
        format!(
            "Free plan use: about {} of {} requests a day",
            s.daily_requests_estimate, s.free_requests_per_day
        ),
    ];
    if let Some(b) = &s.bucket {
        l.push(format!("Pictures and videos: from your R2 bucket {b}"));
    }
    if let Some(p) = &s.last_problem {
        l.push(format!("Last problem: {p}"));
    }
    l.join("\n")
}

pub fn token(from_stdin: bool) -> Result<String> {
    let t = if from_stdin {
        let mut s = String::new();
        std::io::stdin().read_to_string(&mut s)?;
        s
    } else {
        std::env::var("DANDIPOST_CLOUDFLARE_TOKEN").unwrap_or_default()
    };
    let t = t.trim().to_string();
    if t.is_empty() {
        bail!(
            "give the Cloudflare token on stdin with --token-from-stdin, or in DANDIPOST_CLOUDFLARE_TOKEN"
        );
    }
    Ok(t)
}

pub async fn run(dandipost: &Dandipost, out: &Out, cmd: RelayCmd) -> Result<()> {
    match cmd {
        RelayCmd::Status => {
            let s = dandipost.relay_status().await?;
            out.print(&s, || status_lines(&s))
        }
        RelayCmd::Guide => {
            let g = setup_guide();
            out.print(&g, || {
                let mut l = vec![g.privacy.clone(), String::new()];
                l.extend(
                    g.steps
                        .iter()
                        .enumerate()
                        .map(|(i, s)| format!("{}. {s}", i + 1)),
                );
                l.push(String::new());
                l.push(format!("Token link: {}", g.token_url));
                l.push(format!("Permissions: {}", g.permissions.join(", ")));
                l.push(g.free_plan.clone());
                l.push(String::new());
                l.push("Then: dandipost relay setup --token-from-stdin".into());
                l.join("\n")
            })
        }
        RelayCmd::Setup {
            token_from_stdin,
            account,
            replace,
        } => {
            let t = token(token_from_stdin)?;
            note!("Setting up your relay and testing it. This takes up to a minute.");
            let s = match dandipost
                .relay_connect(&t, account.as_deref(), replace)
                .await
            {
                Err(e) if e.to_string() == Msg::RelayInUse.to_string() => {
                    bail!("{e}. To replace it anyway, run again with --replace")
                }
                r => r?,
            };
            out.print(&s, || {
                format!("Your relay is set up.\n{}", status_lines(&s))
            })
        }
        RelayCmd::Check => {
            let c = dandipost.relay_check().await?;
            out.print(&c, || {
                let head = if c.ok {
                    "Your relay answered and passed its test.".to_string()
                } else {
                    format!(
                        "Problem: {}",
                        c.problem
                            .as_deref()
                            .unwrap_or("the relay did not pass its test")
                    )
                };
                format!("{head}\n{}", status_lines(&c.status))
            })
        }
        RelayCmd::Update => {
            let s = dandipost.relay_update().await?;
            out.print(&s, || {
                format!("Your relay is up to date.\n{}", status_lines(&s))
            })
        }
        RelayCmd::Remove { yes } => {
            if !yes {
                bail!(
                    "this takes back every post the relay holds and deletes the relay from your Cloudflare account; run again with --yes"
                );
            }
            if let Err(e) = dandipost.relay_remove().await {
                bail!(
                    "{e}\nIf the relay can't be reached any more (deleted in Cloudflare, key revoked, account lost), `dandipost relay forget --yes` takes everything back without it; read `dandipost relay forget` first."
                );
            }
            out.print(&serde_json::json!({"removed": true}), || {
                "Your relay is removed. Its posts are sent from this computer again.".into()
            })
        }
        RelayCmd::Forget { yes } => {
            if !yes {
                let sync = match dandipost.sync_uses_relay().await? {
                    Some(uses) => format!(" {uses}"),
                    None => String::new(),
                };
                bail!("{FORGET_EXPLAINS}{sync} Run again with --yes");
            }
            let f = dandipost.relay_forget().await?;
            out.print(&f, || {
                if f.removed {
                    return "Your relay answered and was removed the normal way. Its posts are sent from this computer again.".into();
                }
                let mut l = vec![format!(
                    "Dandipost forgot your relay. {} post(s) are scheduled on this computer again; {} need review (their time had passed or was within the hour: check the account before sending them).",
                    f.scheduled, f.needs_review
                )];
                if f.reply_channels > 0 {
                    l.push(format!(
                        "{} channel(s) answer comments from this computer again, starting with new comments only.",
                        f.reply_channels
                    ));
                }
                l.push(if f.worker_deleted {
                    "The relay was deleted from your Cloudflare account.".into()
                } else {
                    "Dandipost could not delete the relay from your Cloudflare account. If it still runs there, delete the Worker posta-relay in Cloudflare's dashboard: it may still send what it held.".into()
                });
                l.join("\n")
            })
        }
        RelayCmd::Auto { state } => {
            let on = state == "on";
            dandipost.set_relay_auto(on).await?;
            out.print(&serde_json::json!({"auto": on}), || {
                format!("Use the relay when possible: {state}")
            })
        }
        RelayCmd::Route { post_id } => {
            let (from, reason) = dandipost.relay_route(&post_id).await?;
            out.print(
                &serde_json::json!({"sendFrom": from, "reason": reason}),
                || match &reason {
                    Some(r) => format!("{}: {r}", from.as_str()),
                    None => from.as_str().to_string(),
                },
            )
        }
    }
}
