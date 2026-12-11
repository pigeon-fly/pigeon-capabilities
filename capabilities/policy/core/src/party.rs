//! Approver sets (design.md, "Approver sets"): who must approve a subject before it runs.
//!
//! A [`Party`] is a role in a space: its **owner** (the person, with their passkey) or the
//! owner's **delegate** (a second reviewer the person names, such as the one who approves
//! changes to what the gate runs). An [`ApproverSet`] lists the parties that must each approve
//! the same digest, each by a different approver. The owner of a space also meets a delegate
//! slot of that space (a passkey meets what a delegate's approval meets), but one approver
//! never fills two slots.
//!
//! | Set | Parties |
//! |---|---|
//! | the person | `owner:<space>` |
//! | a delegate | `delegate:<space>` |
//! | the person and a delegate | `owner:<space>`, `delegate:<space>` |
//! | both spaces | `owner:<space>`, `owner:<peer>` |

use std::fmt;
use std::str::FromStr;

use pigeon_kit::address::SpaceRef;
use pigeon_kit::declare::Approvers;
use pigeon_kit::problem::{Problem, Problems, codes};
use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// A role that may approve: written `owner:home-a`, `delegate:home-a`.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Party {
    /// The owner of a space: for a subject in that space, "the person".
    Owner(SpaceRef),
    /// The owner's delegate in a space.
    Delegate(SpaceRef),
}

impl Party {
    /// The space the role is in.
    pub fn space(&self) -> &SpaceRef {
        match self {
            Party::Owner(s) | Party::Delegate(s) => s,
        }
    }

    /// Whether someone holding `held` may fill this slot: the same party, or the owner of the
    /// space for its delegate slot.
    pub fn filled_by(&self, held: &Party) -> bool {
        match (self, held) {
            (a, b) if a == b => true,
            (Party::Delegate(s), Party::Owner(o)) => s == o,
            _ => false,
        }
    }

    /// Parses `owner:<space>` or `delegate:<space>`.
    pub fn parse(s: &str) -> Result<Self, Problems> {
        Party::parse_text(s).map_err(|why| {
            Problems::one(Problem::error(codes::policy::INVALID, why).with("party", s))
        })
    }

    fn parse_text(s: &str) -> Result<Self, String> {
        let (role, space) = s.split_once(':').ok_or_else(|| {
            format!("`{s}` is not a party: write owner:<space> or delegate:<space>")
        })?;
        let space =
            SpaceRef::parse(space).map_err(|_| format!("`{s}`: `{space}` is not a space"))?;
        match role {
            "owner" => Ok(Party::Owner(space)),
            "delegate" => Ok(Party::Delegate(space)),
            other => Err(format!(
                "`{s}`: `{other}` is not a role; use owner or delegate"
            )),
        }
    }

    /// In words, for a card: "the owner of home-a".
    pub fn words(&self) -> String {
        match self {
            Party::Owner(s) => format!("the owner of {s}"),
            Party::Delegate(s) => format!("the delegate of {s}'s owner"),
        }
    }
}

impl fmt::Display for Party {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Party::Owner(s) => write!(f, "owner:{s}"),
            Party::Delegate(s) => write!(f, "delegate:{s}"),
        }
    }
}

impl fmt::Debug for Party {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Party({self})")
    }
}

impl FromStr for Party {
    type Err = Problems;
    fn from_str(s: &str) -> Result<Self, Problems> {
        Party::parse(s)
    }
}

impl Serialize for Party {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for Party {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        Party::parse_text(&String::deserialize(d)?).map_err(serde::de::Error::custom)
    }
}

/// The parties that must each approve, sorted and distinct. Empty: no approval is needed.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct ApproverSet(Vec<Party>);

impl ApproverSet {
    /// No one: nothing to approve.
    pub fn none() -> Self {
        ApproverSet(Vec::new())
    }

    /// A set of `parties`, sorted and distinct.
    pub fn of(parties: impl IntoIterator<Item = Party>) -> Self {
        let mut v: Vec<Party> = parties.into_iter().collect();
        v.sort();
        v.dedup();
        ApproverSet(v)
    }

    /// The person: the owner of `space`.
    pub fn person(space: &SpaceRef) -> Self {
        ApproverSet::of([Party::Owner(space.clone())])
    }

    /// The set a write declares, for a subject in `space` with `peer` as its other space.
    /// `None` when it declares both spaces and names no peer.
    pub fn declared(
        approvers: Approvers,
        space: &SpaceRef,
        peer: Option<&SpaceRef>,
    ) -> Option<Self> {
        Need::from(approvers).resolve(space, peer)
    }

