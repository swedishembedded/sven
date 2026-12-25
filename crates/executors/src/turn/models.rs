// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! Which model answers a turn: the host's provider for the request's role,
//! the request's per-state override, or the executor's default.

use std::sync::Arc;

use sven_vocab::TurnRequest;

use super::TurnExecutor;

impl TurnExecutor {
    /// The provider for the turn: the host's provider for its `role` (an
    /// error when there is none), else as [`Self::resolve_model`].
    pub(super) fn resolve_role(
        &self,
        req: &TurnRequest,
    ) -> Result<Arc<dyn sven_model::ModelProvider>, String> {
        let Some(role) = &req.role else {
            return Ok(self.resolve_model(&req.model));
        };
        let resolver = self
            .model_resolver
            .as_ref()
            .ok_or_else(|| format!("model role `{role}` is not provided by the host"))?;
        resolver(role).map_err(|e| format!("model role `{role}` is not provided by the host: {e}"))
    }

    /// Resolve the model provider, honouring a per-state override when both
    /// an override and a resolver are present.
    pub(super) fn resolve_model(
        &self,
        model: &Option<String>,
    ) -> Arc<dyn sven_model::ModelProvider> {
        if let (Some(name), Some(resolver)) = (model.as_ref(), self.model_resolver.as_ref()) {
            match resolver(name) {
                Ok(m) => return m,
                Err(e) => {
                    tracing::warn!(
                        model = %name,
                        error = %e,
                        "TurnExecutor: model override failed; using default"
                    );
                }
            }
        }
        Arc::clone(&self.default_model)
    }
}
