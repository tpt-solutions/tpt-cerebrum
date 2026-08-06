//! Neural decoding pipelines.
//!
//! A minimal but real population decoder: ridge-regression (L2-regularised
//! least squares) mapping neural activity (design matrix `X`) to a decoded
//! variable (`y`). Used for cognitive-state / motor-intent decoding from
//! `tpt-cerebrum-tsdb` neural channels.

use ndarray::{Array1, Array2};

/// Fitted linear decoder `y_hat = X w + b`.
#[derive(Debug, Clone)]
pub struct LinearDecoder {
    pub weights: Array1<f64>,
    pub bias: f64,
    pub lambda: f64,
}

/// Fit a ridge decoder from `(X, y)` pairs.
///
/// `X` is `[n_samples, n_features]`, `y` is `[n_samples]`.
pub fn fit_ridge(x: &Array2<f64>, y: &Array1<f64>, lambda: f64) -> LinearDecoder {
    let n_feat = x.ncols();
    let n = x.nrows() as f64;

    // Column-means for centering.
    let x_mean = mean_cols(x);
    let y_mean = y.sum() / n;
    let xc = center_cols(x, &x_mean);
    let yc = y.mapv(|v| v - y_mean);

    // X^T X + lambda I
    let mut xtx = Array2::<f64>::zeros((n_feat, n_feat));
    for i in 0..n_feat {
        for j in 0..n_feat {
            let mut s = 0.0;
            for r in 0..x.nrows() {
                s += xc[[r, i]] * xc[[r, j]];
            }
            xtx[[i, j]] = s + if i == j { lambda } else { 0.0 };
        }
    }
    let mut xty = Array1::zeros(n_feat);
    for i in 0..n_feat {
        let mut s = 0.0;
        for r in 0..x.nrows() {
            s += xc[[r, i]] * yc[r];
        }
        xty[i] = s;
    }

    let w = solve_linear(&xtx, &xty);
    let bias = y_mean - x_mean.dot(&w);
    LinearDecoder {
        weights: w,
        bias,
        lambda,
    }
}

/// Predict `y_hat` for a design matrix `X` (`[n_samples, n_features]`).
pub fn predict(decoder: &LinearDecoder, x: &Array2<f64>) -> Array1<f64> {
    x.dot(&decoder.weights) + decoder.bias
}

/// Coefficient of determination R² on a held-out set.
pub fn r_squared(decoder: &LinearDecoder, x: &Array2<f64>, y: &Array1<f64>) -> f64 {
    let y_hat = predict(decoder, x);
    let y_mean = y.sum() / y.len() as f64;
    let ss_res: f64 = y.iter().zip(y_hat.iter()).map(|(a, b)| (a - b).powi(2)).sum();
    let ss_tot: f64 = y.iter().map(|a| (a - y_mean).powi(2)).sum();
    if ss_tot == 0.0 {
        return 0.0;
    }
    1.0 - ss_res / ss_tot
}

fn mean_cols(x: &Array2<f64>) -> Array1<f64> {
    let n = x.nrows() as f64;
    let mut m = Array1::zeros(x.ncols());
    for c in 0..x.ncols() {
        let s: f64 = (0..x.nrows()).map(|r| x[[r, c]]).sum();
        m[c] = s / n;
    }
    m
}

fn center_cols(x: &Array2<f64>, mean: &Array1<f64>) -> Array2<f64> {
    let mut xc = x.clone();
    for r in 0..x.nrows() {
        for c in 0..x.ncols() {
            xc[[r, c]] -= mean[c];
        }
    }
    xc
}

/// Solve `A x = b` via Gaussian elimination with partial pivoting.
fn solve_linear(a: &Array2<f64>, b: &Array1<f64>) -> Array1<f64> {
    let n = a.nrows();
    let mut m = Array2::<f64>::zeros((n, n + 1));
    for i in 0..n {
        for j in 0..n {
            m[[i, j]] = a[[i, j]];
        }
        m[[i, n]] = b[i];
    }
    for col in 0..n {
        let mut piv = col;
        for r in (col + 1)..n {
            if m[[r, col]].abs() > m[[piv, col]].abs() {
                piv = r;
            }
        }
        for j in 0..=n {
            m.swap([col, j], [piv, j]);
        }
        let diag = m[[col, col]];
        if diag.abs() < 1e-12 {
            continue;
        }
        for j in col..=n {
            m[[col, j]] /= diag;
        }
        for r in 0..n {
            if r != col {
                let f = m[[r, col]];
                for j in col..=n {
                    m[[r, j]] -= f * m[[col, j]];
                }
            }
        }
    }
    let mut x = Array1::zeros(n);
    for i in 0..n {
        x[i] = m[[i, n]];
    }
    x
}