    pub fn parties(&self) -> &[Party] {
        &self.0
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn len(&self) -> usize {
        self.0.len()
    }

    /// Both sets' parties.
    pub fn union(&self, other: &ApproverSet) -> ApproverSet {
        ApproverSet::of(self.0.iter().chain(other.0.iter()).cloned())
    }

    /// The parties not met by `filled`, the slots approvers have filled (one approver, one
    /// slot). Owner slots are matched first, so an owner's approval goes to a delegate slot
    /// only when no owner slot wants it.
    pub fn missing(&self, filled: &[Party]) -> Vec<Party> {
        let mut used = vec![false; filled.len()];
        let mut missing = Vec::new();
        let (owners, delegates): (Vec<&Party>, Vec<&Party>) =
            self.0.iter().partition(|p| matches!(p, Party::Owner(_)));
        for want in owners.into_iter().chain(delegates) {
            let exact = filled
                .iter()
                .enumerate()
                .find(|(i, f)| !used[*i] && *f == want)
                .map(|(i, _)| i);
            let found = exact.or_else(|| {
                filled
                    .iter()
                    .enumerate()
                    .find(|(i, f)| !used[*i] && want.filled_by(f))
                    .map(|(i, _)| i)
            });
            match found {
                Some(i) => used[i] = true,
                None => missing.push(want.clone()),
            }
        }
        missing
    }

    /// Whether `filled` meets every party.
    pub fn met_by(&self, filled: &[Party]) -> bool {
        self.missing(filled).is_empty()
    }

    /// In words: "the owner of home-a and the owner of tenant-a".
    pub fn words(&self) -> String {
        let w: Vec<String> = self.0.iter().map(Party::words).collect();
        match w.len() {
            0 => "no one".into(),
            1 => w[0].clone(),
            _ => format!("{} and {}", w[..w.len() - 1].join(", "), w[w.len() - 1]),
        }
    }
}

/// What a rule asks for, before it is resolved against a subject's spaces.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Need {
    /// The person, with their passkey (`passkey` is accepted as a synonym).
    #[serde(alias = "passkey")]
    Person,
    /// The person's delegate (or the person).
    Delegate,
    /// The person and a delegate, both.
    #[serde(alias = "passkey+delegate")]
    #[serde(rename = "person+delegate")]
    PersonAndDelegate,
    /// The owners of both spaces: the subject's and its peer's.
    BothSpaces,
}

impl From<Approvers> for Need {
    fn from(a: Approvers) -> Self {
        match a {
            Approvers::Person => Need::Person,
            Approvers::PersonAndDelegate => Need::PersonAndDelegate,
            Approvers::BothSpaces => Need::BothSpaces,
        }
    }
}

impl Need {
    /// The parties for a subject in `space` with `peer` as its other space; `None` when both
    /// spaces are needed and there is no peer, or the peer is the space itself.
    pub fn resolve(self, space: &SpaceRef, peer: Option<&SpaceRef>) -> Option<ApproverSet> {
        Some(match self {
            Need::Person => ApproverSet::person(space),
            Need::Delegate => ApproverSet::of([Party::Delegate(space.clone())]),
            Need::PersonAndDelegate => {
                ApproverSet::of([Party::Owner(space.clone()), Party::Delegate(space.clone())])
            }
            Need::BothSpaces => {
                let peer = peer.filter(|p| *p != space)?;
                ApproverSet::of([Party::Owner(space.clone()), Party::Owner(peer.clone())])
            }
        })
    }
}

/// Who approves in place of the owner of a space that has no page of its own: a headless
/// space, whose `approvers` (owners of spaces on other platforms) approve its changes from
/// their own consoles (plan.md F0). Its passkey is never asked for here; theirs is, there.
///
/// For now one approval is enough, so there is one stand-in: [`StandIn::new`] refuses none
/// and more than one. A set the person alone asks for becomes that approver's
/// ([`StandIn::set`]); anything more (a delegate, both spaces) is refused, since a headless
/// space has no delegate of its own and no passkey to add. When it runs, the approver's slot
/// counts as the person's again ([`StandIn::filled`]), so the policy as written decides.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StandIn {
    /// The space whose owner they stand in for: a space on this platform.
    pub space: SpaceRef,
    /// The approver: the owner of a space on another platform.
    pub by: Party,
}

impl StandIn {
    /// The stand-in for the owner of `space` (on this platform) among `approvers`: exactly
    /// one, the owner of a space on another platform. `policy.invalid`, saying why, otherwise.
    pub fn new(space: &SpaceRef, approvers: &[Party]) -> Result<StandIn, Problems> {
        let invalid = |why: String| Problems::one(Problem::error(codes::policy::INVALID, why));
        if !space.is_local() {
            return Err(invalid(format!("{space} is not a space on this platform")));
        }
        let set = ApproverSet::of(approvers.iter().cloned());
        let by = match set.parties() {
            [] => return Err(invalid(format!("{space} names no approvers"))),
            [one] => one.clone(),
            many => {
                return Err(invalid(format!(
                    "{space} names {} approvers: a change here is approved by one, so name one",
                    many.len()
                )));
            }
        };
        match &by {
            Party::Owner(s) if !s.is_local() => Ok(StandIn {
                space: space.clone(),
                by,
            }),
            other => Err(invalid(format!(
                "{other} is not the owner of a space on another platform"
            ))),
        }
    }

