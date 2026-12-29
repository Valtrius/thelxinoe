//! Stages of the operations the server entrusts to the Docker controller. The controller
//! writes them in its journals and the server follows them, so what a stage means is decided
//! here, once, for both processes.
//!
//! The two processes can run different releases, and journals outlive both. A stage this
//! release doesn't know stays exactly as it was written and counts as unfinished work.

macro_rules! stages {
    ($(#[$doc:meta])* $name:ident { $($stage:ident = $text:literal,)+ }) => {
        $(#[$doc])*
        #[derive(Clone, Debug, PartialEq, Eq)]
        pub enum $name {
            $($stage,)+
            Other(String),
        }
        impl $name {
            pub const ALL: &[Self] = &[$(Self::$stage,)+];
            pub fn as_str(&self) -> &str {
                match self {
                    $(Self::$stage => $text,)+
                    Self::Other(stage) => stage,
                }
            }
            /// The stages `belongs` accepts as a SQL list, for `stage IN (...)`.
            pub fn sql(belongs: impl Fn(&Self) -> bool) -> String {
                Self::ALL
                    .iter()
                    .filter(|stage| belongs(stage))
                    .map(|stage| format!("'{stage}'"))
                    .collect::<Vec<_>>()
                    .join(",")
            }
        }
        impl From<&str> for $name {
            fn from(stage: &str) -> Self {
                match stage {
                    $($text => Self::$stage,)+
                    other => Self::Other(other.into()),
                }
            }
        }
        impl std::fmt::Display for $name {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str(self.as_str())
            }
        }
        impl serde::Serialize for $name {
            fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
                serializer.serialize_str(self.as_str())
            }
        }
        impl<'de> serde::Deserialize<'de> for $name {
            fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
                Ok(Self::from(String::deserialize(deserializer)?.as_str()))
            }
        }
    };
}

stages! {
    /// The update of one Owned service. The server also stores its own stages of an attempt the
    /// controller hasn't accepted yet, such as `queued`.
    ServiceUpdateStage {
        Preparing = "preparing",
        Snapshotting = "snapshotting",
        Preflight = "preflight",
        Ready = "ready",
        RecoverySnapshot = "recovery-snapshot",
        IsolatedLiveValidation = "isolated-live-validation",
        CreatingReplacement = "creating-replacement",
        ReplacementCreated = "replacement-created",
        Activating = "activating",
        RollbackCopying = "rollback-copying",
        RollbackActivating = "rollback-activating",
        RecoveryRequired = "recovery-required",
        Committed = "committed",
        RolledBack = "rolled-back",
        Blocked = "blocked",
        RuntimeFailure = "runtime-failure",
    }
}
impl ServiceUpdateStage {
    /// The attempt ended and no longer owns its service.
    pub fn finished(&self) -> bool {
        matches!(
            self,
            Self::Committed | Self::RolledBack | Self::Blocked | Self::RuntimeFailure
        )
    }
    /// Unfinished, but waiting for a decision instead of working.
    pub fn waiting(&self) -> bool {
        matches!(self, Self::Ready | Self::RecoveryRequired)
    }
    /// Neither the controller nor the server continues the attempt by itself.
    pub fn settled(&self) -> bool {
        self.finished() || self.waiting()
    }
}

stages! {
    /// A backup, and then any restore of its archive.
    BackupStage {
        Queued = "queued",
        Quiescing = "quiescing",
        Snapshotting = "snapshotting",
        Encrypting = "encrypting",
        Archiving = "archiving",
        RestoreQueued = "restore-queued",
        Restoring = "restoring",
        RestoreActivating = "restore-activating",
        ReleaseHandoff = "release-handoff",
        RollbackCopying = "rollback-copying",
        RollbackActivating = "rollback-activating",
        RecoveryRequired = "recovery-required",
        Complete = "complete",
        Failed = "failed",
        Restored = "restored",
        RestoreFailed = "restore-failed",
        Imported = "imported",
    }
}
impl BackupStage {
    pub fn creating(&self) -> bool {
        matches!(
            self,
            Self::Queued
                | Self::Quiescing
                | Self::Snapshotting
                | Self::Encrypting
                | Self::Archiving
        )
    }
    pub fn restoring(&self) -> bool {
        matches!(
            self,
            Self::RestoreQueued | Self::Restoring | Self::RestoreActivating | Self::ReleaseHandoff
        )
    }
    pub fn rolling_back(&self) -> bool {
        matches!(self, Self::RollbackCopying | Self::RollbackActivating)
    }
    pub fn working(&self) -> bool {
        self.creating() || self.restoring() || self.rolling_back()
    }
    /// Nothing is left to continue or recover.
    pub fn finished(&self) -> bool {
        self.archived() || matches!(self, Self::Failed | Self::Imported)
    }
    /// The operation wrote its archive.
    pub fn archived(&self) -> bool {
        matches!(self, Self::Complete | Self::Restored | Self::RestoreFailed)
    }
}

