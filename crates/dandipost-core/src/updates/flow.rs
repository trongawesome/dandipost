//! The one place that decides what state an update is in. The updater's
//! results and people's clicks come in as events; everything that shows an
//! update draws [`UpdateFlow::status`]; what to do next comes back as an
//! [`Effect`].
//!
//! What someone asked for is reported to them, failures included. What
//! Dandipost does on its own stays quiet.

use serde::Serialize;

use super::UpdateProgress;

/// What installing takes on this computer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum InstallAccess {
    /// Dandipost can replace itself.
    Free,
    /// The system asks for a password or a permission first.
    Asks,
    /// Dandipost can't: it came as a Linux package, or its folder is read-only.
    /// The person downloads the new version.
    ByHand,
}

/// Why an update failed. The page has the words.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase", tag = "kind", content = "detail")]
pub enum FailureReason {
    Offline,
    ConnectionLost,
    Server,
    DiskFull,
    /// The download doesn't match its signature.
    Damaged,
    /// Running from a disk image or a read-only place.
    MoveApp,
    Other(String),
}

/// Where an update is, the same for everything that shows it.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    tag = "state"
)]
pub enum UpdateStatus {
    Idle,
    /// A check someone asked for is running.
    Checking,
    /// The last check someone asked for found nothing newer.
    UpToDate,
    /// There is a newer version the person has to download.
    Available {
        version: String,
    },
    Downloading {
        version: String,
        progress: UpdateProgress,
    },
    /// Everything has arrived; its signature is being checked.
    Preparing {
        version: String,
    },
    /// Downloaded, and waiting to install.
    Ready {
        version: String,
    },
    /// A restart was asked for, and a post is being sent.
    Waiting {
        version: String,
    },
    Installing {
        version: String,
    },
    /// `version` is `None` when the check failed. `install`: it was ready, so
    /// what failed is installing it.
    Failed {
        version: Option<String>,
        install: bool,
        reason: FailureReason,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub enum UpdateEvent {
    /// Someone clicked a check, or opened the alert.
    Asked,
    /// The daily check.
    Due,
    NothingNewer,
    Found {
        version: String,
        access: InstallAccess,
    },
    Progress(UpdateProgress),
    Downloaded,
    /// Someone saw that it is ready.
    Seen,
    /// Restart, on a ready one. `sending`: a post is being sent now.
    Restart {
        sending: bool,
    },
    /// The person said no to the system's password or permission question.
    Refused,
    Failed(FailureReason),
    /// A while after "up to date".
    ResultExpired,
}

/// What the app has to do next. It reports back with events.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Effect {
    Check,
    Download,
    Install,
}

#[derive(Debug)]
pub struct UpdateFlow {
    status: UpdateStatus,
    /// Ready, and nobody has looked since.
    unseen: bool,
    /// Someone is waiting to hear how this goes.
    asked: bool,
    /// An effect that hasn't reported back yet. There is never more than one.
    working: bool,
}

impl Default for UpdateFlow {
    fn default() -> Self {
        Self {
            status: UpdateStatus::Idle,
            unseen: false,
            asked: false,
            working: false,
        }
    }
}

impl UpdateFlow {
    pub fn status(&self) -> &UpdateStatus {
        &self.status
    }

    pub fn is_unseen(&self) -> bool {
        self.unseen
    }

