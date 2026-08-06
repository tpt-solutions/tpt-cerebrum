//! `tpt-soma` interop client surface (Phase 4 federation prep).
//!
//! Typed mirror of the `tpt-soma` domain boundary: a [`SomaRequest`] / [`SomaResponse`]
//! pair, a capability-cross-recognition mapper ([`translate_capability`]), and a
//! [`SomaClient`] trait with a default [`MockSomaClient`] (no server needed) plus an
//! `HttpSomaClient` behind the `http` feature for when a real `tpt-soma` server exists.
//!
//! Everything here is hardware/partner-site-free: the mock makes the boundary
//! testable now; the real HTTP client is deferred.

use std::collections::HashMap;

use anyhow::Result;
use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use tpt_cerebrum_capability::CapabilityToken;

/// Scope a `tpt-soma` server is expected to honor, derived from our capability token.
///
/// `restricted` is true when the token carries a node-scoped (attenuated) restriction,
/// in which case `node_scope` narrows what soma may return.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SomaScope {
    pub resources: Vec<String>,
    pub actions: Vec<String>,
    pub node_scope: Option<Vec<String>>,
    /// True when the token is attenuated to a node scope (restricted view).
    pub restricted: bool,
}

/// A cross-scale query passed through to soma.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SomaCrossScaleQuery {
    pub region_id: String,
    pub target: String,
    pub k: usize,
}

/// Request to a `tpt-soma` server (subject/session context + passthrough payloads).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SomaRequest {
    pub subject: String,
    pub session: Option<String>,
    pub cross_scale_query: Option<SomaCrossScaleQuery>,
    /// Simulation passthrough payload (arbitrary named scalars).
    pub simulation: Option<HashMap<String, f64>>,
}

/// Response from a `tpt-soma` server.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SomaResponse {
    /// The scope that was applied (capability cross-recognition result).
    pub scope_applied: SomaScope,
    /// Echo of the request that produced this response.
    pub request_echo: SomaRequest,
    /// Result payload (empty for the mock).
    pub result: HashMap<String, f64>,
}

/// Client boundary for `tpt-soma`. Implemented by [`MockSomaClient`] (default) and,
/// behind the `http` feature, [`HttpSomaClient`].
#[async_trait]
pub trait SomaClient {
    async fn query(&self, cap: &CapabilityToken, req: SomaRequest) -> Result<SomaResponse>;
}

/// Default, no-server client: echoes the request and reports the translated scope.
/// Makes the `tpt-soma` boundary exercisable without a partner server or network.
#[derive(Debug, Clone, Default)]
pub struct MockSomaClient;

#[async_trait]
impl SomaClient for MockSomaClient {
    async fn query(&self, cap: &CapabilityToken, req: SomaRequest) -> Result<SomaResponse> {
        Ok(SomaResponse {
            scope_applied: translate_capability(cap),
            request_echo: req,
            result: HashMap::new(),
        })
    }
}

/// Real `tpt-soma` HTTP client. Behind the `http` feature (deferred — no live soma
/// server or partner site yet).
#[cfg(feature = "http")]
#[derive(Debug, Clone)]
pub struct HttpSomaClient {
    pub base_url: String,
    pub client: reqwest::Client,
}

#[cfg(feature = "http")]
#[async_trait]
impl SomaClient for HttpSomaClient {
    async fn query(&self, cap: &CapabilityToken, req: SomaRequest) -> Result<SomaResponse> {
        let scope = translate_capability(cap);
        let resp = self
            .client
            .post(format!("{}/query", self.base_url))
            .bearer_auth(cap.to_string()?)
            .json(&req)
            .send()
            .await?
            .error_for_status()?
            .json::<SomaResponse>()
            .await?;
        Ok(resp.with_scope(scope))
    }
}

#[cfg(feature = "http")]
impl SomaResponse {
    /// Override the echoed scope with the locally-computed translation (the server
    /// should agree; we re-assert ours for determinism in tests/logging).
    fn with_scope(mut self, scope: SomaScope) -> Self {
        self.scope_applied = scope;
        self
    }
}

/// Capability cross-recognition boundary: map our capability token's
/// `resource_class` / `action` / `node_scope` onto the scope `tpt-soma` expects.
///
/// An attenuated (node-scoped) token yields a *narrowed* `SomaScope` (`restricted` =
/// true, `node_scope` populated), so soma can only return data inside that node set —
/// the analogue of "read a subject's derived tau-diffusion node but not the raw
/// imaging" for the interop boundary.
pub fn translate_capability(token: &CapabilityToken) -> SomaScope {
    let resources = vec![token.effective_resource_class().as_str().to_string()];
    let actions = vec![token.effective_action().as_str().to_string()];
    let node_scope = token.node_scope.clone();
    let restricted = node_scope.as_ref().map(|n| !n.is_empty()).unwrap_or(false);
    SomaScope { resources, actions, node_scope, restricted }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;
    use tpt_cerebrum_capability::{Action, DataClass, RootKeyPair};

    fn attenuated_node_scoped_token() -> (CapabilityToken, RootKeyPair) {
        let root = RootKeyPair::generate();
        let verifier = tpt_cerebrum_capability::CapabilityVerifier::new(root.clone());

        let broad = CapabilityToken::new_root(
            "researcher_1".to_string(),
            DataClass::StructuralMri,
            Action::Read,
            Duration::from_secs(3600),
            &root.signing_key(),
            None,
            None,
        )
        .unwrap();

        let scoped = broad
            .attenuate(
                None,
                None,
                None,
                None,
                Some(vec!["tau_diffusion_l".to_string()]),
                Duration::from_secs(1800),
                verifier.verifying_key(),
            )
            .unwrap();
        (scoped, root)
    }

    #[tokio::test]
    async fn mock_client_returns_expected_response() {
        let root = RootKeyPair::generate();
        let token = CapabilityToken::new_root(
            "researcher_1".to_string(),
            DataClass::ProteopathyDiffusion,
            Action::Query,
            Duration::from_secs(3600),
            &root.signing_key(),
            None,
            None,
        )
        .unwrap();

        let client = MockSomaClient::default();
        let req = SomaRequest {
            subject: "subj-1".to_string(),
            session: Some("sess-1".to_string()),
            cross_scale_query: Some(SomaCrossScaleQuery {
                region_id: "r1".to_string(),
                target: "cell".to_string(),
                k: 1,
            }),
            simulation: None,
        };
        let resp = client.query(&token, req.clone()).await.unwrap();
        assert_eq!(resp.request_echo.subject, "subj-1");
        assert!(!resp.scope_applied.restricted);
        assert_eq!(resp.scope_applied.resources, vec!["proteopathy_diffusion"]);
    }

    #[test]
    fn translate_attenuated_node_scope_is_narrowed() {
        let (scoped, _root) = attenuated_node_scoped_token();
        let scope = translate_capability(&scoped);
        assert!(scope.restricted);
        assert_eq!(scope.node_scope, Some(vec!["tau_diffusion_l".to_string()]));

        // A non-attenuated token is unrestricted at the node level.
        let root = RootKeyPair::generate();
        let broad = CapabilityToken::new_root(
            "researcher_1".to_string(),
            DataClass::StructuralMri,
            Action::Read,
            Duration::from_secs(3600),
            &root.signing_key(),
            None,
            None,
        )
        .unwrap();
        let broad_scope = translate_capability(&broad);
        assert!(!broad_scope.restricted);
        assert!(broad_scope.node_scope.is_none());
    }
}
