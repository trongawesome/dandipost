//! `dandipost sync ...`: one workspace on several computers, through the
//! person's own relay (additions 0.27). The pairing code opens the whole
//! workspace, sign-ins included: it is read from stdin (`--code-from-stdin`)
//! or `DANDIPOST_PAIRING_CODE`, never from a flag, and printed only by
//! `dandipost sync code`.

use std::io::Read as _;
use std::path::Path;

use anyhow::{Result, bail};
use clap::Subcommand;
use dandipost_core::sync::{Device, KeptVersion, LostComputerSteps, PairingCode, SyncStatus};
use dandipost_core::workspace::{DEFAULT_WORKSPACE_ID, folder_workspace_name};
use dandipost_core::{Dandipost, Workspaces};
use serde_json::json;

use crate::Out;

#[derive(Subcommand)]
pub enum SyncCmd {
    /// Whether this workspace is synced, its computers, and any problem.
    Status,
    /// Turn sync on: sends the workspace, encrypted, to your relay and
    /// bucket. Needs `dandipost relay setup` and a Cloudflare R2 bucket.
    On {
        /// What your other computers call this one (default: its own name).
        #[arg(long, default_value = "")]
        name: String,
    },
    /// Print the pairing code for another computer. It opens the whole
    /// workspace, sign-ins included: treat it like a password.
    Code,
    /// Bring a synced workspace to this computer, as a new workspace. In a
    /// workspace that is here already: take its new code.
    Join {
        /// Read the pairing code from stdin (else `DANDIPOST_PAIRING_CODE`).
        #[arg(long)]
        code_from_stdin: bool,
        /// What your other computers call this one (default: its own name).
        #[arg(long, default_value = "")]
        name: String,
    },
    /// Send and fetch changes now. Dandipost does this by itself every minute.
    Now,
    /// Get a picture or video that isn't on this computer yet, and print
    /// where it is. Posts fetch what they need by themselves.
    Fetch {
        /// Its id from `dandipost media list`.
        media_id: String,
    },
    /// Versions another computer's change replaced, kept for 30 days.
    Versions,
    /// Put a replaced version back (its number from `dandipost sync versions`).
    Restore { number: i64 },
    /// Delete a replaced version before its 30 days are over.
    Discard { number: i64 },
    /// Remove a lost or stolen computer: changes every key, so it gets
    /// nothing new. Your other computers then need a new code.
    Remove {
        /// The computer's name or id.
        computer: String,
        /// Required: your other computers stop syncing until they have the
        /// new code.
        #[arg(long)]
        yes: bool,
    },
    /// What is left to do after a computer was removed.
    Steps {
        /// Everything is done: stop showing the steps.
        #[arg(long)]
        done: bool,
    },
    /// Use a new Cloudflare token, after a computer was removed.
    Token {
        /// Read the token from stdin (else `DANDIPOST_CLOUDFLARE_TOKEN`).
        #[arg(long)]
        token_from_stdin: bool,
    },
    /// Take this workspace off this computer. Your other computers keep it.
    Leave {
        /// Required: the workspace is deleted from this computer.
        #[arg(long)]
        yes: bool,
    },
    /// Turn sync off. Only on the last computer that has the workspace.
    Off,
}

fn code(from_stdin: bool) -> Result<PairingCode> {
    let text = if from_stdin {
        let mut s = String::new();
        std::io::stdin().read_to_string(&mut s)?;
        s
    } else {
        std::env::var("DANDIPOST_PAIRING_CODE").unwrap_or_default()
    };
    if text.trim().is_empty() {
        bail!(
            "give the pairing code on stdin with --code-from-stdin, or in DANDIPOST_PAIRING_CODE. `dandipost sync code` prints it on the other computer"
        );
    }
    Ok(PairingCode::decode(&text)?)
}

/// Joining makes a workspace, so it needs none to be open.
pub async fn join(root: &Path, out: &Out, code_from_stdin: bool, name: &str) -> Result<()> {
    let code = code(code_from_stdin)?;
    note!("Fetching the workspace. This can take a few minutes.");
    let w = Workspaces::at(root).join_synced(&code, name).await?;
    out.print(&w, || {
        format!(
            "The workspace is here as {:?}. Use it with `dandipost workspaces use {:?}`. If the Dandipost app is open, restart it to see the workspace there.",
            w.name(),
            w.name()
        )
    })
}

