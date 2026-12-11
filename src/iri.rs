//! The workspace's one absolute-IRI gate. A low-level primitive: it depends on no
//! other dolfin-ir module, so `access`, `instance_query` and
//! `dolfin_form_ir::load_query::sparql_iri` all call it and cannot drift apart.

/// Ok if `s` is an absolute IRI (RFC 3987, via `oxiri::Iri::parse`); Err carries
/// oxiri's reason. A relative IRI (`h`) is a SPARQL parse error without BASE, so it
/// is rejected. `urn:` and `mailto:` pass (`://` is not required). Whitespace,
/// controls and `<>"{}|^`\` fail the grammar.
pub fn parse_absolute_iri(s: &str) -> Result<(), String> {
    oxiri::Iri::parse(s).map(|_| ()).map_err(|e| e.to_string())
}

/// Safe inside `<…>` (SPARQL IRIREF): an absolute IRI per [`parse_absolute_iri`].
pub fn iri_ref_ok(iri: &str) -> bool {
    parse_absolute_iri(iri).is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn iri_ref_ok_requires_absolute() {
        for ok in ["http://ex.org/a", "urn:x:y", "mailto:a@b.org", "urn:user:u1"] {
            assert!(iri_ref_ok(ok), "{ok}");
        }
        for bad in ["h", "a b", ":x", "1a:b", "", "http://ex.org/a b", "http://ex.org/a>"] {
            assert!(!iri_ref_ok(bad), "{bad}");
        }
        assert!(parse_absolute_iri("h").is_err());
        assert!(parse_absolute_iri("urn:x:y").is_ok());
    }
}
