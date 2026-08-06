//! DeepLabCut output ingestion.
//!
//! DeepLabCut's `analyze_videos` produces a CSV (or `.h5`) with a 4-row header
//! followed by one row per frame. Each bodypart contributes three columns:
//! `x`, `y`, `likelihood`. This module parses that layout into a flat,
//! time-locked `Vec<DeepLabCutRow>` that can be stored in `tpt-cerebrum-tsdb`
//! and joined to neural recordings by frame index.

use std::path::Path;

/// One bodypart observation at one frame.
#[derive(Debug, Clone)]
pub struct DeepLabCutRow {
    /// Frame index.
    pub frame: u32,
    /// Bodypart name.
    pub bodypart: String,
    pub x: f32,
    pub y: f32,
    /// Tracking confidence (0..1).
    pub likelihood: f32,
}

/// Parsed DeepLabCut tracking table.
#[derive(Debug, Clone)]
pub struct DeepLabCutTable {
    pub scorer: String,
    pub bodyparts: Vec<String>,
    pub rows: Vec<DeepLabCutRow>,
}

/// Parse a DeepLabCut CSV file.
///
/// Header layout (4 rows):
/// 1. `scorer, scorer, ...`
/// 2. `bodyparts, bodypart_1, bodypart_1, ...` (x/y/likelihood repeated per part)
/// 3. `coords, x, y, likelihood, x, y, likelihood, ...`
/// 4. (blank / first data row is frame 0)
pub fn parse_deeplabcut_csv(path: &Path) -> anyhow::Result<DeepLabCutTable> {
    let text = std::fs::read_to_string(path)?;
    parse_deeplabcut_str(&text)
}

/// Parse DeepLabCut CSV content from a string (used by tests / streaming).
pub fn parse_deeplabcut_str(text: &str) -> anyhow::Result<DeepLabCutTable> {
    let mut lines = text.lines();
    let scorer_line = lines
        .next()
        .ok_or_else(|| anyhow::anyhow!("empty DeepLabCut CSV"))?;
    let bodypart_line = lines
        .next()
        .ok_or_else(|| anyhow::anyhow!("missing bodypart header"))?;
    let coords_line = lines
        .next()
        .ok_or_else(|| anyhow::anyhow!("missing coords header"))?;

    let scorer = scorer_line.split(',').next().unwrap_or("").to_string();
    let bodyparts: Vec<String> = bodypart_line
        .split(',')
        .skip(1)
        .step_by(3)
        .map(|s| s.trim().to_string())
        .collect();
    let n_parts = bodyparts.len();
    // Validate the coords header declares x,y,likelihood triplets.
    let coords: Vec<&str> = coords_line.split(',').skip(1).collect();
    if coords.len() != n_parts * 3 {
        return Err(anyhow::anyhow!(
            "coords header has {} fields, expected {} (3 per bodypart)",
            coords.len(),
            n_parts * 3
        ));
    }

    let mut rows = Vec::new();
    for line in lines {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let fields: Vec<&str> = line.split(',').collect();
        let frame: u32 = fields[0]
            .trim()
            .parse()
            .map_err(|_| anyhow::anyhow!("invalid frame index: {}", fields[0]))?;
        // fields[1..] are n_parts * 3 values.
        if fields.len() < 1 + n_parts * 3 {
            return Err(anyhow::anyhow!("row has too few fields"));
        }
        for (p, bp) in bodyparts.iter().enumerate() {
            let base = 1 + p * 3;
            let x: f32 = fields[base].trim().parse().unwrap_or(f32::NAN);
            let y: f32 = fields[base + 1].trim().parse().unwrap_or(f32::NAN);
            let lk: f32 = fields[base + 2].trim().parse().unwrap_or(f32::NAN);
            rows.push(DeepLabCutRow {
                frame,
                bodypart: bp.clone(),
                x,
                y,
                likelihood: lk,
            });
        }
    }

    Ok(DeepLabCutTable {
        scorer,
        bodyparts,
        rows,
    })
}
