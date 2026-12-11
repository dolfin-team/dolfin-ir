//! Dolfin IR DTOs shared by Agrafe (`splash-web`, which compiles them) and
//! Formol (which reads them over HTTP). Serde only, so it builds for wasm.

use serde::{Deserialize, Serialize};

/// `concept_iri` of a [`IrValueType::Reference`] to any IRI (a range-less object property).
pub const OWL_THING: &str = "http://www.w3.org/2002/07/owl#Thing";

/// Intermediate representation of a compiled Dolfin schema.
/// Stored as JSON in the MetaStore and used by the API gateway for triple validation.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct DolfinIR {
    /// Base IRI for this schema's vocabulary (e.g. `https://example.org/schema/{dep_id}#`).
    pub base_iri: String,
    pub concepts: Vec<IrConcept>,
    /// Declared `p inverse of q` pairs as predicate IRIs `(p, q)`, from either
    /// a `has p` line or a top-level `property p`. No closure over chains.
    #[serde(default)]
    pub inverses: Vec<(String, String)>,
}

impl DolfinIR {
    /// Concept a bare name used by `from` (e.g. one of its `parents`) refers to,
    /// with the field-type rule of Agrafe's `compile_project_to_ir`: the concept of that
    /// name in `from`'s own file, else one from another file (last wins).
    pub fn resolve_concept(&self, from: &IrConcept, name: &str) -> Option<&IrConcept> {
        let named = self.concepts.iter().filter(|c| c.name == name);
        named.clone().find(|c| c.file == from.file).or_else(|| named.last())
    }

    /// `c`'s transitive ancestors, nearest first (BFS), each once by IRI;
    /// parents [`Self::resolve_concept`] cannot find are skipped, cycles stop.
    /// `c` itself is not included. Property dedup over this walk differs per
    /// consumer: `sparnatural_config::own_and_inherited_properties` (by
    /// predicate), `forms_public::Scope::kept_inherited` and Formol's
    /// `form_layout::lineage` (by name or predicate). See [`Self::descendants`]
    /// for the inverse.
    pub fn ancestors<'a>(&'a self, c: &'a IrConcept) -> Vec<&'a IrConcept> {
        let mut seen = std::collections::HashSet::from([c.iri.as_str()]);
        let mut queue = std::collections::VecDeque::from([c]);
        let mut out = Vec::new();
        while let Some(cur) = queue.pop_front() {
            for parent in cur.parents.iter().filter_map(|n| self.resolve_concept(cur, n)) {
                if seen.insert(parent.iri.as_str()) {
                    out.push(parent);
                    queue.push_back(parent);
                }
            }
        }
        out
    }

    /// `c`'s transitive descendants, nearest first (BFS), each once by IRI:
    /// `d` is a child of `x` when one of `d.parents` [`Self::resolve_concept`]s
    /// to `x`'s IRI (the rule of [`Self::ancestors`], inverted). `c` itself is
    /// not included; cycles stop.
    pub fn descendants<'a>(&'a self, c: &'a IrConcept) -> Vec<&'a IrConcept> {
        // Parents resolved once per call, not once per BFS level.
        // ponytail: still O(n² · parents) per call (`resolve_concept` scans);
        // keep a children index on the IR if callers loop over every concept.
        let resolved: Vec<Vec<&str>> = self
            .concepts
            .iter()
            .map(|d| d.parents.iter().filter_map(|n| self.resolve_concept(d, n)).map(|p| p.iri.as_str()).collect())
            .collect();
        let mut seen = std::collections::HashSet::from([c.iri.as_str()]);
        let mut queue = std::collections::VecDeque::from([c.iri.as_str()]);
        let mut out = Vec::new();
        while let Some(cur) = queue.pop_front() {
            for (d, parents) in self.concepts.iter().zip(&resolved) {
                if parents.contains(&cur) && seen.insert(d.iri.as_str()) {
                    out.push(d);
                    queue.push_back(d.iri.as_str());
                }
            }
        }
        out
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(remote = "Self")]
pub struct IrConcept {
    pub name: String,
    pub iri: String,
    pub properties: Vec<IrProperty>,
    /// Names of direct parent concepts. Absent in IRs compiled before this field.
    #[serde(default)]
    pub parents: Vec<String>,
    /// Dotted module of the defining file (`model` for `model.dlf`), as the
    /// linter's "Did you mean 'model.Airport'?" writes it. Absent in older IRs.
    #[serde(default)]
    pub module: String,
    /// Package-relative path of the defining file. Absent in older IRs.
    #[serde(default)]
    pub file: String,
    /// Form layout for this concept — always present; auto-layout (Formol-Plan.md
    /// §4.5) when the source has no `#@form` annotation at all.
    #[serde(default)]
    pub form: IrFormLayout,
    /// `one of:` individuals in declaration order, so a form can list them
    /// before they exist in the data graph. Empty for an open concept.
    #[serde(default)]
    pub variants: Vec<IrVariant>,
    /// `equivalent to` expressions, re-parseable Display (names as written,
    /// like `parents`). Absent in older IRs.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub equivalent_to: Vec<String>,
    /// `rowl::ConceptDef::inferred_by_rule`. Approximate: a rule 911c skips
    /// later still reads true, and the condition form (`equivalent to T` +
    /// `[ … ]`, which gets a rule too) reads false. Absent in older IRs.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub inferred_by_rule: bool,
}

impl IrConcept {
    /// IRs compiled before [`IrValueType::Quantity`] gave quantity fields the
    /// `reference` widget: a quantity field always gets `number`. Applied on
    /// load, and by the IR compiler to an explicit `widget reference`.
    pub fn fix_quantity_widgets(&mut self) {
        for f in &mut self.form.fields {
            if f.widget == IrFormWidget::Reference
                && self.properties.iter().any(|p| p.name == f.property && p.quantity.is_some())
            {
                f.widget = IrFormWidget::Number;
            }
        }
    }
}

impl Serialize for IrConcept {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        IrConcept::serialize(self, s)
    }
}

