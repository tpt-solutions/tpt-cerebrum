//! tpt-cerebrum-harmonize: deterministic mapping tables for cross-dataset harmonization.
//!
//! Phase 2 (spec §8) ingests scRNA-seq / spatial transcriptomics from 10x
//! CellRanger and MERFISH / Visium. Those sources use inconsistent gene symbols
//! and cell-type labels, so this crate provides a single, deterministic
//! normalization point before data enters `tpt-cerebrum-core`.
//!
//! The built-in tables are illustrative (a curated subset, not the full HGNC or
//! Cell Ontology). In production they are loaded from versioned reference files;
//! the API below is stable regardless of the backing source.

use std::collections::HashMap;
use std::sync::LazyLock;

/// Normalize a free-text gene symbol to its HGNC-approved symbol.
///
/// Handles common aliases / older nomenclature (e.g. `TP53` stays `TP53`,
/// `TRP53` → `TP53`). Returns `None` for unrecognized input.
pub fn normalize_gene_symbol(raw: &str) -> Option<&'static str> {
    let key = raw.trim().to_uppercase();
    GENE_ALIASES.get(key.as_str()).copied()
}

/// Normalize a free-text cell-type label to a canonical ontology term.
///
/// Returns `None` for unrecognized input.
pub fn normalize_cell_type(raw: &str) -> Option<&'static str> {
    let key = raw.trim().to_lowercase();
    CELL_TYPE_ALIASES.get(key.as_str()).copied()
}

/// Map every alias in `raw_genes` to its canonical symbol, skipping unknowns.
pub fn harmonize_gene_list(raw_genes: &[String]) -> Vec<String> {
    raw_genes
        .iter()
        .filter_map(|g| normalize_gene_symbol(g))
        .map(|s| s.to_string())
        .collect()
}

static GENE_ALIASES: LazyLock<HashMap<&'static str, &'static str>> = LazyLock::new(|| {
    let mut m: HashMap<&'static str, &'static str> = HashMap::new();
    // (alias / older symbol) -> HGNC-approved symbol
    m.insert("TP53", "TP53");
    m.insert("TRP53", "TP53");
    m.insert("BRCA1", "BRCA1");
    m.insert("BRCA2", "BRCA2");
    m.insert("EGFR", "EGFR");
    m.insert("ERBB1", "EGFR");
    m.insert("MAPK1", "MAPK1");
    m.insert("ERK2", "MAPK1");
    m.insert("SYP", "SYP");
    m.insert("SYNAPSIN1", "SYP");
    m.insert("GFAP", "GFAP");
    m.insert("MBP", "MBP");
    m.insert("SLC17A7", "SLC17A7");
    m.insert("VGLUT1", "SLC17A7");
    m
});

static CELL_TYPE_ALIASES: LazyLock<HashMap<&'static str, &'static str>> = LazyLock::new(|| {
    let mut m: HashMap<&'static str, &'static str> = HashMap::new();
    m.insert("pyramidal neuron", "PYN");
    m.insert("pyramidal", "PYN");
    m.insert("pyn", "PYN");
    m.insert("interneuron", "INT");
    m.insert("inhibitory neuron", "INT");
    m.insert("int", "INT");
    m.insert("astrocyte", "AST");
    m.insert("astro", "AST");
    m.insert("oligodendrocyte", "OLI");
    m.insert("oli", "OLI");
    m.insert("microglia", "MIC");
    m.insert("endothelial cell", "END");
    m.insert("endothelial", "END");
    m
});

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_gene_alias() {
        assert_eq!(normalize_gene_symbol("TRP53"), Some("TP53"));
        assert_eq!(normalize_gene_symbol("ERBB1"), Some("EGFR"));
        assert_eq!(normalize_gene_symbol("tp53"), Some("TP53")); // case-insensitive
        assert_eq!(normalize_gene_symbol("ZZZ_UNKNOWN"), None);
    }

    #[test]
    fn normalizes_cell_type_alias() {
        assert_eq!(normalize_cell_type("Pyramidal Neuron"), Some("PYN"));
        assert_eq!(normalize_cell_type("astro"), Some("AST"));
        assert_eq!(normalize_cell_type("unknown cell"), None);
    }

    #[test]
    fn harmonize_list_skips_unknown() {
        let raw = vec!["TP53".into(), "nonsense".into(), "ERBB1".into()];
        let out = harmonize_gene_list(&raw);
        assert_eq!(out, vec!["TP53".to_string(), "EGFR".to_string()]);
    }
}
