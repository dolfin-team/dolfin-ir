//! Pure SPARQL string builders for instance pickers (Formol's `ReferencePicker`).
//! No leptos, no server types.
//!
//! Subclasses: `VALUES ?t { C + IR descendants } ?instance a ?t`. The store has no
//! guaranteed RDFS inference (`RuleSet::from_profile` enables RDFS only for an empty
//! or `rdfs` profile), so a bare `?instance a <C>` misses subclass instances, and
//! `rdfs:subClassOf*` needs the subclass triples in the store, which is not guaranteed
//! either. Only IR IRIs are interpolated. Limit: a subclass declared only in an import
//! (absent from the IR) is missed; upgrade path `?instance a ?t . ?t rdfs:subClassOf* <C>`.
//!
//! Authorization: every builder takes an [`Access`] (from [`crate::access::access`],
//! which needs a user); a guarded one adds the `canSee` guard on `?instance`.
//! The type system forbids skipping or forging it.
//!
//! ponytail: same query shape as splash-web `forms_public.rs::instances_query`
//! (Agrafe's public instance list); both gate IRIs through [`crate::iri`]. Merge
//! that onto this module later.

use crate::access::{Access, Restriction};
use crate::iri::iri_ref_ok;

/// Max rows Agrafe's public share-link instance list returns. Single definition:
/// splash-web `forms_public::MAX_INSTANCES` aliases it; the picker uses it to tell
/// "list truncated, absence unknown" from "absent".
pub const PUBLIC_LIST_CAP: usize = 200;

