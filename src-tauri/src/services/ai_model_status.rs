//! What the configured chat model of the embedded runtime is doing right now:
//! on disk, downloading, stopped half-way, or not this provider's concern.
//!
//! Computed from disk and process memory on every call — nothing is stored —
//! so it holds across restarts without a table of its own. The planners are
//! pure; `chat_model_status` gathers their inputs.

use std::path::Path;

use serde::Serialize;

use crate::ai::model_catalog::{self, CatalogModel, ModelKind};
use crate::ai::model_manager;
use crate::db::Database;
use crate::models::error::Result;
use crate::services::ai::AiService;

/// Everything `plan_chat_model_status` decides from.
pub struct ChatModelStatusInput<'a> {
    pub provider: &'a str,
    /// The embedded runtime is compiled in and can run on this host.
    pub runtime_supported: bool,
    pub model_id: &'a str,
    /// The model's catalog entry; `None` for a model outside the catalog.
    pub catalog: Option<&'a CatalogModel>,
    pub file_exists: bool,
    /// A download or link of this model is running.
    pub active: bool,
    pub partial_bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "state", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum ChatModelStatus {
    /// Another provider, or no embedded runtime on this machine.
    NotApplicable,
    Ready {
        model_id: String,
    },
    /// Downloading or verifying.
    Downloading {
        model_id: String,
        display_name: String,
    },
    /// Not on disk and nothing running. `partial_bytes` is what a stopped
    /// download left; `downloadable` is false outside the catalog.
    NotDownloaded {
        model_id: String,
        display_name: String,
        partial_bytes: u64,
        total_bytes: u64,
        downloadable: bool,
    },
}

pub fn plan_chat_model_status(input: &ChatModelStatusInput) -> ChatModelStatus {
    if input.provider != "llamacpp" || !input.runtime_supported {
        return ChatModelStatus::NotApplicable;
    }
    let model_id = input.model_id.to_string();
    if input.file_exists {
        return ChatModelStatus::Ready { model_id };
    }
    let display_name = input
        .catalog
        .map(|m| m.display_name.to_string())
        .unwrap_or_else(|| model_id.clone());
    if input.active {
        return ChatModelStatus::Downloading { model_id, display_name };
    }
    ChatModelStatus::NotDownloaded {
        model_id,
        display_name,
        partial_bytes: input.partial_bytes,
        total_bytes: input.catalog.map(|m| m.size_bytes).unwrap_or(0),
        downloadable: input.catalog.is_some(),
    }
}

/// Status of the configured chat model. `active_ids` are the models with a
/// download or link running.
pub fn chat_model_status(db: &Database, app_data_dir: &Path, active_ids: &[String]) -> Result<ChatModelStatus> {
    let config = AiService::get_config(db)?;
    let model_id = config.model.as_str();
    let file_exists =
        !model_id.is_empty() && model_manager::model_path(app_data_dir, ModelKind::Chat, model_id).exists();
    Ok(plan_chat_model_status(&ChatModelStatusInput {
        provider: &config.provider,
        runtime_supported: runtime_supported(),
        model_id,
        catalog: model_catalog::find(model_id),
        file_exists,
        active: active_ids.iter().any(|id| id == model_id),
        partial_bytes: model_manager::partial_bytes(app_data_dir, model_id).unwrap_or(0),
    }))
}

/// The embedded runtime is in this build and can run on this host (not an
/// Intel Mac — see `gpu_plan::embedded_runtime_supported`).
fn runtime_supported() -> bool {
    cfg!(feature = "llamacpp")
        && crate::ai::gpu_plan::embedded_runtime_supported(std::env::consts::OS, std::env::consts::ARCH)
}

