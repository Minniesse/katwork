use super::*;
use crate::{
    config::Config,
    types::{ModelTier, SpacePolicy},
};
use std::sync::Arc;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TokenPrice {
    pub input_micros_per_mtok: u64,
    pub output_micros_per_mtok: u64,
}
#[derive(Debug, Clone)]
pub struct ModelEntry {
    pub provider_id: String,
    pub model: String,
    pub tier: ModelTier,
    pub capabilities: Capabilities,
    pub max_output_tokens: u32,
    pub temperature: Option<f32>,
    pub price: Option<TokenPrice>,
    pub timeouts: ModelTimeouts,
}
#[derive(Clone)]
pub struct Selected {
    pub provider: Arc<dyn ModelProvider>,
    pub entry: ModelEntry,
}
pub struct Registry {
    entries: Vec<Selected>,
}
// Byte-level BPE models; initial defaults verified against provider catalogs 2026-10-23.
const MODELS: [(ModelTier, u32, &str, &str); 3] = [
    (
        ModelTier::Fast,
        2048,
        "gpt-4.1-nano",
        "claude-haiku-4-5-20251001",
    ),
    (
        ModelTier::Standard,
        4096,
        "gpt-4.1-mini",
        "claude-sonnet-4-6",
    ),
    (ModelTier::Strong, 8192, "gpt-4.1", "claude-opus-4-6"),
];
impl Registry {
    pub fn from_entries(entries: Vec<(ModelEntry, Arc<dyn ModelProvider>)>) -> Self {
        Self {
            entries: entries
                .into_iter()
                .map(|(entry, provider)| Selected { provider, entry })
                .collect(),
        }
    }
    pub fn from_config(config: &Config) -> Self {
        let mut entries = Vec::new();
        if config.openai.is_none()
            && config.anthropic.is_none()
            && config.local.is_none()
            && config.demo
        {
            let provider = FakeProvider::demo();
            #[cfg(feature = "smoke-fixtures")]
            let provider = std::env::var("KATWORK_SMOKE_HOLD_SECS")
                .ok()
                .and_then(|value| value.parse::<u64>().ok())
                .map(|seconds| FakeProvider::demo_held(std::time::Duration::from_secs(seconds)))
                .unwrap_or(provider);
            // A one-shot hold wins over the fixed one; the model guard's first-chunk limit must
            // outlast it.
            let timeouts = ModelTimeouts::HOSTED;
            #[cfg(feature = "smoke-fixtures")]
            let (provider, timeouts) = match std::env::var_os("KATWORK_SMOKE_HOLD_ONCE")
                .filter(|marker| !marker.is_empty())
            {
                Some(marker) => (
                    FakeProvider::demo_held_once(
                        std::path::Path::new(&marker),
                        std::time::Duration::from_secs(110),
                    ),
                    ModelTimeouts::LOCAL,
                ),
                None => (provider, timeouts),
            };
            let provider: Arc<dyn ModelProvider> = Arc::new(provider);
            for (tier, max_output_tokens, _, _) in MODELS {
                entries.push((
                    ModelEntry {
                        provider_id: provider.id().into(),
                        model: "demo".into(),
                        tier,
                        capabilities: provider.capabilities(),
                        max_output_tokens,
                        temperature: None,
                        price: None,
                        timeouts,
                    },
                    provider.clone(),
                ));
            }
        }
        for (id, env) in [
            ("openai", config.openai.as_ref()),
            ("anthropic", config.anthropic.as_ref()),
        ] {
            let Some(env) = env else {
                continue;
            };
            let mut configured = Vec::new();
            for (tier, max_output_tokens, openai, anthropic) in MODELS {
                let model = if id == "openai" { openai } else { anthropic };
                let provider = if id == "openai" {
                    RigProvider::openai(
                        env,
                        model,
                        OpenAiApi::Chat,
                        HttpLimits::for_entry(&ModelTimeouts::HOSTED),
                    )
                } else {
                    RigProvider::anthropic(
                        env,
                        model,
                        HttpLimits::for_entry(&ModelTimeouts::HOSTED),
                    )
                };
                match provider {
                    Ok(provider) => {
                        let provider: Arc<dyn ModelProvider> = Arc::new(provider);
                        configured.push((
                            ModelEntry {
                                provider_id: provider.id().into(),
                                model: model.into(),
                                tier,
                                capabilities: Capabilities {
                                    tools: true,
                                    residency: Residency::External,
                                    synthetic: false,
                                },
                                max_output_tokens,
                                temperature: None,
                                price: None,
                                timeouts: ModelTimeouts::HOSTED,
                            },
                            provider,
                        ));
                    }
                    Err(_) => {
                        tracing::warn!(provider_id = id, "provider_init_failed");
                        configured.clear();
                        break;
                    }
                }
            }
            entries.extend(configured);
        }
        if let Some(env) = &config.local {
            let mut configured = Vec::new();
            for (tier, max_output_tokens, _, _) in MODELS {
                let timeouts = ModelTimeouts::LOCAL;
                match RigProvider::local(env, HttpLimits::for_entry(&timeouts)) {
                    Ok(provider) => {
                        let entry = ModelEntry {
                            provider_id: provider.id().into(),
                            model: env.model.clone(),
                            tier,
                            capabilities: provider.capabilities(),
                            max_output_tokens,
                            temperature: None,
                            price: None,
                            timeouts,
                        };
                        configured.push((entry, Arc::new(provider) as Arc<dyn ModelProvider>));
                    }
                    Err(_) => {
                        tracing::warn!(provider_id = "local", "provider_init_failed");
                        configured.clear();
                        break;
                    }
                }
            }
            entries.extend(configured);
        }
        Self::from_entries(entries)
    }
    pub fn log_tiers(&self) {
        for (tier, _, _, _) in MODELS {
            let serving = |allow_external| {
                self.for_tier(tier, &SpacePolicy { allow_external })
                    .map(|s| format!("{}/{}", s.entry.provider_id, s.entry.model))
                    .unwrap_or_else(|_| "none".into())
            };
            tracing::info!(?tier, hosted_allowed = %serving(true), local_only = %serving(false), "model_tier");
        }
    }
    pub fn for_tier(
        &self,
        tier: ModelTier,
        space_policy: &SpacePolicy,
    ) -> Result<Selected, ModelError> {
        let mut denied = false;
        for selected in self.entries.iter().filter(|s| s.entry.tier == tier) {
            if selected.entry.capabilities.residency == Residency::External
                && !space_policy.allow_external
            {
                denied = true;
                continue;
            }
            return Ok(selected.clone());
        }
        Err(if denied {
            ModelError::ResidencyDenied
        } else {
            ModelError::ProviderUnavailable
        })
    }
}