impl<'de> Deserialize<'de> for IrConcept {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let mut c = IrConcept::deserialize(d)?;
        c.fix_quantity_widgets();
        Ok(c)
    }
}

/// One `one of:` individual of a closed concept.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IrVariant {
    /// Identifier in the source (`A` in `A [code "A"]`).
    pub name: String,
    /// Same IRI as irukame's Turtle: `{namespace}{Concept}_{name}`.
    pub iri: String,
    /// `#@glossary` preferred label, else `name`.
    pub label: String,
}

/// Form layout for one concept, resolved from `#@form`/`#@glossary` annotations
/// plus structural defaults (Formol-Plan.md §4.3/§4.5/§9). Every `IrConcept`
/// carries a fully-resolved `form` — there is no "explicit vs. auto-layout"
/// distinction visible to consumers.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct IrFormLayout {
    pub title: String,
    /// Explicit `#@ form: display <property>` override only (§5.2). `None`
    /// means "no override" — the fallback chain that picks a display property
    /// when this is absent is a Formol-side (M1) concern, not resolved here.
    pub display_property: Option<String>,
    pub fields: Vec<IrFormField>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct IrFormField {
    pub property: String,
    pub label: String,
    pub placeholder: Option<String>,
    pub help: Option<String>,
    pub widget: IrFormWidget,
    pub row: u32,
    pub col: u32,
    pub group: Option<String>,
    /// `sh:defaultValue` of the field's property shape (several for a
    /// multi-valued field). Create mode only. From `#@form default`
    /// (`irukame::form`), else from the derived FormSpec at deploy.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub default_value: Vec<IrTerm>,
    /// The order of the values is meaningful; the editor offers move up/down.
    /// Not set by any deriver yet.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub ordered: bool,
    /// `#@ form: see <role>`: below this role the field is hidden. `None`:
    /// everyone sees it. Read through `dolfin_form_ir::field_access` only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub see: Option<access::FieldRole>,
    /// `#@ form: edit <role>`: below this role the field is read-only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub edit: Option<access::FieldRole>,
}

/// Datatype of every literal that has a language tag.
pub const RDF_LANG_STRING: &str = "http://www.w3.org/1999/02/22-rdf-syntax-ns#langString";

/// RDF term, re-exported by `dolfin-form-ir` as `Term`. Nothing else: also
/// used inside its `Constraint::In` / `Constraint::HasValue`, so it can never
/// hold a draft (that lives in `FieldValue::Draft`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum IrTerm {
    Iri { value: String },
    BlankNode { id: String },
    /// `datatype` is always set. INVARIANT: `lang` is `Some` iff
    /// `datatype == RDF_LANG_STRING`. Build with [`IrTerm::literal`] /
    /// [`IrTerm::lang_literal`] to keep it; deserialization does not enforce it
    /// (tolerant reader).
    Literal {
        value: String,
        datatype: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        lang: Option<String>,
    },
}