/// Leaving deletes the folder, so nothing may have it open.
pub async fn leave(dir: &Path, out: &Out, yes: bool) -> Result<()> {
    let folder = folder_workspace_name(dir);
    let root = match &folder {
        Some(_) => dir.parent().and_then(Path::parent).unwrap_or(dir),
        None => dir,
    };
    let ws = Workspaces::at(root);
    let w = ws.get(folder.as_deref().unwrap_or(DEFAULT_WORKSPACE_ID))?;
    if !yes {
        bail!(
            "this deletes the workspace {:?} from this computer, with its posts, media and sign-ins; your other computers keep it. Run again with --yes",
            w.name()
        );
    }
    let w = ws.remove_this_computer(w.id()).await?;
    out.print(&json!({"left": true, "workspace": w.name()}), || {
        format!(
            "{:?} is off this computer. Your other computers keep it.",
            w.name()
        )
    })
}

fn status_lines(s: &SyncStatus) -> String {
    if !s.enabled {
        return "Sync is off. `dandipost sync on` puts this workspace on your other computers too; `dandipost sync join` brings one from another computer here.".into();
    }
    let mut l = vec!["Sync is on. Computers:".to_string()];
    l.extend(s.devices.iter().map(|d| {
        format!(
            "  {}{}{}",
            d.name,
            if d.this_computer {
                " (this computer)".into()
            } else {
                format!(", last seen {}", d.last_seen.to_rfc3339())
            },
            if s.sender.as_ref() == Some(&d.name) {
                ", sends posts"
            } else {
                ""
            }
        )
    }));
    l.push(format!(
        "Last synced: {}",
        s.last_pull_at
            .map(|d| d.to_rfc3339())
            .unwrap_or("not yet".into())
    ));
    if s.waiting > 0 {
        l.push(format!("Changes waiting to be sent: {}", s.waiting));
    }
    if let Some(p) = &s.problem {
        l.push(format!("Problem: {p}"));
    }
    l.join("\n")
}

fn version_line(v: &KeptVersion) -> String {
    let text: String = v.text.split_whitespace().collect::<Vec<_>>().join(" ");
    let short: String = text.chars().take(70).collect();
    format!(
        "{}  {}  replaced from {} on {}  {}",
        v.seq,
        v.kind.as_str(),
        v.device_name,
        v.kept_at.to_rfc3339(),
        if short.len() < text.len() {
            format!("{short}…")
        } else {
            short
        }
    )
}

fn step_lines(s: &LostComputerSteps) -> String {
    let mut l = Vec::new();
    if !s.finished {
        l.push(format!(
            "Removing {} stopped halfway. Run `dandipost sync remove` again.",
            s.computer
        ));
        return l.join("\n");
    }
    l.push(format!(
        "{} is removed and gets nothing new. It keeps what it has, so also:",
        s.computer
    ));
    if !s.new_token {
        l.push(format!(
            "- Make a new Cloudflare token: {}\n  Then: dandipost sync token --token-from-stdin",
            s.token_url
        ));
    }
    if s.old_token_works != Some(false) {
        l.push("- Delete the old token in Cloudflare.".into());
    }
    if !s.waiting.is_empty() {
        l.push(format!(
            "- Give the new code (`dandipost sync code`) to: {}",
            s.waiting.join(", ")
        ));
    }
    l.push("- Sign it out of your accounts on each platform, then connect them again here.".into());
    l.push("When everything is done: dandipost sync steps --done".into());
    l.join("\n")
}