/// Whether a finished download should start the classification that waited
/// for it: only the configured chat model of the embedded runtime.
pub fn should_classify_after_download(
    completed_id: &str,
    kind: ModelKind,
    provider: &str,
    configured_model: &str,
) -> bool {
    kind == ModelKind::Chat && provider == "llamacpp" && completed_id == configured_model
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ai::model_catalog;

    const NINE_B: &str = "qwen3.5-9b-q4_k_m";

    fn input<'a>(provider: &'a str, model_id: &'a str) -> ChatModelStatusInput<'a> {
        ChatModelStatusInput {
            provider,
            runtime_supported: true,
            model_id,
            catalog: model_catalog::find(model_id),
            file_exists: false,
            active: false,
            partial_bytes: 0,
        }
    }

    #[test]
    fn providers_other_than_the_embedded_runtime_have_no_model_to_download() {
        for provider in ["ollama", "openrouter", "openai_compatible"] {
            assert_eq!(
                plan_chat_model_status(&input(provider, NINE_B)),
                ChatModelStatus::NotApplicable,
                "{provider}"
            );
        }
    }

    /// On an Intel Mac the embedded runtime cannot run at all, so there is
    /// nothing to download or wait for.
    #[test]
    fn an_unsupported_embedded_runtime_has_no_model_to_download() {
        let status = plan_chat_model_status(&ChatModelStatusInput {
            runtime_supported: false,
            ..input("llamacpp", NINE_B)
        });
        assert_eq!(status, ChatModelStatus::NotApplicable);
    }

    #[test]
    fn a_model_file_on_disk_is_ready() {
        let status = plan_chat_model_status(&ChatModelStatusInput {
            file_exists: true,
            ..input("llamacpp", NINE_B)
        });
        assert_eq!(
            status,
            ChatModelStatus::Ready {
                model_id: NINE_B.to_string()
            }
        );
    }

    #[test]
    fn a_running_operation_on_the_configured_model_is_downloading() {
        let status = plan_chat_model_status(&ChatModelStatusInput {
            active: true,
            partial_bytes: 400,
            ..input("llamacpp", NINE_B)
        });
        assert_eq!(
            status,
            ChatModelStatus::Downloading {
                model_id: NINE_B.to_string(),
                display_name: "Qwen 3.5 9B".to_string(),
            }
        );
    }

    #[test]
    fn a_stopped_download_reports_what_its_partial_file_holds() {
        let status = plan_chat_model_status(&ChatModelStatusInput {
            partial_bytes: 400,
            ..input("llamacpp", NINE_B)
        });
        let total = model_catalog::find(NINE_B).unwrap().size_bytes;
        assert_eq!(
            status,
            ChatModelStatus::NotDownloaded {
                model_id: NINE_B.to_string(),
                display_name: "Qwen 3.5 9B".to_string(),
                partial_bytes: 400,
                total_bytes: total,
                downloadable: true,
            }
        );
    }

    /// A model that left the catalog cannot be downloaded again: the user has
    /// to pick another one in Settings.
    #[test]
    fn a_missing_model_outside_the_catalog_is_not_downloadable() {
        let status = plan_chat_model_status(&input("llamacpp", "retired-model"));
        assert_eq!(
            status,
            ChatModelStatus::NotDownloaded {
                model_id: "retired-model".to_string(),
                display_name: "retired-model".to_string(),
                partial_bytes: 0,
                total_bytes: 0,
                downloadable: false,
            }
        );
    }

    #[test]
    fn the_frontend_reads_camel_case_fields_under_a_state_tag() {
        let status = ChatModelStatus::NotDownloaded {
            model_id: "m".to_string(),
            display_name: "M".to_string(),
            partial_bytes: 0,
            total_bytes: 0,
            downloadable: true,
        };
        assert_eq!(
            serde_json::to_value(&status).unwrap(),
            serde_json::json!({
                "state": "notDownloaded",
                "modelId": "m",
                "displayName": "M",
                "partialBytes": 0,
                "totalBytes": 0,
                "downloadable": true,
            })
        );
        assert_eq!(
            serde_json::to_value(ChatModelStatus::NotApplicable).unwrap(),
            serde_json::json!({ "state": "notApplicable" })
        );
    }

    #[test]
    fn classification_resumes_only_when_the_configured_embedded_chat_model_lands() {
        let cases = [
            (NINE_B, ModelKind::Chat, "llamacpp", NINE_B, true),
            ("qwen3.5-4b-q4_k_m", ModelKind::Chat, "llamacpp", NINE_B, false),
            (
                "nomic-embed-text-v1.5-q4_k_m",
                ModelKind::Embedding,
                "llamacpp",
                NINE_B,
                false,
            ),
            (NINE_B, ModelKind::Chat, "openrouter", NINE_B, false),
        ];
        for (completed, kind, provider, configured, expected) in cases {
            assert_eq!(
                should_classify_after_download(completed, kind, provider, configured),
                expected,
                "{completed} {kind:?} {provider} {configured}"
            );
        }
    }

    #[test]
    fn another_provider_reads_as_not_applicable_from_the_database() {
        let db = crate::db::Database::new_for_testing().unwrap();
        db.set_preference("ai_provider", "openai_compatible").unwrap();
        let dir = tempfile::tempdir().unwrap();

        let status = chat_model_status(&db, dir.path(), &[]).unwrap();

        assert_eq!(status, ChatModelStatus::NotApplicable);
    }

    #[test]
    fn the_configured_models_partial_file_and_running_operation_are_read() {
        if !runtime_supported() {
            return; // no embedded runtime in this build or on this host
        }
        let db = crate::db::Database::new_for_testing().unwrap();
        db.set_preference("ai_provider", "llamacpp").unwrap();
        db.set_preference("ai_model", NINE_B).unwrap();
        let dir = tempfile::tempdir().unwrap();
        let dest = model_manager::model_path(dir.path(), ModelKind::Chat, NINE_B);
        std::fs::create_dir_all(dest.parent().unwrap()).unwrap();
        std::fs::write(dest.with_extension("gguf.partial"), vec![0u8; 10]).unwrap();

        let stopped = chat_model_status(&db, dir.path(), &[]).unwrap();
        let running = chat_model_status(&db, dir.path(), &[NINE_B.to_string()]).unwrap();

        assert!(
            matches!(stopped, ChatModelStatus::NotDownloaded { partial_bytes: 10, .. }),
            "{stopped:?}"
        );
        assert!(matches!(running, ChatModelStatus::Downloading { .. }), "{running:?}");
    }
}