impl IrTerm {
    pub fn iri(v: impl Into<String>) -> Self {
        IrTerm::Iri { value: v.into() }
    }

    pub fn literal(v: impl Into<String>, datatype: impl Into<String>) -> Self {
        IrTerm::Literal { value: v.into(), datatype: datatype.into(), lang: None }
    }

    /// Sets `datatype` to [`RDF_LANG_STRING`].
    pub fn lang_literal(v: impl Into<String>, lang: impl Into<String>) -> Self {
        IrTerm::Literal { value: v.into(), datatype: RDF_LANG_STRING.into(), lang: Some(lang.into()) }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IrFormWidget {
    #[default]
    Text,
    Textarea,
    Email,
    Number,
    Checkbox,
    Select,
    Radio,
    Date,
    Time,
    DateTime,
    Duration,
    Reference,
    /// OWL-Time interval (`time:Interval` / `time:ProperInterval`): start and
    /// end date or date-time. Appended last: serde name `interval`.
    Interval,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(remote = "Self")]
pub struct IrProperty {
    pub name: String,
    pub predicate_iri: String,
    /// For a `list of T` field, the element type `T`; the value is one `rdf:List`.
    pub value_type: IrValueType,
    /// `min_count >= 1` (kept for compatibility; equals it since 2026-11-21).
    pub required: bool,
    /// `sh:minCount` of the field (`HasDeclaration::bounds`). 0 in IRs
    /// compiled before this field; a bare field compiles to 1, `optional` to 0.
    #[serde(default)]
    pub min_count: u32,
    /// `sh:maxCount` of the field; `None` is unbounded (and the value in IRs
    /// compiled before this field).
    #[serde(default)]
    pub max_count: Option<u32>,
    /// `list of T`: the value is one `rdf:List` node of `value_type` members.
    /// Absent (false) in IRs compiled before this field, and for other fields.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub list: bool,
    /// A quantity field (`has x: length`, legacy `has x: Length`, or `list of`
    /// them): its dimension and suggested units. Set iff `value_type` is
    /// [`IrValueType::Quantity`]. Absent in IRs compiled before this field, and
    /// for other fields.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub quantity: Option<IrQuantity>,
}

impl Serialize for IrProperty {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        IrProperty::serialize(self, s)
    }
}

/// IRs compiled before [`IrValueType::Quantity`] carry `reference` + `quantity`
/// for a quantity field: loaded as `Quantity`. IRs compiled before the count
/// fields get `min_count` back from `required`.
impl<'de> Deserialize<'de> for IrProperty {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let mut p = IrProperty::deserialize(d)?;
        if p.quantity.is_some() && matches!(p.value_type, IrValueType::Reference { .. }) {
            p.value_type = IrValueType::Quantity;
        }
        // IRs cached before the count fields load as (0, None); their
        // `required` came from rules where it already meant min >= 1.
        p.min_count = p.min_count.max(u32::from(p.required));
        Ok(p)
    }
}