/// Another computer of the workspace, by name or id.
fn find<'a>(devices: &'a [Device], want: &str) -> Result<&'a Device> {
    let others: Vec<&Device> = devices.iter().filter(|d| !d.this_computer).collect();
    let want = want.trim().to_lowercase();
    let found: Vec<&&Device> = others
        .iter()
        .filter(|d| d.id == want || d.name.to_lowercase() == want)
        .collect();
    let list = || {
        others
            .iter()
            .map(|d| format!("{} ({})", d.name, d.id))
            .collect::<Vec<_>>()
            .join(", ")
    };
    match found[..] {
        [d] => Ok(d),
        [] if others.is_empty() => bail!("no other computer has this workspace"),
        [] => bail!("no other computer is called that. Computers: {}", list()),
        _ => bail!("several computers have that name; use the id: {}", list()),
    }
}

pub async fn run(dandipost: &Dandipost, out: &Out, cmd: SyncCmd) -> Result<()> {
    match cmd {
        SyncCmd::Status => {
            let s = dandipost.sync_status().await?;
            out.print(&s, || status_lines(&s))
        }
        SyncCmd::On { name } => {
            // The code stays out of terminals and logs unless asked for.
            dandipost.sync_turn_on(&name).await?;
            let s = dandipost.sync_status().await?;
            out.print(&s, || {
                format!(
                    "{}\n`dandipost sync code` prints the code for another computer.",
                    status_lines(&s)
                )
            })
        }
        SyncCmd::Code => {
            let code = dandipost.sync_pairing_code().await?.encode();
            if !out.json {
                note!(
                    "This code opens the whole workspace, sign-ins included. Move it with a password manager or AirDrop, not by email or chat."
                );
            }
            out.print(&json!({ "code": code }), || code.clone())
        }
        SyncCmd::Now => {
            let tried = dandipost.sync_now().await;
            let s = dandipost.sync_status().await?;
            if let Err(e) = tried {
                bail!("{e}");
            }
            out.print(&s, || status_lines(&s))
        }
        SyncCmd::Fetch { media_id } => {
            let path = dandipost.sync_fetch_media(&media_id).await?;
            if !path.exists() {
                bail!("this file isn't on this computer, and the workspace isn't synced");
            }
            out.print(&json!({"id": media_id, "path": path}), || {
                path.display().to_string()
            })
        }
        SyncCmd::Versions => {
            let all = dandipost.sync_kept_versions().await?;
            out.print(&all, || {
                if all.is_empty() {
                    "No replaced versions.".into()
                } else {
                    all.iter().map(version_line).collect::<Vec<_>>().join("\n")
                }
            })
        }
        SyncCmd::Restore { number } => {
            dandipost.sync_restore_previous(number).await?;
            out.print(&json!({"restored": number}), || {
                "Put back. The version it replaces is kept in its place.".into()
            })
        }
        SyncCmd::Discard { number } => {
            dandipost.sync_discard_previous(number).await?;
            out.print(&json!({"discarded": number}), || "Deleted.".into())
        }
        SyncCmd::Remove { computer, yes } => {
            let s = dandipost.sync_status().await?;
            let d = find(&s.devices, &computer)?;
            if !yes {
                bail!(
                    "if you still have {:?}, run `dandipost sync leave` there instead: your other computers then keep syncing. If it is lost, this changes every key, and your other computers need the new code. Run again with --yes",
                    d.name
                );
            }
            let steps = dandipost.sync_remove_lost(&d.id).await?;
            out.print(&steps, || step_lines(&steps))
        }
        SyncCmd::Steps { done } => {
            if done {
                dandipost.sync_lost_computer_done().await?;
            }
            let steps = dandipost.sync_lost_computer().await?;
            out.print(&steps, || match &steps {
                Some(s) => step_lines(s),
                None => "Nothing is left to do.".into(),
            })
        }
        SyncCmd::Token { token_from_stdin } => {
            let t = crate::relay::token(token_from_stdin)?;
            dandipost.sync_set_cloudflare_token(&t).await?;
            out.print(&json!({"saved": true}), || {
                "Dandipost uses the new token. Your other computers need the new code: dandipost sync code"
                    .into()
            })
        }
        SyncCmd::Off => {
            dandipost.sync_turn_off().await?;
            out.print(&json!({"enabled": false}), || {
                "Sync is off. The workspace stays on this computer.".into()
            })
        }
        SyncCmd::Join { .. } | SyncCmd::Leave { .. } => unreachable!("handled before opening"),
    }
}
