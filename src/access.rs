//! Authorization rewrite of the instance queries (shape-driven plan Step 10
//! item 1, decision 10.1; design note: Formol-Plan §3.4). Pure, wasm-safe.
//!
//! Contract: a concept with a property named [`CAN_SEE`] (own or inherited),
//! predicate P, is guarded: the user `<urn:user:…>` sees an instance `i` of it
//! only when `i P <urn:user:…>` holds (asserted or rule-derived). A concept
//! with none is unrestricted. [`CAN_EDIT`] is reserved for Step 10 item 2.
//!
//! Fail closed by type: the authenticated builders take an [`Access`], which
//! only [`access`] makes, and only with a user. Neither it nor [`Restriction`]
//! can be built by hand:
//!
//! ```compile_fail
//! let _ = dolfin_ir::access::Access { kind: todo!() };
//! ```
//! ```compile_fail
//! let _ = dolfin_ir::access::AccessContract::default();
//! ```
//! ```compile_fail
//! let _ = dolfin_ir::access::AccessContract { guards: Vec::new() };
//! ```
//! ```compile_fail
//! fn f<'a>(c: &'a dolfin_ir::access::AccessContract, u: &'a dolfin_ir::access::AuthContext) {
//!     let _ = dolfin_ir::access::Restriction { contract: c, user: u };
//! }
//! ```
//! The supported path compiles:
//! ```
//! use dolfin_ir::access::{access, AccessContract, AuthContext};
//! let c = AccessContract::from_ir(&dolfin_ir::DolfinIR::default());
//! let u = AuthContext::new("urn:user:u1").unwrap();
//! assert!(access(&c, Some(&u)).unwrap().restriction().is_none());
//! ```

use std::fmt;

use crate::iri::iri_ref_ok;
use crate::DolfinIR;

/// Prefix of a user's Agrafe IRI (`urn:user:{sub}`, as splash-meta mints it).
pub const USER_IRI_PREFIX: &str = "urn:user:";
/// Property name that declares a concept's visibility predicate.
pub const CAN_SEE: &str = "canSee";
/// Reserved for row-level edit rights; no code reads it yet. Field-level
/// rights are [`FieldRole`] (`#@ form: see/edit`, plan Step 10 decision 10.1a).
pub const CAN_EDIT: &str = "canEdit";

/// The caller's role for field-level rights (`IrFormField::see` / `edit`),
/// ordered weakest first: `Anonymous < Viewer < Editor < Owner`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FieldRole {
    /// A public share-link submit.
    Anonymous,
    Viewer,
    Editor,
    Owner,
}

impl FieldRole {
    /// The one role-name table of `#@ form: see <role>` / `edit <role>`.
    pub const NAMES: [(&'static str, FieldRole); 4] = [
        ("anyone", FieldRole::Anonymous),
        ("viewer", FieldRole::Viewer),
        ("editor", FieldRole::Editor),
        ("owner", FieldRole::Owner),
    ];

    /// [`Self::NAMES`] lookup; an unknown name is `Owner` (fail closed on a typo).
    pub fn parse(s: &str) -> FieldRole {
        Self::NAMES.iter().find(|(n, _)| *n == s.trim()).map_or(FieldRole::Owner, |(_, r)| *r)
    }
}

/// Why no [`Access`] could be had. The texts never echo an IRI or token.
#[derive(Debug, PartialEq, Eq)]
pub enum AccessError {
    /// No signed-in user (no or expired OAuth session).
    NoUser,
    /// Signed in, but the identity could not be read (refresh / userinfo blip).
    IdentityUnavailable,
    /// The identity is not a safe `urn:user:` IRI.
    BadUserIri,
}

impl fmt::Display for AccessError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            AccessError::NoUser => "sign-in required",
            AccessError::IdentityUnavailable => "identity unavailable",
            AccessError::BadUserIri => "invalid user identity",
        })
    }
}

impl std::error::Error for AccessError {}

/// The person a query runs for. [`Self::new`] checks the shape only; it is
/// not authentication. In Formol the IRI comes only from the server-side
/// OAuth session (`session::require_user_iri`), never from client input or
/// the deployment token.
pub struct AuthContext {
    user_iri: String,
}

impl AuthContext {
    pub fn new(iri: &str) -> Result<Self, AccessError> {
        let ok = iri.strip_prefix(USER_IRI_PREFIX).is_some_and(|rest| !rest.is_empty()) && iri_ref_ok(iri);
        if ok { Ok(Self { user_iri: iri.to_owned() }) } else { Err(AccessError::BadUserIri) }
    }

    pub fn user_iri(&self) -> &str {
        &self.user_iri
    }
}

/// No IRI in logs.
impl fmt::Debug for AuthContext {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("AuthContext(..)")
    }
}