/// Unit info of an [`IrValueType::Quantity`] field. The value is a literal
/// whose datatype is a unit IRI whose dimension is `dimension_canonical`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct IrQuantity {
    /// Dimension name as written, e.g. `"Length"`.
    pub dimension: String,
    /// `Dimensions::canonical_string`, e.g. `"L1"`: the `dq:dimension` the
    /// SHACL shape checks.
    pub dimension_canonical: String,
    /// Suggested units, SI first (`dolfin_units::units_for_dimension`). Not
    /// exhaustive: any unit of this dimension is accepted (`km/h`, user units).
    pub units: Vec<IrUnit>,
    /// Namespace of the unit datatypes QUDT lacks (`irukame::unit_namespace`),
    /// where `/triples` mints `<unit_ns>unit/<canonical>` for a legacy unit.
    /// Empty in IRs compiled before it.
    #[serde(default)]
    pub unit_ns: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct IrUnit {
    /// Unit datatype IRI as the compiled Turtle writes it
    /// (`dolfin_units::canonical_datatype_iri`): QUDT, else `<unit_ns>unit/…`.
    pub iri: String,
    /// Display symbol, e.g. `"km"`, `"m/s"`.
    pub symbol: String,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum IrValueType {
    String,
    Int,
    Float,
    Boolean,
    /// `xsd:date` / `xsd:time` / `xsd:dateTime` / `xsd:duration`, sent as a
    /// JSON string in that type's lexical form. IRs compiled before these
    /// variants carry `string` for such fields, which stays valid.
    Date,
    Time,
    DateTime,
    Duration,
    /// A quantity literal (`has w: mass`, legacy `has w: Mass`): its unit info
    /// is `IrProperty::quantity`. IRs compiled before this variant carry
    /// `Reference` + `quantity`, loaded as this.
    Quantity,
    /// IRI of the referenced concept.
    Reference { concept_iri: String },
    /// `or` / `and` / `not` class expression over concepts.
    ClassExpr { expr: ClassExpr },
    /// `rdf:langString`: text plus a BCP 47 tag, sent as `{"value", "lang"}`.
    /// The Dolfin `langstring` primitive, `has x: rdf:langString` and
    /// literal-only unions with either (`(langstring or string)`) compile to
    /// it, as does the Form IR (`xsd::literal_type(rdf:langString)`). Older
    /// builds read it as `Other`.
    LangString,
    /// Any kind newer than this build, so one unknown field does not fail the
    /// whole IR. Agrafe never emits it; its `/triples` check rejects values of it.
    #[serde(other)]
    Other,
}

impl IrValueType {
    /// The `xsd:` local name of a temporal kind, `None` otherwise.
    pub fn temporal_xsd(&self) -> Option<&'static str> {
        match self {
            IrValueType::Date => Some("date"),
            IrValueType::Time => Some("time"),
            IrValueType::DateTime => Some("dateTime"),
            IrValueType::Duration => Some("duration"),
            _ => None,
        }
    }

    /// The dolfin primitive name (`int`, `date_time`, …) of a primitive kind.
    pub fn primitive_name(&self) -> Option<&'static str> {
        match self {
            IrValueType::String => Some("string"),
            IrValueType::Int => Some("int"),
            IrValueType::Float => Some("float"),
            IrValueType::Boolean => Some("boolean"),
            IrValueType::Date => Some("date"),
            IrValueType::Time => Some("time"),
            IrValueType::DateTime => Some("date_time"),
            IrValueType::Duration => Some("duration"),
            IrValueType::LangString => Some("langstring"),
            IrValueType::Quantity
            | IrValueType::Reference { .. }
            | IrValueType::ClassExpr { .. }
            | IrValueType::Other => None,
        }
    }

    /// Inverse of [`Self::primitive_name`]; `None` for any other name
    /// (a quantity's dimension name, a concept).
    pub fn from_primitive_name(name: &str) -> Option<IrValueType> {
        [
            IrValueType::String,
            IrValueType::Int,
            IrValueType::Float,
            IrValueType::Boolean,
            IrValueType::Date,
            IrValueType::Time,
            IrValueType::DateTime,
            IrValueType::Duration,
            IrValueType::LangString,
        ]
        .into_iter()
        .find(|t| t.primitive_name() == Some(name))
    }
}

pub mod explain;

/// Wire constants of Agrafe's `/sparql` HTTP endpoint, shared by the server
/// (splash-web) and the Formol client so they cannot drift.
pub mod sparql_http {
    /// MIME type of a graph result (CONSTRUCT / DESCRIBE).
    pub const NTRIPLES_MIME: &str = "application/n-triples";
    /// Set to `true` on responses whose row / triple cap dropped results.
    pub const TRUNCATED_HEADER: &str = "x-results-truncated";
    /// Body of Agrafe's 404 when a deployment id names no deployment
    /// (`authenticate_token` and `sparql_endpoint_inner`). Formol matches on it.
    pub const DEPLOYMENT_NOT_FOUND: &str = "deployment not found";
}

/// What axum (not Agrafe) says. Agrafe never emits this text, so it is not a
/// contract between Agrafe and Formol: it is Formol's view of axum's output,
/// pinned against the real router by splash-web's integration test
/// `data_api_malformed_deployment_id_body_pins_marker`.
pub mod axum_rejection {
    /// Prefix of axum's 400 body for a `Path<Uuid>` rejection:
    /// `PathRejection::FailedToDeserializePathParams` renders
    /// `format!("Invalid URL: {}", kind)` (axum 0.8.9, `src/extract/path/mod.rs:429`),
    /// e.g. "Invalid URL: Cannot parse `deployment_id` with value `x`: UUID parsing failed: …".
    pub const BAD_PATH_PARAM_MARKER: &str = "Invalid URL";
}
pub mod access;
pub mod escape;
pub mod instance_query;
pub mod iri;

