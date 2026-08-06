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

/// Held-out accuracy report for a fitted decoder (Phase 3 testing item:
/// "neural decoding pipeline accuracy validation against held-out labeled data").
#[derive(Debug, Clone)]
pub struct DecoderEvaluation {
    /// Coefficient of determination on the held-out set.
    pub r2: f64,
    /// Root-mean-square error on the held-out set.
    pub rmse: f64,
    /// Number of held-out samples.
    pub n: usize,
}

/// Evaluate a fitted decoder on a held-out `(X, y)` set, returning R² and RMSE.
/// Pass real labeled held-out data to obtain a genuine accuracy figure; the
/// metric is identical regardless of whether the labels are synthetic stand-ins.
pub fn evaluate_decoder(decoder: &LinearDecoder, x: &Array2<f64>, y: &Array1<f64>) -> DecoderEvaluation {
    let y_hat = predict(decoder, x);
    let r2 = r_squared(decoder, x, y);
    let sq_err: f64 = y.iter().zip(y_hat.iter()).map(|(a, b)| (a - b).powi(2)).sum();
    let n = y.len();
    let rmse = (sq_err / n.max(1) as f64).sqrt();
    DecoderEvaluation { r2, rmse, n }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_decoder_accuracy_on_held_out() {
        // Synthetic ground truth: y = 2*x0 - x1 + 0.5, with mild noise.
        let n_train = 200;
        let mut x_train = Array2::<f64>::zeros((n_train, 2));
        let mut y_train = Array1::<f64>::zeros(n_train);
        for r in 0..n_train {
            let a = (r as f64 * 0.1).sin();
            let b = (r as f64 * 0.07).cos();
            x_train[[r, 0]] = a;
            x_train[[r, 1]] = b;
            y_train[r] = 2.0 * a - b + 0.5 + 0.01 * (r % 3) as f64;
        }
        let decoder = fit_ridge(&x_train, &y_train, 1e-3);

        // Held-out set (different samples from the same relationship).
        let n_test = 100;
        let mut x_test = Array2::<f64>::zeros((n_test, 2));
        let mut y_test = Array1::<f64>::zeros(n_test);
        for r in 0..n_test {
            let a = (r as f64 * 0.13 + 1.0).sin();
            let b = (r as f64 * 0.11 + 1.0).cos();
            x_test[[r, 0]] = a;
            x_test[[r, 1]] = b;
            y_test[r] = 2.0 * a - b + 0.5;
        }

        let eval = evaluate_decoder(&decoder, &x_test, &y_test);
        assert_eq!(eval.n, n_test);
        assert!(eval.r2 > 0.99, "decoder should fit the held-out linear relation: r2={}", eval.r2);
        assert!(eval.rmse < 0.05);
    }

    #[test]
    fn test_decoder_accuracy_low_when_labels_shuffled() {
        let n = 100;
        let mut x = Array2::<f64>::zeros((n, 1));
        let mut y = Array1::<f64>::zeros(n);
        for r in 0..n {
            x[[r, 0]] = r as f64;
            y[r] = r as f64;
        }
        let decoder = fit_ridge(&x, &y, 1e-3);

        // Held-out labels are shuffled relative to features -> no predictive signal.
        let mut y_shuf = y.clone();
        let mut v: Vec<f64> = y_shuf.to_vec();
        v.reverse();
        for (i, val) in v.iter().enumerate() {
            y_shuf[i] = *val;
        }
        let eval = evaluate_decoder(&decoder, &x, &y_shuf);
        assert!(eval.r2 < 0.1, "shuffled labels should yield near-zero r2: r2={}", eval.r2);
    }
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