    /// The set the stand-in fills for a subject whose policy asks for `set`: the approver
    /// alone, when the set is the person alone; `policy.denied` when it asks for anyone else.
    pub fn set(&self, set: &ApproverSet) -> Result<ApproverSet, Problems> {
        if *set == ApproverSet::person(&self.space) {
            return Ok(ApproverSet::of([self.by.clone()]));
        }
        Err(Problems::one(Problem::error(
            codes::policy::DENIED,
            format!(
                "it needs {}: on {}, which has no page, {} approves for the person alone",
                set.words(),
                self.space,
                self.by
            ),
        )))
    }

    /// The slots `filled` fills as the policy reads them: the approver's as the person's.
    pub fn filled(&self, filled: &[Party]) -> Vec<Party> {
        filled
            .iter()
            .map(|p| {
                if *p == self.by {
                    Party::Owner(self.space.clone())
                } else {
                    p.clone()
                }
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(s: &str) -> Party {
        Party::parse(s).unwrap()
    }

    #[test]
    fn parties_parse_and_print() {
        assert_eq!(p("owner:home-a").to_string(), "owner:home-a");
        assert_eq!(
            p("delegate:tenant-a@platform-b.example.test").space(),
            &SpaceRef::remote("platform-b.example.test", "tenant-a")
        );
        for bad in ["owner", "admin:home-a", "owner:Home"] {
            assert!(Party::parse(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn a_headless_space_s_owner_is_stood_in_for_by_its_one_approver() {
        let home = SpaceRef::local("home-b");
        let by = p("owner:home-a@platform-a.example.test");
        let s = StandIn::new(&home, std::slice::from_ref(&by)).unwrap();
        let person = ApproverSet::person(&home);
        assert_eq!(s.set(&person).unwrap(), ApproverSet::of([by.clone()]));
        // When it runs, the approver's slot is the person's.
        assert!(person.met_by(&s.filled(std::slice::from_ref(&by))));
        assert!(!person.met_by(&s.filled(&[p("owner:home-c@platform-a.example.test")])));
        // More than the person: refused, never widened.
        let both = Need::PersonAndDelegate.resolve(&home, None).unwrap();
        assert!(s.set(&both).is_err());
        // One approver, the owner of a space elsewhere.
        assert!(StandIn::new(&home, &[]).is_err());
        let two = [by.clone(), p("owner:home-c@platform-a.example.test")];
        assert!(
            StandIn::new(&home, &two)
                .unwrap_err()
                .to_string()
                .contains("2 approvers")
        );
        assert!(
            StandIn::new(&home, &[by.clone(), by.clone()]).is_ok(),
            "the same one twice"
        );
        assert!(StandIn::new(&home, &[p("owner:home-c")]).is_err());
        assert!(StandIn::new(&home, &[p("delegate:home-a@platform-a.example.test")]).is_err());
        assert!(
            StandIn::new(
                &SpaceRef::remote("platform-a.example.test", "home-b"),
                &[by]
            )
            .is_err()
        );
    }

    #[test]
    fn sets_are_met_slot_by_slot() {
        let home = SpaceRef::local("home-a");
        let both = Need::PersonAndDelegate.resolve(&home, None).unwrap();
        assert_eq!(
            both.missing(&[p("owner:home-a")]),
            vec![p("delegate:home-a")]
        );
        assert!(!both.met_by(&[p("owner:home-a")]), "one approver, one slot");
        assert!(both.met_by(&[p("delegate:home-a"), p("owner:home-a")]));
        assert!(both.met_by(&[p("owner:home-a"), p("owner:home-a")]));
        let delegate = Need::Delegate.resolve(&home, None).unwrap();
        assert!(
            delegate.met_by(&[p("owner:home-a")]),
            "the owner meets a delegate slot"
        );
        assert!(!delegate.met_by(&[p("owner:tenant-a")]));
        let person = ApproverSet::person(&home);
        assert!(
            !person.met_by(&[p("delegate:home-a")]),
            "a delegate is not the person"
        );
        let peer = SpaceRef::local("tenant-a");
        let two = Need::BothSpaces.resolve(&home, Some(&peer)).unwrap();
        assert_eq!(two.len(), 2);
        assert!(Need::BothSpaces.resolve(&home, None).is_none());
        assert!(Need::BothSpaces.resolve(&home, Some(&home)).is_none());
        assert_eq!(two.words(), "the owner of home-a and the owner of tenant-a");
        assert!(ApproverSet::none().met_by(&[]));
    }
}