/// Kind of a cross-field order constraint (`sh:lessThan`, `sh:lessThanOrEquals`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IrCrossKind {
    LessThan,
    LessThanOrEquals,
    /// Future kinds (`sh:equals`, `sh:disjoint`): old clients must keep parsing.
    #[serde(other)]
    Other,
}

impl IrCrossKind {
    /// Whether equal values fail: `LessThan` strict, `LessThanOrEquals` not;
    /// `None` for `Other` (no order relation).
    pub fn strict(self) -> Option<bool> {
        match self {
            IrCrossKind::LessThan => Some(true),
            IrCrossKind::LessThanOrEquals => Some(false),
            IrCrossKind::Other => None,
        }
    }
}

/// A cross-field constraint, kept on the field that owns it (`this <kind> other`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IrCrossField {
    pub kind: IrCrossKind,
    /// The OTHER field's property IRI (its Form IR `Field.id`).
    pub other_property: String,
}

/// Lexical-form checks for the temporal `xsd:` types (`IrValueType::temporal_xsd`),
/// timezone (`Z`, `+02:00`) and fractional seconds included.
pub mod xsd {
    /// Whether `s` is a lexical form of `xsd:<local>` (`date`, `time`,
    /// `dateTime`, `duration`); false for any other `local`.
    pub fn is_lexical(local: &str, s: &str) -> bool {
        match local {
            "date" => date(s).is_some_and(tz),
            "time" => time(s).is_some_and(tz),
            "dateTime" => date(s).and_then(|r| r.strip_prefix('T')).and_then(time).is_some_and(tz),
            "duration" => duration(s),
            _ => false,
        }
    }

    fn digits(s: &str, n: usize) -> Option<(u32, &str)> {
        let d = s.get(..n)?;
        d.bytes().all(|b| b.is_ascii_digit()).then(|| (d.parse().unwrap(), &s[n..]))
    }

    fn hh_mm(s: &str) -> Option<(u32, u32, &str)> {
        let (h, r) = digits(s, 2)?;
        let (m, r) = digits(r.strip_prefix(':')?, 2)?;
        (m < 60).then_some((h, m, r))
    }

    /// `-?YYYY-MM-DD`, day checked against the month; returns the rest.
    fn date(s: &str) -> Option<&str> {
        let s = s.strip_prefix('-').unwrap_or(s);
        let y_len = s.find('-')?;
        let y = &s[..y_len];
        if y_len < 4 || (y_len > 4 && y.starts_with('0')) || !y.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        let y: u64 = y.parse().ok()?;
        let (m, r) = digits(&s[y_len + 1..], 2)?;
        let (d, r) = digits(r.strip_prefix('-')?, 2)?;
        let max = match m {
            1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
            4 | 6 | 9 | 11 => 30,
            2 if y % 4 == 0 && (y % 100 != 0 || y % 400 == 0) => 29,
            2 => 28,
            _ => return None,
        };
        (1..=max).contains(&d).then_some(r)
    }

    /// `HH:MM:SS(.s+)?`; returns the rest.
    fn time(s: &str) -> Option<&str> {
        let (h, _, r) = hh_mm(s)?;
        let (sec, r) = digits(r.strip_prefix(':')?, 2)?;
        if h > 23 || sec > 59 {
            return None;
        }
        match r.strip_prefix('.') {
            Some(f) => {
                let n = f.bytes().take_while(u8::is_ascii_digit).count();
                (n > 0).then(|| &f[n..])
            }
            None => Some(r),
        }
    }

    /// Nothing, `Z` or `(+|-)HH:MM` up to 14:00.
    fn tz(s: &str) -> bool {
        match s.as_bytes().first() {
            None => true,
            Some(b'Z') => s.len() == 1,
            Some(b'+' | b'-') => matches!(hh_mm(&s[1..]), Some((h, m, "")) if h < 14 || (h == 14 && m == 0)),
            _ => false,
        }
    }

