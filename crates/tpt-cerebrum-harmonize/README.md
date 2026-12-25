# tpt-cerebrum-harmonize

Deterministic mapping tables for harmonizing gene symbols and cell-type labels across datasets in [tpt-cerebrum](https://github.com/tpt-solutions/tpt-cerebrum). Single-cell and spatial sources such as 10x CellRanger, MERFISH and Visium use inconsistent names for the same gene or cell type. This crate gives every dataset one normalization point before it enters the core layer.

## Status

Phase 2. The API is stable. The built-in tables are an illustrative subset. See [Known limitations](#known-limitations).

## What it provides

| Function                                  | Purpose                                                         |
|-------------------------------------------|-----------------------------------------------------------------|
| `normalize_gene_symbol(raw) -> Option<&'static str>` | Maps a raw gene symbol to its canonical form, or `None` if unknown |
| `normalize_cell_type(raw) -> Option<&'static str>`   | Maps a raw cell-type label to its canonical form, or `None`    |
| `harmonize_gene_list(&[String]) -> Vec<String>`      | Normalizes a whole gene list                                   |

Mappings are deterministic: the same input always gives the same output, so harmonized data can be reproduced.

## Usage

```rust
use tpt_cerebrum_harmonize::{harmonize_gene_list, normalize_cell_type, normalize_gene_symbol};

let symbol = normalize_gene_symbol("Gfap");
let cell = normalize_cell_type("astrocyte");
let genes = harmonize_gene_list(&["GFAP".to_string(), "Snap25".to_string()]);
```

The exact canonical strings depend on the tables in `src/lib.rs`.

## Dependencies

None. The crate has no workspace or external dependencies, so it can be built and reviewed on its own.

## Testing

```bash
cargo test -p tpt-cerebrum-harmonize
```

## Known limitations

- **Illustrative tables.** The built-in tables are a curated subset, not the full HGNC gene nomenclature or the Cell Ontology. Unknown inputs return `None`, so you can see what is not covered.
- **Tables are compiled in.** The module docs say production deployments load versioned reference files. The loader is not in this crate yet, so the tables change only with a new release.

## Related

- [`tpt-cerebrum-cytos`](../tpt-cerebrum-cytos/README.md): calls these functions when it maps genes and cell types.
- [CHANGELOG](CHANGELOG.md)

## License

Dual-licensed under MIT OR Apache-2.0, as declared in the workspace `Cargo.toml`.
