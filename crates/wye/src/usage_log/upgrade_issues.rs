//! A usage record's `upgrade_issues`: which fields each upgrade-check target
//! would reject, reported and never acted on.
//!
//! The request body's findings, left in an
//! [`UpgradeSlot`](crate::scanned_body::UpgradeSlot) as it was sent
//! ([`crate::scanned_body`]), are matched against each target here, by the
//! writer task, off the request path.

use gateway_core::upgrade::{Findings, Target};
use serde::{Serialize, Serializer, ser::SerializeMap};

/// A usage record's `upgrade_issues`: for each target that would reject the
/// request, the rules it breaks. An empty object: checked, nothing found.
pub(super) struct UpgradeIssues<'a> {
    pub(super) findings: Findings,
    pub(super) targets: &'a [Target],
}

impl UpgradeIssues<'_> {
    /// `(target, rule)` for every issue.
    pub(super) fn iter(&self) -> impl Iterator<Item = (&str, &'static str)> {
        self.targets.iter().flat_map(|target| {
            target
                .issues(self.findings)
                .map(|rule| (target.name(), rule.name()))
        })
    }
}

impl Serialize for UpgradeIssues<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut map = serializer.serialize_map(None)?;
        for target in self.targets {
            if target.issues(self.findings).next().is_some() {
                map.serialize_entry(target.name(), &Rules(self.findings, target))?;
            }
        }
        map.end()
    }
}

/// The rules one target breaks, as a JSON array of names.
struct Rules<'a>(Findings, &'a Target);

impl Serialize for Rules<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_seq(self.1.issues(self.0).map(|rule| rule.name()))
    }
}