    /// `-?PnYnMnDTnHnMnS`, each part optional but at least one, `T` only
    /// before a time part, a fraction only on seconds.
    fn duration(s: &str) -> bool {
        let Some(s) = s.strip_prefix('-').unwrap_or(s).strip_prefix('P') else { return false };
        let (d, t) = match s.split_once('T') {
            Some((d, t)) => (d, Some(t)),
            None => (s, None),
        };
        let parts = |mut s: &str, units: &[u8]| -> Option<usize> {
            let mut units = units.iter();
            let mut n = 0;
            while !s.is_empty() {
                let end = s.find(|c: char| !c.is_ascii_digit() && c != '.')?;
                let (num, u) = (&s[..end], s.as_bytes()[end]);
                units.find(|&&x| x == u)?;
                let (int, frac) = num.split_once('.').unwrap_or((num, "1"));
                let all_digits = |x: &str| !x.is_empty() && x.bytes().all(|b| b.is_ascii_digit());
                if !all_digits(int) || !all_digits(frac) || (num.contains('.') && u != b'S') {
                    return None;
                }
                n += 1;
                s = &s[end + 1..];
            }
            Some(n)
        };
        match (parts(d, b"YMD"), t.map(|t| parts(t, b"HMS"))) {
            (Some(n), None) => n > 0,
            (Some(_), Some(Some(n))) => n > 0,
            _ => false,
        }
    }

    #[cfg(test)]
    mod tests {
        use super::is_lexical;

        #[test]
        fn temporal_lexical_forms() {
            for s in ["2024-02-29", "-0044-03-15", "12024-01-01", "2024-01-01Z", "2024-01-01+02:00"] {
                assert!(is_lexical("date", s), "{s}");
            }
            for s in ["2023-02-29", "2024-13-01", "2024-1-01", "24-01-01", "2024-01-01T", "2024-01-01+15:00", ""] {
                assert!(!is_lexical("date", s), "{s}");
            }
            for s in ["13:45:00", "00:00:00.123", "23:59:59Z", "08:30:00-05:00"] {
                assert!(is_lexical("time", s), "{s}");
            }
            for s in ["13:45", "24:00:01", "12:60:00", "12:00:00.", "noon"] {
                assert!(!is_lexical("time", s), "{s}");
            }
            for s in ["2024-05-01T13:45:00", "2024-05-01T13:45:00.5+02:00", "2024-05-01T00:00:00Z"] {
                assert!(is_lexical("dateTime", s), "{s}");
            }
            for s in ["2024-05-01T13:45", "2024-05-01 13:45:00", "2024-05-01"] {
                assert!(!is_lexical("dateTime", s), "{s}");
            }
            for s in ["P1DT2H", "P1Y2M3D", "PT1.5S", "-P3M", "PT0S", "P0D"] {
                assert!(is_lexical("duration", s), "{s}");
            }
            for s in ["P", "PT", "P1H", "P1DT", "PT1.5M", "P1M1Y", "1D", "P1.D", "P.5D"] {
                assert!(!is_lexical("duration", s), "{s}");
            }
            assert!(!is_lexical("string", "x"));
        }
    }
}

/// A typed literal as `/triples` JSON: `{"value": "<lexical>", "datatype": "<IRI>"}`,
/// the value of a literal member of a mixed union (`has x: string or Person`).
/// The only place the two key strings are written.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TypedLiteralJson {
    pub value: String,
    pub datatype: String,
}

impl TypedLiteralJson {
    const VALUE: &'static str = "value";
    const DATATYPE: &'static str = "datatype";

    pub fn to_json(&self) -> serde_json::Value {
        let mut m = serde_json::Map::new();
        m.insert(Self::VALUE.into(), self.value.clone().into());
        m.insert(Self::DATATYPE.into(), self.datatype.clone().into());
        m.into()
    }

    /// Exactly the two keys, both strings; never matches quantity's `{"value","unit"}`.
    pub fn from_json(v: &serde_json::Value) -> Option<Self> {
        let o = v.as_object().filter(|o| o.len() == 2)?;
        Some(Self { value: o.get(Self::VALUE)?.as_str()?.into(), datatype: o.get(Self::DATATYPE)?.as_str()?.into() })
    }
}

/// Boolean class expression of an `IrValueType::ClassExpr` field
/// (`(X or (Y and not T))`), primitive members dropped.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum ClassExpr {
    Class { concept_iri: String },
    Or { members: Vec<ClassExpr> },
    And { members: Vec<ClassExpr> },
    Not { inner: Box<ClassExpr> },
    /// `with [^]p: …`.
    Restriction {
        /// The property's Dolfin name, for display.
        property: String,
        predicate_iri: String,
        #[serde(default)]
        inverse: bool,
        filler: Filler,
    },
}

