//! Approval modes of a loop. A node may only NARROW the loop's mode, and the loop's mode may only narrow the user's own
//! setting: the effective mode of a step is the strictest of the three, never a wider one.

use serde::{Deserialize, Serialize};

/// The permission ladder, with the wire names of the IDE's run modes (`readOnly`, `ask`, `edit`, `automatic`, `bypass`).
/// Never compare the derived `Ord`; use [`ApprovalMode::level`]. `bypass` exists so the user's own setting can be read, but a
/// loop file may never ask for it (validation refuses it).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "camelCase")]
pub enum ApprovalMode {
    ReadOnly,
    Ask,
    Edit,
    Automatic,
    Bypass,
}

impl ApprovalMode {
    /// 0 readOnly, 1 ask, 2 edit, 3 automatic, 4 bypass: a higher level asks the person less.
    pub fn level(self) -> u8 {
        match self {
            ApprovalMode::ReadOnly => 0,
            ApprovalMode::Ask => 1,
            ApprovalMode::Edit => 2,
            ApprovalMode::Automatic => 3,
            ApprovalMode::Bypass => 4,
        }
    }

    /// Whether `self` is at most as permissive as `wider`.
    pub fn narrows(self, wider: ApprovalMode) -> bool {
        self.level() <= wider.level()
    }

    /// The stricter of two modes.
    pub fn min(self, other: ApprovalMode) -> ApprovalMode {
        if self.level() <= other.level() {
            self
        } else {
            other
        }
    }
}

/// The mode a step really runs in: the user's setting, narrowed by the loop's mode, narrowed by the node's own mode.
/// A loop or node that asks for more than its parent gets the parent's mode (validation reports it as an error before a
/// loop can be saved; this function is the second, runtime layer). Bypass is never the result of a loop: it is lowered to
/// Automatic.
pub fn effective_mode(
    user: ApprovalMode,
    loop_mode: ApprovalMode,
    node_mode: Option<ApprovalMode>,
) -> ApprovalMode {
    let m = user.min(loop_mode).min(node_mode.unwrap_or(loop_mode));
    if m == ApprovalMode::Bypass {
        ApprovalMode::Automatic
    } else {
        m
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL: [ApprovalMode; 5] = [
        ApprovalMode::ReadOnly,
        ApprovalMode::Ask,
        ApprovalMode::Edit,
        ApprovalMode::Automatic,
        ApprovalMode::Bypass,
    ];

    #[test]
    fn the_effective_mode_is_never_wider_than_any_of_its_parents() {
        for u in ALL {
            for l in ALL {
                for n in ALL.into_iter().map(Some).chain([None]) {
                    let e = effective_mode(u, l, n);
                    assert!(
                        e.narrows(u) || u == ApprovalMode::Bypass && e == ApprovalMode::Automatic,
                        "{u:?} {l:?} {n:?} -> {e:?}"
                    );
                    assert!(
                        e.narrows(l) || l == ApprovalMode::Bypass && e == ApprovalMode::Automatic
                    );
                    if let Some(n) = n {
                        assert!(
                            e.narrows(n)
                                || n == ApprovalMode::Bypass && e == ApprovalMode::Automatic
                        );
                    }
                    assert_ne!(e, ApprovalMode::Bypass);
                }
            }
        }
    }

    #[test]
    fn a_node_cannot_widen_the_loop_and_the_loop_cannot_widen_the_user() {
        assert_eq!(
            effective_mode(
                ApprovalMode::Ask,
                ApprovalMode::Automatic,
                Some(ApprovalMode::Automatic)
            ),
            ApprovalMode::Ask
        );
        assert_eq!(
            effective_mode(
                ApprovalMode::Automatic,
                ApprovalMode::Edit,
                Some(ApprovalMode::Automatic)
            ),
            ApprovalMode::Edit
        );
        assert_eq!(
            effective_mode(
                ApprovalMode::Automatic,
                ApprovalMode::Automatic,
                Some(ApprovalMode::ReadOnly)
            ),
            ApprovalMode::ReadOnly
        );
        assert_eq!(
            effective_mode(ApprovalMode::Bypass, ApprovalMode::Bypass, None),
            ApprovalMode::Automatic
        );
    }

    #[test]
    fn the_wire_names_match_the_ide() {
        assert_eq!(
            serde_json::to_string(&ApprovalMode::ReadOnly).unwrap(),
            "\"readOnly\""
        );
        assert_eq!(
            serde_json::from_str::<ApprovalMode>("\"automatic\"").unwrap(),
            ApprovalMode::Automatic
        );
        assert!(serde_json::from_str::<ApprovalMode>("\"auto\"").is_err());
    }
}