/// Quoted SPARQL string literal. Escapes `\` first, then `"` `'` `\n` `\r` `\t`
/// (ECHAR). Doubling the backslash also defeats `\\u0022` / `\\U00000022` (written here with the backslash doubled)
/// codepoint-escape injection: SPARQL decodes those before parsing. The only fn
/// allowed to put untrusted text (search) into a query.
pub fn sparql_string_literal(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for ch in s.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\'' => out.push_str("\\'"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// The display predicate when it is safe to interpolate, else none (no label).
fn display(display_pred: Option<&str>) -> Option<&str> {
    display_pred.filter(|p| iri_ref_ok(p))
}

/// Shared WHERE body: `VALUES ?t { … } ?instance a ?t FILTER(isIRI(?instance))`
/// plus the display `OPTIONAL` (binding `?l`) when `display_pred` is safe. Class
/// IRIs failing [`iri_ref_ok`] are skipped. `r`: the `canSee` guard on
/// `?instance` (`None` = nothing to guard, never "nobody checked").
pub(crate) fn instance_where(class_iris: &[String], display_pred: Option<&str>, r: Option<&Restriction>) -> String {
    let values: String = class_iris.iter().filter(|i| iri_ref_ok(i)).map(|i| format!("<{i}> ")).collect();
    let optional = display(display_pred)
        .map(|p| format!(" OPTIONAL {{ ?instance <{p}> ?l FILTER(isLiteral(?l)) }}"))
        .unwrap_or_default();
    let guard = r.map(|r| format!(" {}", r.node_guard("?instance"))).unwrap_or_default();
    format!("VALUES ?t {{ {values}}} ?instance a ?t FILTER(isIRI(?instance)){guard}{optional}")
}

/// One page of instances, `size + 1` rows so the caller sees whether more exist.
///
/// The search is a `HAVING` (after aggregation), never a pre-group `FILTER`, so it
/// tests the label the row displays (`MIN(?l)`), not any label of the instance.
/// Without a display predicate it matches the full IRI string.
/// ponytail: full-IRI match is a superset of the local name; `CONTAINS` is a full
/// scan, add a text index if classes get big.
pub fn instance_page_query(
    class_iris: &[String],
    display_pred: Option<&str>,
    search: &str,
    offset: usize,
    size: usize,
    access: &Access,
) -> String {
    let body = instance_where(class_iris, display_pred, access.restriction());
    let has_display = display(display_pred).is_some();
    let search = search.trim();
    let having = if search.is_empty() {
        String::new()
    } else {
        let shown = if has_display { "COALESCE(MIN(?l), ?instance)" } else { "?instance" };
        format!(" HAVING (CONTAINS(LCASE(STR({shown})), LCASE({})))", sparql_string_literal(search))
    };
    let (select, order) = if has_display {
        ("SELECT ?instance (MIN(?l) AS ?display)", "ORDER BY ?display ?instance")
    } else {
        ("SELECT ?instance", "ORDER BY ?instance")
    };
    format!(
        "{select} WHERE {{ {body} }} GROUP BY ?instance{having} {order} LIMIT {} OFFSET {offset}",
        size + 1
    )
}

/// The one instance `iri` if it is of a listed class, with its displayed label.
/// `None` when `iri` is unsafe to interpolate. One row at most.
pub fn instance_lookup_query(class_iris: &[String], display_pred: Option<&str>, iri: &str, access: &Access) -> Option<String> {
    instance_lookup_many_query(class_iris, display_pred, &[iri.to_owned()], access).map(|q| q + " LIMIT 1")
}

/// Those of `iris` that are instances of a listed class, with their displayed
/// labels. IRIs unsafe to interpolate are dropped (no instance), duplicates
/// asked once; `None` when none is left.
pub fn instance_lookup_many_query(
    class_iris: &[String],
    display_pred: Option<&str>,
    iris: &[String],
    access: &Access,
) -> Option<String> {
    let mut values: Vec<&str> = Vec::new();
    for i in iris {
        if iri_ref_ok(i) && !values.contains(&i.as_str()) {
            values.push(i);
        }
    }
    if values.is_empty() {
        return None;
    }
    let values: String = values.iter().map(|i| format!("<{i}> ")).collect();
    let select = if display(display_pred).is_some() { "SELECT ?instance (MIN(?l) AS ?display)" } else { "SELECT ?instance" };
    let body = instance_where(class_iris, display_pred, access.restriction());
    Some(format!("{select} WHERE {{ VALUES ?instance {{ {values}}} {body} }} GROUP BY ?instance"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::access::{access, fixture, AccessContract, AuthContext};
    use crate::DolfinIR;

    fn open_parts() -> (AccessContract, AuthContext) {
        (AccessContract::from_ir(&DolfinIR::default()), AuthContext::new("urn:user:t").unwrap())
    }
    // Open access (user, empty contract: injects nothing). These shadow the
    // glob import so the tests below read as before.
    fn instance_page_query(c: &[String], d: Option<&str>, s: &str, o: usize, n: usize) -> String {
        let (k, u) = open_parts();
        super::instance_page_query(c, d, s, o, n, &access(&k, Some(&u)).unwrap())
    }
    fn instance_lookup_query(c: &[String], d: Option<&str>, i: &str) -> Option<String> {
        let (k, u) = open_parts();
        super::instance_lookup_query(c, d, i, &access(&k, Some(&u)).unwrap())
    }
    fn instance_lookup_many_query(c: &[String], d: Option<&str>, i: &[String]) -> Option<String> {
        let (k, u) = open_parts();
        super::instance_lookup_many_query(c, d, i, &access(&k, Some(&u)).unwrap())
    }

    #[test]
    fn instance_list_query_restricted() {
        let k = AccessContract::from_ir(&fixture::ir());
        let u = AuthContext::new("urn:user:u1").unwrap();
        let a = access(&k, Some(&u)).unwrap();
        let cls = vec!["http://ex.org/Par".to_owned()];
        let q = super::instance_page_query(&cls, Some(P), "", 0, 25, &a);
        let l = super::instance_lookup_query(&cls, Some(P), "http://ex.org/i1", &a).unwrap();
        let m = super::instance_lookup_many_query(&cls, Some(P), &["http://ex.org/i1".into()], &a).unwrap();
        for s in ["VALUES ?_user { <urn:user:u1> }", "FILTER NOT EXISTS", "?instance ?_gp ?_user", "(<http://ex.org/Par> <http://ex.org/canSee>)"] {
            assert!(q.contains(s) && l.contains(s) && m.contains(s), "missing {s}: {q}");
        }
        assert_eq!(q.replace(&a.restriction().unwrap().node_guard("?instance"), ""), instance_page_query(&cls, Some(P), "", 0, 25).replacen("FILTER(isIRI(?instance))", "FILTER(isIRI(?instance)) ", 1));
    }

    fn cls() -> Vec<String> {
        vec!["http://ex.org/C".into(), "http://ex.org/Sub".into()]
    }
    const P: &str = "http://ex.org/name";

    #[test]
    fn instance_lookup_many_query_values() {
        let cls = vec!["http://ex.org/Person".to_owned()];
        let q = instance_lookup_many_query(
            &cls,
            None,
            &["http://ex.org/a".into(), "http://ex.org/b".into(), "http://ex.org/a".into(), "http://ex.org/b>x".into()],
        )
        .unwrap();
        assert!(q.contains("<http://ex.org/a>") && q.contains("<http://ex.org/b>"), "{q}");
        assert_eq!(q.matches("<http://ex.org/a>").count(), 1, "{q}");
        assert!(!q.contains("b>x"), "{q}");
        assert!(!q.contains("LIMIT"), "{q}");
        assert!(instance_lookup_many_query(&cls, None, &["http://ex.org/x>y".into()]).is_none());
        assert!(instance_lookup_many_query(&cls, None, &[]).is_none());
        assert!(instance_lookup_many_query(&cls, None, &["h".into()]).is_none());
        let q = instance_lookup_many_query(&cls, None, &["h".into(), "http://ex.org/a".into()]).unwrap();
        assert!(q.contains("VALUES ?instance { <http://ex.org/a> }") && !q.contains("<h>"), "{q}");
    }

    #[test]
    fn instance_list_query_with_display() {
        let q = instance_page_query(&cls(), Some(P), "bob", 50, 25);
        for s in [
            "VALUES ?t",
            "<http://ex.org/Sub>",
            "OPTIONAL",
            "GROUP BY ?instance",
            "HAVING",
            "CONTAINS(LCASE(",
            "ORDER BY ?display ?instance",
            "LIMIT 26",
            "OFFSET 50",
        ] {
            assert!(q.contains(s), "missing {s}: {q}");
        }
        assert!(q.find("HAVING").unwrap() > q.find("GROUP BY").unwrap());
        assert!(!q.contains("FILTER(CONTAINS"));
    }

    #[test]
    fn instance_list_query_search_tests_displayed_label() {
        // Structural only; real-engine behaviour (two-label instance) is confirmed in the beta check.
        let q = instance_page_query(&cls(), Some(P), "x", 0, 25);
        let having = &q[q.find("HAVING").unwrap()..];
        assert!(having.contains("MIN(?l)"), "{q}");
    }

    #[test]
    fn instance_list_query_without_display() {
        let q = instance_page_query(&cls(), None, "x", 0, 25);
        assert!(!q.contains("OPTIONAL") && !q.contains("?display"), "{q}");
        assert!(q.contains("GROUP BY ?instance") && q.contains("ORDER BY ?instance"), "{q}");
    }

    #[test]
    fn instance_list_query_empty_search_has_no_filter() {
        assert!(!instance_page_query(&cls(), Some(P), "   ", 0, 25).contains("HAVING"));
    }

    #[test]
    fn instance_list_query_skips_bad_class_iri() {
        let q = instance_page_query(&["http://ex.org/C>".into(), "http://ex.org/Ok".into()], Some(P), "", 0, 25);
        assert!(q.contains("<http://ex.org/Ok>") && !q.contains("C>"), "{q}");
    }

    #[test]
    fn instance_list_query_skips_bad_display_pred() {
        let q = instance_page_query(&cls(), Some("http://ex.org/p> }"), "", 0, 25);
        assert!(!q.contains("OPTIONAL") && !q.contains("?display"), "{q}");
    }

    #[test]
    fn instance_list_query_lookup_rejects_bad_iri() {
        for bad in [">", "a b", "a\"b", "a{b", "", "h"] {
            assert!(instance_lookup_query(&cls(), Some(P), bad).is_none(), "{bad}");
        }
        let q = instance_lookup_query(&cls(), Some(P), "http://ex.org/i/1").unwrap();
        assert!(q.contains("VALUES ?instance { <http://ex.org/i/1> }") && q.contains("GROUP BY ?instance"), "{q}");
        assert!(q.contains("LIMIT 1"), "{q}");
    }

    /// Index of the first unescaped `"` after the opening quote (ECHAR rules).
    fn first_unescaped_quote(lit: &str) -> usize {
        let b = lit.as_bytes();
        let mut i = 1;
        while i < b.len() {
            match b[i] {
                b'\\' => i += 2,
                b'"' => return i,
                _ => i += 1,
            }
        }
        panic!("unterminated")
    }

    #[test]
    fn instance_list_query_escapes_hostile_search() {
        // A lone backslash, spelled so no tool decodes the codepoint escapes below.
        const BS: char = '\\';
        assert_eq!(sparql_string_literal("a\"b"), r#""a\"b""#);
        assert_eq!(sparql_string_literal("\\"), r#""\\""#);
        assert_eq!(sparql_string_literal("x\ny"), r#""x\ny""#);
        // SPARQL decodes \uXXXX before parsing, so the backslash MUST be doubled.
        assert_eq!(sparql_string_literal(&format!("{BS}u0022}} UNION")), r#""\\u0022} UNION""#);
        for h in ["\"} UNION { ?s ?p ?o } #", &format!("{BS}u0022}} UNION {{ ?s ?p ?o }} #"), &format!("{BS}U00000022}} UNION {{ ?s ?p ?o }} #")] {
            let lit = sparql_string_literal(h);
            assert_eq!(first_unescaped_quote(&lit), lit.len() - 1, "{h}");
            let q = instance_page_query(&cls(), Some(P), h, 0, 25);
            assert_eq!(q.matches("UNION").count(), 1, "{q}");
            let start = q.find(&lit).expect("literal embedded verbatim");
            assert!(q[start..start + lit.len()].contains("UNION"));
        }
    }
}
