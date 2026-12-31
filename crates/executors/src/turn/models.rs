// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! Which model answers a turn: the host's provider for the request's role,
//! the model the request names, or the executor's default when it names none.

use std::sync::Arc;

use sven_vocab::TurnRequest;

use super::TurnExecutor;

impl TurnExecutor {
    /// The provider for the turn: the host's provider for its `role`, else
    /// the model it names, else the executor's default.
    ///
    /// # Errors
    ///
    /// When the role or the model it names cannot be had. The default never
    /// stands in for it: the work would go to a provider, and at a price,
    /// that whoever named the model did not choose.
    pub(super) fn resolve_model(
        &self,
        req: &TurnRequest,
    ) -> Result<Arc<dyn sven_model::ModelProvider>, String> {
        if let Some(role) = &req.role {
            return self
                .provider_named(role)
                .map_err(|e| format!("model role `{role}` is not provided by the host{e}"));
        }
        let Some(model) = &req.model else {
            return Ok(Arc::clone(&self.default_model));
        };
        self.provider_named(model).map_err(|e| {
            format!("the model `{model}` cannot be used{e}, and no other model was asked")
        })
    }

    /// What the host's resolver answers for `name`; the error is empty, or
    /// starts with `: `.
    fn provider_named(&self, name: &str) -> Result<Arc<dyn sven_model::ModelProvider>, String> {
        let resolver = self.model_resolver.as_ref().ok_or_else(String::new)?;
        resolver(name).map_err(|e| format!(": {e}"))
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::sync::Mutex;

    use sven_model_mock::MockProvider;

    use super::*;
    use crate::ThreadStore;

    /// An executor whose default answers as `mock`, with `resolver`.
    fn executor(resolver: Option<sven_turn::ModelResolver>) -> TurnExecutor {
        TurnExecutor::new(
            Arc::new(MockProvider),
            resolver,
            Arc::new(sven_tool_registry::ToolRegistry::new()),
            Arc::new(Mutex::new(ThreadStore::new())),
            Arc::new(Mutex::new(HashMap::new())),
            Arc::new(tokio::sync::Mutex::new(None)),
        )
    }

    fn naming(model: &str) -> TurnRequest {
        TurnRequest {
            model: Some(model.into()),
            ..TurnRequest::default()
        }
    }

    fn refusal(executor: &TurnExecutor, request: &TurnRequest) -> String {
        match executor.resolve_model(request) {
            Ok(model) => panic!("{} answered instead", model.model_name()),
            Err(error) => error,
        }
    }

    #[test]
    fn a_named_model_that_cannot_be_set_up_fails_the_turn_and_is_named() {
        let failing = executor(Some(Arc::new(|_: &str| anyhow::bail!("no key for it"))));
        let error = refusal(&failing, &naming("acme/large"));
        assert!(error.contains("`acme/large`"), "{error}");
        assert!(error.contains("no key for it"), "{error}");
    }

    #[test]
    fn a_named_model_fails_the_turn_where_the_host_can_choose_none() {
        let error = refusal(&executor(None), &naming("acme/large"));
        assert!(error.contains("`acme/large`"), "{error}");
    }

    #[test]
    fn a_turn_that_names_no_model_gets_the_default() {
        let answered = executor(None).resolve_model(&TurnRequest::default());
        assert_eq!(
            answered.map(|m| m.model_name().to_string()).ok(),
            Some(sven_model::ModelProvider::model_name(&MockProvider).to_string())
        );
    }
}