stages! {
    /// The update of the server and its controller, or the restore of an earlier release.
    ServerUpdateStage {
        Preparing = "preparing",
        Snapshotting = "snapshotting",
        Validating = "validating",
        Ready = "ready",
        PreparingActivation = "preparing-activation",
        IsolatedMigration = "isolated-migration",
        CreatingSuccessor = "creating-successor",
        Handoff = "handoff",
        Activating = "activating",
        Recovering = "recovering",
        RestoringRelease = "restoring-release",
        RecoveryRequired = "recovery-required",
        RuntimeFailure = "runtime-failure",
        Committed = "committed",
        Blocked = "blocked",
        Recovered = "recovered",
        Restored = "restored",
        Superseded = "superseded",
    }
}
impl ServerUpdateStage {
    /// The server admits no new work. Validation runs on copies while the restarted server
    /// works, and activation takes its own fresh rollback copy.
    pub fn fenced(&self) -> bool {
        matches!(
            self,
            Self::Preparing
                | Self::Snapshotting
                | Self::PreparingActivation
                | Self::IsolatedMigration
                | Self::CreatingSuccessor
                | Self::Handoff
                | Self::Activating
                | Self::Recovering
                | Self::RestoringRelease
        )
    }
    pub fn working(&self) -> bool {
        self.fenced() || *self == Self::Validating
    }
    /// No restart has to continue the attempt.
    pub fn settled(&self) -> bool {
        matches!(
            self,
            Self::Ready
                | Self::RecoveryRequired
                | Self::RuntimeFailure
                | Self::Committed
                | Self::Blocked
                | Self::Recovered
                | Self::Restored
                | Self::Superseded
        )
    }
    /// The attempt ended without installing its release.
    pub fn failed(&self) -> bool {
        matches!(
            self,
            Self::Blocked
                | Self::Recovered
                | Self::Restored
                | Self::RuntimeFailure
                | Self::RecoveryRequired
        )
    }
}

stages! {
    /// The ownership transfer of a Connected service.
    TransferStage {
        Approved = "approved",
        Stopping = "stopping",
        Copying = "copying",
        Validating = "validating",
        Building = "building",
        Creating = "creating",
        Activating = "activating",
        Activated = "activated",
        Committed = "committed",
        Restoring = "restoring",
        Recovering = "recovering",
        Failed = "failed",
        Suspended = "suspended",
        RecoveryRequired = "recovery-required",
        Complete = "complete",
        Returned = "returned",
        Cancelled = "cancelled",
    }
}
impl TransferStage {
    /// The transfer reached its outcome; nothing remains to continue or recover.
    pub fn finished(&self) -> bool {
        matches!(self, Self::Complete | Self::Returned | Self::Cancelled)
    }
    /// The controller continues from its journal after a restart.
    pub fn resumable(&self) -> bool {
        matches!(
            self,
            Self::Approved
                | Self::Stopping
                | Self::Copying
                | Self::Validating
                | Self::Building
                | Self::Creating
                | Self::Activating
                | Self::Recovering
                | Self::Restoring
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_unknown_stage_is_kept_as_written_and_counts_as_unfinished() {
        let journal = serde_json::json!("sealing");
        let service: ServiceUpdateStage = serde_json::from_value(journal.clone()).unwrap();
        assert!(!service.settled());
        assert_eq!(serde_json::to_value(&service).unwrap(), journal);
        assert!(!BackupStage::from("sealing").finished());
        assert!(!ServerUpdateStage::from("sealing").settled());
        assert!(!TransferStage::from("sealing").finished());
    }

    #[test]
    fn stages_keep_the_names_journals_of_earlier_releases_use() {
        for stage in BackupStage::ALL {
            assert_eq!(BackupStage::from(stage.as_str()), *stage);
        }
        assert_eq!(
            ServiceUpdateStage::sql(ServiceUpdateStage::finished),
            "'committed','rolled-back','blocked','runtime-failure'"
        );
    }

    #[test]
    fn every_server_update_stage_is_either_working_or_settled() {
        for stage in ServerUpdateStage::ALL {
            assert_ne!(stage.working(), stage.settled(), "{stage}");
        }
    }
}