/// `(class IRI, canSee predicate IRI)` pairs of a deployment's IR. Built only
/// from the IR ([`Self::from_ir`]): no `Default`, so an empty contract cannot
/// be made up to skip the guard.
#[derive(Debug, Clone)]
pub struct AccessContract {
    guards: Vec<(String, String)>,
    /// Some `(class, canSee)` pair had an IRI failing [`iri_ref_ok`]: the contract
    /// then denies everything ([`DENY_ALL`]) instead of silently dropping the pair.
    /// ponytail: flag parallel to `guards`; a `Guards::{Pairs, Deny}` enum if it grows.
    unsafe_guard: bool,
}

/// Guard of a contract with an unsafe guard IRI: no row passes. An empty
/// `VALUES (?_gt ?_gp) {}` would make `FILTER NOT EXISTS` true, i.e. let all through.
const DENY_ALL: &str = "FILTER(false)";

impl AccessContract {
    /// Per concept: its own [`CAN_SEE`] property, else the nearest ancestor's.
    /// Global over the IR, so a subclass instance listed through its parent's
    /// classes is guarded too. An unsafe guard IRI denies instead of opening:
    /// dropping it could leave no guard, i.e. an `Open` contract.
    /// ponytail: deny-all over every class; per-class denial is the upgrade.
    pub fn from_ir(ir: &DolfinIR) -> Self {
        let (mut guards, bad): (Vec<(String, String)>, Vec<_>) = ir
            .concepts
            .iter()
            .filter_map(|c| {
                std::iter::once(c)
                    .chain(ir.ancestors(c))
                    .find_map(|k| k.properties.iter().find(|p| p.name == CAN_SEE))
                    .map(|p| (c.iri.clone(), p.predicate_iri.clone()))
            })
            .partition(|(c, p)| iri_ref_ok(c) && iri_ref_ok(p));
        guards.sort();
        guards.dedup();
        Self { guards, unsafe_guard: !bad.is_empty() }
    }

    pub fn is_empty(&self) -> bool {
        self.guards.is_empty() && !self.unsafe_guard
    }
}

/// A non-empty contract bound to a user. Only [`access`] / [`read_access`] make one.
#[derive(Debug)]
pub struct Restriction<'a> {
    contract: &'a AccessContract,
    user: &'a AuthContext,
}

impl Restriction<'_> {
    /// `FILTER NOT EXISTS { … }`: `node` has no guarded type for which the
    /// user lacks the grant. Self-contained (its own `VALUES ?_user`): a
    /// top-level binding would be unbound inside nested groups and match
    /// any user. `node` is a builder variable or an already checked `<iri>`,
    /// never client text.
    pub fn node_guard(&self, node: &str) -> String {
        if self.contract.unsafe_guard {
            return DENY_ALL.to_owned();
        }
        let pairs: String = self.contract.guards.iter().map(|(c, p)| format!("(<{c}> <{p}>) ")).collect();
        format!(
            "FILTER NOT EXISTS {{ VALUES ?_user {{ <{}> }} VALUES (?_gt ?_gp) {{ {pairs}}} {node} a ?_gt . FILTER NOT EXISTS {{ {node} ?_gp ?_user }} }}",
            self.user.user_iri
        )
    }
}

/// Proof that a user was checked: what every authenticated query builder takes.
#[derive(Debug)]
pub struct Access<'a> {
    kind: AccessKind<'a>,
}

#[derive(Debug)]
enum AccessKind<'a> {
    /// A user, and a contract that guards nothing.
    Open,
    Guarded(Restriction<'a>),
}

/// One of the two ways to an [`Access`]: no user is [`AccessError::NoUser`],
/// even when the contract is empty (an authenticated route always needs a
/// person). [`read_access`] needs a user only when something is guarded.
pub fn access<'a>(contract: &'a AccessContract, user: Option<&'a AuthContext>) -> Result<Access<'a>, AccessError> {
    let user = user.ok_or(AccessError::NoUser)?;
    let kind = if contract.is_empty() { AccessKind::Open } else { AccessKind::Guarded(Restriction { contract, user }) };
    Ok(Access { kind })
}

/// [`access`] for a read whose user may be unknown (a pasted deployment
/// token, no OAuth user): with no user, `Open` when the contract guards
/// nothing, [`AccessError::NoUser`] otherwise. Never weaker than the guard.
pub fn read_access<'a>(contract: &'a AccessContract, user: Option<&'a AuthContext>) -> Result<Access<'a>, AccessError> {
    match user {
        None if contract.is_empty() => Ok(Access { kind: AccessKind::Open }),
        u => access(contract, u),
    }
}

impl<'a> Access<'a> {
    /// The guard to inject, `None` when there is nothing to guard.
    pub fn restriction(&self) -> Option<&Restriction<'a>> {
        match &self.kind {
            AccessKind::Open => None,
            AccessKind::Guarded(r) => Some(r),
        }
    }
}

/// Test fixtures, also for the dependent crates' tests (they cannot reach the
/// private fields). Builds through [`AccessContract::from_ir`] like real code.
#[doc(hidden)]
pub mod fixture {
    use crate::{DolfinIR, IrConcept, IrProperty, IrValueType};

