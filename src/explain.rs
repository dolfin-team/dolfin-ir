//! Wire DTOs of "Why?" on a fact (Agrafe's `explain_fact`, `POST /api/data/:id/explain`).
//! Serde only: builds for wasm32. No axum, oxigraph or splash-web types here.

use serde::{Deserialize, Serialize};

/// A triple's object as the client knows it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum FactObject {
    Iri(String),
    /// Only in proof nodes: a "Why?" target never has a blank node.
    Blank(String),
    /// `datatype` and `lang` both `None`: matched by lexical form against the
    /// stored literals (SPARQL JSON omits `xsd:string` and the table drops
    /// the language tag).
    Literal { value: String, datatype: Option<String>, lang: Option<String> },
}

/// The ground triple to explain.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FactTriple {
    pub s: String,
    pub p: String,
    pub o: FactObject,
}

/// Why one proof node holds. [`Self::chip`] is its text.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ProofKind {
    File,
    Mapping,
    RuntimeData,
    /// A stored fact of unknown origin (the graph name, or live sources).
    Source,
    Closure,
    Rule,
    Builtin,
    Negation,
    Aggregate,
}

impl ProofKind {
    /// The chip text, and the `sg-proof-chip--{chip}` class `dolfin-ui/style/dolfin-suite.css` colours.
    /// Adding a kind means a chip colour there and a row in the docs table
    /// too; `proof_tree_chip_vocabulary` pins the list.
    pub fn chip(self) -> &'static str {
        match self {
            Self::File => "file",
            Self::Mapping => "mapping",
            Self::RuntimeData => "data",
            Self::Source => "source",
            Self::Closure => "closure",
            Self::Rule => "rule",
            Self::Builtin => "builtin",
            Self::Negation => "not",
            Self::Aggregate => "aggregate",
        }
    }

    /// The chip's CSS classes: `sg-proof-chip sg-proof-chip--{chip}`. Single
    /// source for Agrafe's proof panel, why-not tree and the form widgets.
    pub fn chip_class(self) -> String {
        format!("sg-proof-chip sg-proof-chip--{}", self.chip())
    }

    /// Stored and form-writable (`RuntimeData`, `Source`): the only kinds a
    /// premise link may target.
    pub fn form_editable(self) -> bool {
        matches!(self, Self::RuntimeData | Self::Source)
    }
}

/// Where a stored fact comes from: `label` is retox's `Origin` text, `open`
/// the project file it can open (a mapping's source file).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ProofOrigin {
    pub label: String,
    pub open: Option<String>,
}

/// The rule of a rule node: `decl` is the Dolfin name to jump to, `None` for
/// a built-in RDFS/OWL rule or an unlabelled generated one.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ProofRule {
    pub label: String,
    pub decl: Option<String>,
}

/// One line of the proof tree.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ProofNode {
    /// The fact with shortened IRIs (or the condition, for a leaf with no fact).
    pub short: String,
    /// Its full N-Triples form: the tooltip.
    pub full: String,
    pub kind: ProofKind,
    pub rule: Option<ProofRule>,
    pub origin: Option<ProofOrigin>,
    /// Builtin outcome, rule bindings, aggregated values, negated formula.
    pub detail: Option<String>,
    pub children: Vec<ProofNode>,
    /// Children cut at the server's depth/node limits.
    pub truncated: bool,
    /// Rule node whose rule reads the clock (`time:currentTime`), directly or
    /// through a rule it reads: retox's flag, forwarded as-is. Omitted from JSON when false.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub clock_dependent: bool,
    /// The stored fact itself, for premise links: set only on leaves whose
    /// kind is [`ProofKind::form_editable`] and whose subject and object are
    /// not blank nodes; a literal keeps its stored datatype/lang. `full` stays
    /// display-only (never parse it).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fact: Option<FactTriple>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum ExplainStatus {
    Proof(ProofNode),
    /// `k > 0` and fewer than `k + 1` proofs.
    NoMore,
    /// `k == 0` and no proof at all.
    NotDerivable,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node(fact: Option<FactTriple>) -> ProofNode {
        ProofNode {
            short: "s".into(),
            full: "f".into(),
            kind: ProofKind::RuntimeData,
            rule: None,
            origin: None,
            detail: None,
            children: vec![],
            truncated: false,
            clock_dependent: false,
            fact,
        }
    }

    #[test]
    fn fact_triple_lang_literal_round_trip() {
        for (dt, lang) in [(None::<&str>, Some("fr")), (None, None)] {
            let t = FactTriple {
                s: "http://ex/a".into(),
                p: "http://ex/p".into(),
                o: FactObject::Literal {
                    value: "chat".into(),
                    datatype: dt.map(String::from),
                    lang: lang.map(String::from),
                },
            };
            let j = serde_json::to_string(&t).unwrap();
            assert!(!j.contains("XMLSchema#string") && !j.contains("xsd:string"), "{j}");
            let back: FactTriple = serde_json::from_str(&j).unwrap();
            assert_eq!(back, t);
            let FactObject::Literal { datatype, lang: l, .. } = back.o else { panic!() };
            assert_eq!(datatype, dt.map(String::from));
            assert_eq!(l, lang.map(String::from));
        }
    }

    #[test]
    fn proof_node_fact_optional() {
        let j = serde_json::to_string(&node(None)).unwrap();
        assert!(!j.contains("\"fact\""), "{j}");
        assert_eq!(serde_json::from_str::<ProofNode>(&j).unwrap().fact, None);
        let f = FactTriple { s: "http://ex/a".into(), p: "http://ex/p".into(), o: FactObject::Iri("http://ex/b".into()) };
        let n = node(Some(f));
        let back: ProofNode = serde_json::from_str(&serde_json::to_string(&n).unwrap()).unwrap();
        assert_eq!(back, n);
    }

    #[test]
    fn proof_kind_form_editable() {
        use ProofKind::*;
        for k in [RuntimeData, Source] {
            assert!(k.form_editable(), "{k:?}");
        }
        for k in [File, Mapping, Closure, Rule, Builtin, Negation, Aggregate] {
            assert!(!k.form_editable(), "{k:?}");
        }
        assert_eq!(RuntimeData.chip(), "data");
        assert_eq!(Rule.chip_class(), "sg-proof-chip sg-proof-chip--rule");
    }
}