/// What a [`ClassExpr::Restriction`] says about the property's values.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Filler {
    /// `p: C` (`min` 1, no `max`) and the counts `N`, `at least N`, `at most N`, `N..M`.
    Count { min: usize, max: Option<usize>, class: Box<ClassExpr> },
    /// `p: only C`.
    Only { class: Box<ClassExpr> },
    /// `p: = x`, as a Turtle term (`<iri>` or a literal).
    Value { value: String },
    /// `p: > v`: `op` its symbol, `facet` the SHACL facet local name (`None`
    /// for `!=`), `value` a Turtle term (`rowl::ast::Literal::compare_term`).
    Compare { op: String, facet: Option<String>, value: String },
}

impl ClassExpr {
    /// Dolfin-like text (`X or (Y and not T)`), each class through `label`.
    pub fn display(&self, label: &dyn Fn(&str) -> String) -> String {
        let join = |ms: &[ClassExpr], op: &str| {
            ms.iter()
                .map(|m| match m {
                    ClassExpr::Or { .. } | ClassExpr::And { .. } => format!("({})", m.display(label)),
                    _ => m.display(label),
                })
                .collect::<Vec<_>>()
                .join(op)
        };
        match self {
            ClassExpr::Class { concept_iri } => label(concept_iri),
            ClassExpr::Or { members } => join(members, " or "),
            ClassExpr::And { members } => join(members, " and "),
            ClassExpr::Not { inner } => match **inner {
                ClassExpr::Or { .. } | ClassExpr::And { .. } => format!("not ({})", inner.display(label)),
                _ => format!("not {}", inner.display(label)),
            },
            // Parenthesised like rowl's `TypeRef` display: `(with ^p: 2..3 C)`.
            ClassExpr::Restriction { property, inverse, filler, .. } => {
                let class = |c: &ClassExpr| match c {
                    ClassExpr::Or { .. } | ClassExpr::And { .. } => format!("({})", c.display(label)),
                    _ => c.display(label),
                };
                let filler = match filler {
                    Filler::Count { min: 1, max: None, class: c } => class(c),
                    Filler::Count { min, max, class: c } => {
                        let count = match (min, max) {
                            (n, Some(m)) if n == m => n.to_string(),
                            (0, Some(m)) => format!("at most {m}"),
                            (n, None) => format!("at least {n}"),
                            (n, Some(m)) => format!("{n}..{m}"),
                        };
                        format!("{count} {}", class(c))
                    }
                    Filler::Only { class: c } => format!("only {}", class(c)),
                    Filler::Value { value } => match value.strip_prefix('<').and_then(|v| v.strip_suffix('>')) {
                        Some(iri) => format!("= {}", label(iri)),
                        None => format!("= {value}"),
                    },
                    Filler::Compare { op, value, .. } => format!("{op} {value}"),
                };
                format!("(with {}{property}: {filler})", if *inverse { "^" } else { "" })
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cross_field_kind_roundtrip() {
        let c = IrCrossField { kind: IrCrossKind::LessThanOrEquals, other_property: "http://ex/end".into() };
        let j = serde_json::to_string(&c).unwrap();
        assert_eq!(serde_json::from_str::<IrCrossField>(&j).unwrap(), c);
    }

    #[test]
    fn cross_field_kind_unknown_is_other() {
        let c: IrCrossField = serde_json::from_str(r#"{"kind":"equals","other_property":"x"}"#).unwrap();
        assert_eq!(c.kind, IrCrossKind::Other);
    }

    #[test]
    fn cross_field_kind_strict() {
        assert_eq!(IrCrossKind::LessThan.strict(), Some(true));
        assert_eq!(IrCrossKind::LessThanOrEquals.strict(), Some(false));
        assert_eq!(IrCrossKind::Other.strict(), None);
    }

    #[test]
    fn union_typed_literal_json_roundtrip() {
        let t = TypedLiteralJson { value: "hi".into(), datatype: "http://www.w3.org/2001/XMLSchema#string".into() };
        assert_eq!(TypedLiteralJson::from_json(&t.to_json()), Some(t));
        assert!(TypedLiteralJson::from_json(&serde_json::json!({"value": "1", "unit": "m"})).is_none());
        assert!(TypedLiteralJson::from_json(&serde_json::json!({"value": "1", "datatype": "x", "extra": 1})).is_none());
    }

    #[test]
    fn lang_string_primitive_name() {
        assert_eq!(IrValueType::LangString.primitive_name(), Some("langstring"));
    }

    #[test]
    fn lang_string_kind_wire_tag() {
        assert_eq!(serde_json::to_string(&IrValueType::LangString).unwrap(), r#"{"kind":"lang_string"}"#);
        let vt: IrValueType = serde_json::from_str(r#"{"kind":"lang_string"}"#).unwrap();
        assert!(matches!(vt, IrValueType::LangString));
        let vt: IrValueType = serde_json::from_str(r#"{"kind":"from_the_future"}"#).unwrap();
        assert!(matches!(vt, IrValueType::Other));
    }

    fn c(name: &str, parents: &[&str]) -> IrConcept {
        IrConcept {
            name: name.into(),
            iri: format!("x#{name}"),
            parents: parents.iter().map(|p| p.to_string()).collect(),
            ..Default::default()
        }
    }

    fn ir(concepts: Vec<IrConcept>) -> DolfinIR {
        DolfinIR { base_iri: "x#".into(), concepts, ..Default::default() }
    }

    /// Chain nearest first, diamond ancestor once, cycle stops without self, unknown parent skipped.
    #[test]
    fn ancestors_bfs_dedup_cycle() {
        let ir = ir(vec![c("D", &["B", "C", "Zzz"]), c("B", &["A"]), c("C", &["A"]), c("A", &["D"])]);
        let names: Vec<_> = ir.ancestors(&ir.concepts[0]).iter().map(|a| a.name.as_str()).collect();
        assert_eq!(names, ["B", "C", "A"]);
    }

    /// Transitive, excludes self, each once, cycle-safe.
    #[test]
    fn descendants_bfs_dedup_cycle() {
        let names = |ir: &DolfinIR, n: &str| -> Vec<String> {
            let root = ir.concepts.iter().find(|c| c.name == n).unwrap();
            ir.descendants(root).iter().map(|d| d.name.clone()).collect()
        };
        let i = ir(vec![c("Person", &[]), c("Employee", &["Person"]), c("Manager", &["Employee"]), c("Other", &[])]);
        assert_eq!(names(&i, "Employee"), ["Manager"]);
        assert_eq!(names(&i, "Person"), ["Employee", "Manager"]);
        assert!(names(&i, "Manager").is_empty());
        // Cycle + diamond: A -> D -> {B, C} -> A. Terminates, A excluded, no duplicates.
        let i = ir(vec![c("D", &["B", "C", "Zzz"]), c("B", &["A"]), c("C", &["A"]), c("A", &["D"])]);
        assert_eq!(names(&i, "A"), ["B", "C", "D"]);
    }

    /// Default value round-trips; old JSON and an empty list carry no key;
    /// the term JSON is the one `dolfin_form_ir::Term` always had.
    #[test]
    fn ir_form_field_default_value_serde() {
        let t = vec![IrTerm::iri("http://ex.org/a"), IrTerm::literal("5", "http://www.w3.org/2001/XMLSchema#integer")];
        let f = IrFormField { default_value: t.clone(), ..Default::default() };
        let j = serde_json::to_string(&f).unwrap();
        assert_eq!(serde_json::from_str::<IrFormField>(&j).unwrap().default_value, t);
        let plain = serde_json::to_string(&IrFormField::default()).unwrap();
        assert!(!plain.contains("default_value"));
        let old: IrFormField = serde_json::from_str(&plain).unwrap();
        assert!(old.default_value.is_empty());
        assert_eq!(serde_json::to_string(&t[0]).unwrap(), r#"{"type":"iri","value":"http://ex.org/a"}"#);
        assert_eq!(
            serde_json::to_string(&t[1]).unwrap(),
            r#"{"type":"literal","value":"5","datatype":"http://www.w3.org/2001/XMLSchema#integer"}"#
        );
    }

    #[test]
    fn ir_form_field_ordered_serde() {
        let s = serde_json::to_string(&IrFormField::default()).unwrap();
        assert!(!s.contains("ordered"), "{s}");
        let back: IrFormField = serde_json::from_str(&s).unwrap();
        assert!(!back.ordered);
        let old: IrFormField =
            serde_json::from_str(r#"{"property":"p","label":"P","widget":"reference","row":0,"col":0}"#).unwrap();
        assert!(!old.ordered);
        let on = IrFormField { ordered: true, ..Default::default() };
        let j = serde_json::to_string(&on).unwrap();
        assert!(j.contains(r#""ordered":true"#), "{j}");
        assert!(serde_json::from_str::<IrFormField>(&j).unwrap().ordered);
    }
}
