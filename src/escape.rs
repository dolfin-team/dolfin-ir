//! The one Turtle short-string escaper of the workspace. Here, not in rowl,
//! so `dolfin-form-ir` (wasm, no parser) renders terms with it too;
//! `rowl::escape` re-exports it.

/// Body of a short `"…"` literal. `\` MUST be replaced first, or the later
/// escapes get double-escaped. Then `"`, LF, CR, tab.
pub fn turtle_string(s: &str) -> String {
    s.replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('\n', "\\n")
        .replace('\r', "\\r")
        .replace('\t', "\\t")
}