    /// `http://ex.org/{name}` concept; `can_see` adds a `canSee` property with
    /// predicate `http://ex.org/canSee`.
    pub fn concept(name: &str, parents: &[&str], can_see: bool) -> IrConcept {
        let properties = if can_see {
            vec![IrProperty {
                name: super::CAN_SEE.into(),
                predicate_iri: "http://ex.org/canSee".into(),
                value_type: IrValueType::String,
                required: false,
                min_count: 0,
                max_count: None,
                list: false,
                quantity: None,
            }]
        } else {
            Vec::new()
        };
        IrConcept {
            name: name.into(),
            iri: format!("http://ex.org/{name}"),
            properties,
            parents: parents.iter().map(|p| (*p).into()).collect(),
            ..Default::default()
        }
    }

    /// `Par` (guarded), `Sub : Par`, `Free` (unguarded).
    pub fn ir() -> DolfinIR {
        DolfinIR {
            base_iri: "http://ex.org/".into(),
            concepts: vec![concept("Par", &[], true), concept("Sub", &["Par"], false), concept("Free", &[], false)],
            ..Default::default()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::fixture::ir;
    use super::*;

    fn user() -> AuthContext {
        AuthContext::new("urn:user:u1").unwrap()
    }

    #[test]
    fn permission_role_parse() {
        assert_eq!(FieldRole::parse("zzz"), FieldRole::Owner);
        assert!(FieldRole::Anonymous < FieldRole::Viewer && FieldRole::Viewer < FieldRole::Editor && FieldRole::Editor < FieldRole::Owner);
        for (n, r) in FieldRole::NAMES {
            assert_eq!(FieldRole::parse(n), r);
        }
    }

    #[test]
    fn access_from_ir_inherits_can_see() {
        let c = AccessContract::from_ir(&ir());
        let u = user();
        let a = access(&c, Some(&u)).unwrap();
        let q = a.restriction().unwrap().node_guard("?instance");
        assert!(q.contains("(<http://ex.org/Par> <http://ex.org/canSee>)"), "{q}");
        assert!(q.contains("(<http://ex.org/Sub> <http://ex.org/canSee>)"), "{q}");
        assert!(!q.contains("<http://ex.org/Free>"), "{q}");
        assert!(q.contains("VALUES ?_user { <urn:user:u1> }") && q.contains("?instance ?_gp ?_user"), "{q}");
    }

    #[test]
    fn access_unsafe_guard_iri_fails_closed() {
        let mut ir = ir();
        ir.concepts = vec![super::fixture::concept("bad name", &[], true)]; // iri "http://ex.org/bad name"
        let c = AccessContract::from_ir(&ir);
        assert!(!c.is_empty());
        let u = user();
        let a = access(&c, Some(&u)).unwrap();
        assert_eq!(a.restriction().unwrap().node_guard("?instance"), "FILTER(false)");
        assert!(matches!(read_access(&c, None), Err(AccessError::NoUser)));
    }

    #[test]
    fn access_no_user_is_error() {
        assert!(matches!(access(&AccessContract::from_ir(&ir()), None), Err(AccessError::NoUser)));
        assert!(matches!(access(&AccessContract::from_ir(&DolfinIR::default()), None), Err(AccessError::NoUser)));
    }

    #[test]
    fn read_access_open_without_user_only_when_unguarded() {
        let open = AccessContract::from_ir(&DolfinIR::default());
        assert!(read_access(&open, None).unwrap().restriction().is_none());
        let g = AccessContract::from_ir(&ir());
        assert!(matches!(read_access(&g, None), Err(AccessError::NoUser)));
        let u = user();
        assert!(read_access(&g, Some(&u)).unwrap().restriction().is_some());
    }

    #[test]
    fn access_empty_contract_is_open() {
        let c = AccessContract::from_ir(&DolfinIR::default());
        let u = user();
        assert!(c.is_empty());
        assert!(access(&c, Some(&u)).unwrap().restriction().is_none());
    }

    #[test]
    fn access_bad_user_iri_rejected() {
        for bad in ["urn:user:a> }", "http://x", "urn:user:", "urn:user:a b", ""] {
            assert_eq!(AuthContext::new(bad).err(), Some(AccessError::BadUserIri), "{bad}");
        }
    }

    #[test]
    fn access_debug_hides_iri() {
        let c = AccessContract::from_ir(&ir());
        let u = user();
        let a = access(&c, Some(&u)).unwrap();
        assert!(!format!("{u:?}").contains("u1") && !format!("{a:?}").contains("u1"), "{a:?}");
    }

    #[test]
    fn access_error_display_fixed() {
        for e in [AccessError::NoUser, AccessError::IdentityUnavailable, AccessError::BadUserIri] {
            let s = e.to_string();
            assert!(!s.is_empty() && !s.contains("urn:") && !s.contains("Bearer"), "{s}");
        }
    }
}