    #[must_use]
    pub fn handle(&mut self, event: UpdateEvent) -> Option<Effect> {
        use UpdateStatus as S;
        let effect = match event {
            UpdateEvent::Asked => {
                self.asked = true;
                match self.status {
                    // A silent check that is running answers this one too.
                    S::Idle | S::UpToDate | S::Failed { .. } => {
                        self.status = S::Checking;
                        (!self.working).then_some(Effect::Check)
                    }
                    // Looks again: a newer one may be out, or it was installed.
                    S::Available { .. } if !self.working => {
                        self.status = S::Checking;
                        Some(Effect::Check)
                    }
                    _ => None,
                }
            }
            UpdateEvent::Due => match self.status {
                S::Idle | S::UpToDate | S::Available { .. } | S::Failed { .. } if !self.working => {
                    self.asked = false;
                    Some(Effect::Check)
                }
                _ => None,
            },
            UpdateEvent::NothingNewer => {
                self.working = false;
                self.status = if self.asked { S::UpToDate } else { S::Idle };
                None
            }
            UpdateEvent::Found { version, access } => {
                self.working = false;
                if access == InstallAccess::ByHand {
                    self.status = S::Available { version };
                    None
                } else {
                    self.status = S::Downloading {
                        version,
                        progress: UpdateProgress::default(),
                    };
                    Some(Effect::Download)
                }
            }
            UpdateEvent::Progress(progress) => {
                if let S::Downloading { version, .. } = &self.status {
                    let version = version.clone();
                    self.status = if progress.is_complete() {
                        S::Preparing { version }
                    } else {
                        S::Downloading { version, progress }
                    };
                }
                None
            }
            UpdateEvent::Downloaded => {
                self.working = false;
                if let S::Downloading { version, .. } | S::Preparing { version } = &self.status {
                    self.status = S::Ready {
                        version: version.clone(),
                    };
                    self.unseen = true;
                }
                None
            }
            UpdateEvent::Seen => {
                self.unseen = false;
                None
            }
            UpdateEvent::Restart { sending } => match &self.status {
                S::Ready { version } | S::Waiting { version } => {
                    let version = version.clone();
                    self.asked = true;
                    if sending {
                        self.status = S::Waiting { version };
                        None
                    } else {
                        self.status = S::Installing { version };
                        Some(Effect::Install)
                    }
                }
                _ => None,
            },
            UpdateEvent::Refused => {
                self.working = false;
                if let S::Installing { version } = &self.status {
                    self.status = S::Ready {
                        version: version.clone(),
                    };
                }
                None
            }
            UpdateEvent::Failed(reason) => {
                self.working = false;
                let (version, install) = match &self.status {
                    S::Downloading { version, .. } | S::Preparing { version } => {
                        (Some(version.clone()), false)
                    }
                    S::Installing { version } => (Some(version.clone()), true),
                    _ => (None, false),
                };
                self.status = if self.asked {
                    S::Failed {
                        version,
                        install,
                        reason,
                    }
                } else {
                    S::Idle
                };
                None
            }
            UpdateEvent::ResultExpired => {
                if self.status == S::UpToDate {
                    self.status = S::Idle;
                }
                None
            }
        };
        self.working |= effect.is_some();
        if !matches!(self.status, S::Ready { .. }) {
            self.unseen = false;
        }
        effect
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use UpdateEvent as E;
    use UpdateStatus as S;

    fn found(access: InstallAccess) -> UpdateEvent {
        E::Found {
            version: "0.2.0".into(),
            access,
        }
    }

    fn v() -> String {
        "0.2.0".into()
    }

    /// A flow after these events.
    fn after(events: impl IntoIterator<Item = UpdateEvent>) -> UpdateFlow {
        let mut f = UpdateFlow::default();
        for e in events {
            let _ = f.handle(e);
        }
        f
    }

    fn ready() -> UpdateFlow {
        after([E::Due, found(InstallAccess::Free), E::Downloaded])
    }

    #[test]
    fn a_daily_check_is_silent_until_it_finds_something() {
        let mut f = UpdateFlow::default();
        assert_eq!(f.handle(E::Due), Some(Effect::Check));
        assert_eq!(f.status(), &S::Idle);
        assert_eq!(f.handle(E::NothingNewer), None);
        assert_eq!(f.status(), &S::Idle);
    }

    #[test]
    fn a_silent_failure_says_nothing() {
        assert_eq!(
            after([E::Due, E::Failed(FailureReason::Offline)]).status(),
            &S::Idle
        );
        let f = after([
            E::Due,
            found(InstallAccess::Free),
            E::Failed(FailureReason::ConnectionLost),
        ]);
        assert_eq!(f.status(), &S::Idle);
    }

    #[test]
    fn an_asked_check_answers() {
        assert_eq!(after([E::Asked]).status(), &S::Checking);
        assert_eq!(after([E::Asked, E::NothingNewer]).status(), &S::UpToDate);
        assert_eq!(
            after([E::Asked, E::NothingNewer, E::ResultExpired]).status(),
            &S::Idle
        );
        assert_eq!(
            after([E::Asked, E::Failed(FailureReason::Offline)]).status(),
            &S::Failed {
                version: None,
                install: false,
                reason: FailureReason::Offline
            }
        );
    }

    #[test]
    fn asking_during_a_silent_check_starts_no_second_one() {
        let mut f = after([E::Due]);
        assert_eq!(f.handle(E::Asked), None);
        assert_eq!(f.status(), &S::Checking);
        let _ = f.handle(E::NothingNewer);
        assert_eq!(f.status(), &S::UpToDate);
    }

    #[test]
    fn a_found_update_downloads_and_waits() {
        let mut f = after([E::Due]);
        assert_eq!(f.handle(found(InstallAccess::Free)), Some(Effect::Download));
        let half = UpdateProgress {
            received: 5,
            total: Some(10),
            seconds_left: None,
        };
        let _ = f.handle(E::Progress(half));
        assert_eq!(
            f.status(),
            &S::Downloading {
                version: v(),
                progress: half
            }
        );
        let _ = f.handle(E::Progress(UpdateProgress {
            received: 10,
            ..half
        }));
        assert_eq!(f.status(), &S::Preparing { version: v() });
        let _ = f.handle(E::Downloaded);
        assert_eq!(f.status(), &S::Ready { version: v() });
        assert!(f.is_unseen());
        let _ = f.handle(E::Seen);
        assert!(!f.is_unseen());
    }

    #[test]
    fn an_asked_download_that_fails_names_its_version() {
        let f = after([
            E::Asked,
            found(InstallAccess::Free),
            E::Failed(FailureReason::Damaged),
        ]);
        assert_eq!(
            f.status(),
            &S::Failed {
                version: Some(v()),
                install: false,
                reason: FailureReason::Damaged
            }
        );
    }

    #[test]
    fn trying_again_after_a_failure_checks_again() {
        let mut f = after([E::Asked, E::Failed(FailureReason::Server)]);
        assert_eq!(f.handle(E::Asked), Some(Effect::Check));
        assert_eq!(f.status(), &S::Checking);
    }

    #[test]
    fn by_hand_is_offered_and_never_downloaded() {
        let mut f = after([E::Due]);
        assert_eq!(f.handle(found(InstallAccess::ByHand)), None);
        assert_eq!(f.status(), &S::Available { version: v() });
        assert_eq!(f.handle(E::Restart { sending: false }), None);
        // The offer stays on show while the next daily check runs.
        assert_eq!(f.handle(E::Due), Some(Effect::Check));
        assert_eq!(f.status(), &S::Available { version: v() });
    }

    #[test]
    fn a_ready_update_is_left_alone_by_later_checks() {
        let mut f = ready();
        assert_eq!(f.handle(E::Due), None);
        assert_eq!(f.handle(E::Asked), None);
        assert_eq!(f.status(), &S::Ready { version: v() });
    }

    #[test]
    fn a_restart_waits_for_a_post_being_sent() {
        let mut f = ready();
        assert_eq!(f.handle(E::Restart { sending: true }), None);
        assert_eq!(f.status(), &S::Waiting { version: v() });
        assert_eq!(f.handle(E::Restart { sending: true }), None);
        assert_eq!(
            f.handle(E::Restart { sending: false }),
            Some(Effect::Install)
        );
        assert_eq!(f.status(), &S::Installing { version: v() });
        assert_eq!(f.handle(E::Restart { sending: false }), None, "only once");
    }

    #[test]
    fn a_refused_password_leaves_it_ready() {
        let mut f = ready();
        let _ = f.handle(E::Restart { sending: false });
        let _ = f.handle(E::Refused);
        assert_eq!(f.status(), &S::Ready { version: v() });
        assert_eq!(
            f.handle(E::Restart { sending: false }),
            Some(Effect::Install)
        );
    }

    #[test]
    fn a_failed_install_is_always_reported() {
        // The download was silent, but the restart was a click.
        let mut f = ready();
        let _ = f.handle(E::Restart { sending: false });
        let _ = f.handle(E::Failed(FailureReason::DiskFull));
        assert_eq!(
            f.status(),
            &S::Failed {
                version: Some(v()),
                install: true,
                reason: FailureReason::DiskFull
            }
        );
    }

    #[test]
    fn restart_means_nothing_before_it_is_ready() {
        for mut f in [
            UpdateFlow::default(),
            after([E::Asked]),
            after([E::Due, found(InstallAccess::Free)]),
        ] {
            let before = f.status().clone();
            assert_eq!(f.handle(E::Restart { sending: false }), None);
            assert_eq!(f.status(), &before);
        }
    }

    #[test]
    fn the_page_gets_flat_json() {
        let s = serde_json::to_value(S::Failed {
            version: None,
            install: false,
            reason: FailureReason::Other("x".into()),
        })
        .unwrap();
        assert_eq!(
            s,
            serde_json::json!({"state": "failed", "version": null, "install": false,
                "reason": {"kind": "other", "detail": "x"}})
        );
        let s = serde_json::to_value(S::UpToDate).unwrap();
        assert_eq!(s, serde_json::json!({"state": "upToDate"}));
    }
}
