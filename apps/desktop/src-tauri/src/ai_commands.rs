//! Tauri commands for AI writing (dandipost-core 0.10): settings, test, rewrite,
//! generate, split and images. Same rules as `commands.rs`: one `args`
//! object each, the work in [`ops`]. Keys go in and never come out.

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

use dandipost_core::ai_apple::AppleStatus;
use dandipost_core::ai_cli::ToolDetection;
use dandipost_core::ai_local::LocalDetection;
use dandipost_core::{
    AiDraft, AiGenerate, AiImageRequest, AiRewrite, AiSettings, AiSettingsInput, AiSplit,
    AiTestResult, AiThread, Dandipost, ImageAiInput, Media,
};
use serde::Deserialize;
use tauri::State;

use crate::commands::{message, CmdError, CmdResult, NoArgs};

#[derive(Debug, Clone, Deserialize)]
pub struct SettingsArgs {
    pub settings: AiSettingsInput,
}

/// `test_ai`: the settings typed in the form, or none for the saved ones.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct TestArgs {
    #[serde(default)]
    pub settings: Option<AiSettingsInput>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ImageSettingsArgs {
    pub settings: ImageAiInput,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct TestImageArgs {
    #[serde(default)]
    pub settings: Option<ImageAiInput>,
}

/// `jobId` (optional on every request that writes): names the request so
/// `ai_cancel` can stop it. Stopping drops the request: the connection to
/// the AI service closes (a model on this computer stops working on it)
/// and the Apple Intelligence helper is ended.
#[derive(Debug, Clone, Deserialize)]
pub struct RewriteArgs {
    pub request: AiRewrite,
    #[serde(default, rename = "jobId")]
    pub job_id: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct GenerateArgs {
    pub request: AiGenerate,
    #[serde(default, rename = "jobId")]
    pub job_id: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct SplitArgs {
    pub request: AiSplit,
    #[serde(default, rename = "jobId")]
    pub job_id: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct CancelArgs {
    #[serde(rename = "jobId")]
    pub job_id: String,
}

/// Requests that can be stopped, by `jobId`.
fn jobs() -> &'static Mutex<HashMap<String, tokio::task::AbortHandle>> {
    static JOBS: OnceLock<Mutex<HashMap<String, tokio::task::AbortHandle>>> = OnceLock::new();
    JOBS.get_or_init(Default::default)
}

/// Runs `work` as a task that `ai_cancel {jobId}` can stop. A stopped
/// request answers with the code `ai_cancelled`.
pub(crate) async fn cancellable<T: Send + 'static>(
    job_id: Option<String>,
    work: impl std::future::Future<Output = CmdResult<T>> + Send + 'static,
) -> CmdResult<T> {
    let task = tauri::async_runtime::spawn(work);
    let Some(id) = job_id else {
        return task.await.map_err(|_| cancelled())?;
    };
    {
        let tauri::async_runtime::JoinHandle::Tokio(h) = &task;
        jobs()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(id.clone(), h.abort_handle());
    }
    let out = task.await.map_err(|_| cancelled());
    jobs().lock().unwrap_or_else(|e| e.into_inner()).remove(&id);
    out?
}

fn cancelled() -> CmdError {
    CmdError {
        code: "ai_cancelled".into(),
        message: "Stopped.".into(),
        coded: None,
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct ImageArgs {
    pub request: AiImageRequest,
}

/// The command bodies, callable from tests.
pub mod ops {
    use super::*;

    pub async fn ai_settings(p: &Dandipost) -> CmdResult<AiSettings> {
        p.ai_settings().await.map_err(message)
    }
    pub async fn set_ai_settings(p: &Dandipost, a: SettingsArgs) -> CmdResult<AiSettings> {
        p.set_ai_settings(a.settings).await.map_err(message)
    }
    pub async fn clear_ai_settings(p: &Dandipost) -> CmdResult<()> {
        p.clear_ai_settings().await.map_err(message)
    }
    pub async fn test_ai(p: &Dandipost, a: TestArgs) -> CmdResult<AiTestResult> {
        p.test_ai(a.settings).await.map_err(message)
    }
    pub async fn set_image_ai_settings(
        p: &Dandipost,
        a: ImageSettingsArgs,
    ) -> CmdResult<AiSettings> {
        p.set_image_ai_settings(a.settings).await.map_err(message)
    }
    pub async fn clear_image_ai_settings(p: &Dandipost) -> CmdResult<AiSettings> {
        p.clear_image_ai_settings().await.map_err(message)
    }
    pub async fn test_image_ai(p: &Dandipost, a: TestImageArgs) -> CmdResult<AiTestResult> {
        p.test_image_ai(a.settings).await.map_err(message)
    }
    pub async fn ai_rewrite(p: &Dandipost, a: RewriteArgs) -> CmdResult<String> {
        p.ai_rewrite(a.request).await.map_err(message)
    }
    pub async fn ai_generate(p: &Dandipost, a: GenerateArgs) -> CmdResult<Vec<AiDraft>> {
        p.ai_generate(a.request).await.map_err(message)
    }
    pub async fn ai_split(p: &Dandipost, a: SplitArgs) -> CmdResult<AiThread> {
        p.ai_split(a.request).await.map_err(message)
    }
    pub async fn ai_image(p: &Dandipost, a: ImageArgs) -> CmdResult<Media> {
        p.ai_image(a.request).await.map_err(message)
    }
    pub async fn detect_local_ai(p: &Dandipost) -> CmdResult<LocalDetection> {
        Ok(p.detect_local_ai().await)
    }
    pub async fn apple_ai_status(p: &Dandipost) -> CmdResult<AppleStatus> {
        Ok(p.apple_ai_status().await)
    }
    pub async fn detect_ai_tools(p: &Dandipost) -> CmdResult<ToolDetection> {
        Ok(p.detect_ai_tools().await)
    }
    /// Stops the request named `jobId`; `true` when one was running.
    pub fn ai_cancel(a: CancelArgs) -> CmdResult<bool> {
        let h = jobs()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&a.job_id);
        Ok(h.map(|h| h.abort()).is_some())
    }
}

#[tauri::command]
pub async fn ai_settings(dandipost: State<'_, Dandipost>, args: NoArgs) -> CmdResult<AiSettings> {
    let _ = args;
    ops::ai_settings(&dandipost).await
}

#[tauri::command]
pub async fn set_ai_settings(
    dandipost: State<'_, Dandipost>,
    args: SettingsArgs,
) -> CmdResult<AiSettings> {
    ops::set_ai_settings(&dandipost, args).await
}

#[tauri::command]
pub async fn clear_ai_settings(dandipost: State<'_, Dandipost>, args: NoArgs) -> CmdResult<()> {
    let _ = args;
    ops::clear_ai_settings(&dandipost).await
}

#[tauri::command]
pub async fn test_ai(dandipost: State<'_, Dandipost>, args: TestArgs) -> CmdResult<AiTestResult> {
    ops::test_ai(&dandipost, args).await
}

#[tauri::command]
pub async fn set_image_ai_settings(
    dandipost: State<'_, Dandipost>,
    args: ImageSettingsArgs,
) -> CmdResult<AiSettings> {
    ops::set_image_ai_settings(&dandipost, args).await
}

#[tauri::command]
pub async fn clear_image_ai_settings(
    dandipost: State<'_, Dandipost>,
    args: NoArgs,
) -> CmdResult<AiSettings> {
    let _ = args;
    ops::clear_image_ai_settings(&dandipost).await
}

#[tauri::command]
pub async fn test_image_ai(
    dandipost: State<'_, Dandipost>,
    args: TestImageArgs,
) -> CmdResult<AiTestResult> {
    ops::test_image_ai(&dandipost, args).await
}

#[tauri::command]
pub async fn ai_rewrite(dandipost: State<'_, Dandipost>, args: RewriteArgs) -> CmdResult<String> {
    let p = dandipost.inner().clone();
    cancellable(args.job_id.clone(), async move {
        ops::ai_rewrite(&p, args).await
    })
    .await
}

#[tauri::command]
pub async fn ai_generate(
    dandipost: State<'_, Dandipost>,
    args: GenerateArgs,
) -> CmdResult<Vec<AiDraft>> {
    let p = dandipost.inner().clone();
    cancellable(args.job_id.clone(), async move {
        ops::ai_generate(&p, args).await
    })
    .await
}

#[tauri::command]
pub async fn ai_split(dandipost: State<'_, Dandipost>, args: SplitArgs) -> CmdResult<AiThread> {
    let p = dandipost.inner().clone();
    cancellable(
        args.job_id.clone(),
        async move { ops::ai_split(&p, args).await },
    )
    .await
}

/// Looks for model apps on this computer (only when asked: the AI
/// settings screen, "Check again").
#[tauri::command]
pub async fn detect_local_ai(
    dandipost: State<'_, Dandipost>,
    args: NoArgs,
) -> CmdResult<LocalDetection> {
    let _ = args;
    ops::detect_local_ai(&dandipost).await
}

#[tauri::command]
pub async fn apple_ai_status(
    dandipost: State<'_, Dandipost>,
    args: NoArgs,
) -> CmdResult<AppleStatus> {
    let _ = args;
    ops::apple_ai_status(&dandipost).await
}

/// The signed-in AI tools on this computer (Claude Code, Codex, Gemini
/// CLI), only when asked (the AI settings screen, Rescan).
#[tauri::command]
pub async fn detect_ai_tools(
    dandipost: State<'_, Dandipost>,
    args: NoArgs,
) -> CmdResult<ToolDetection> {
    let _ = args;
    ops::detect_ai_tools(&dandipost).await
}

#[tauri::command]
pub async fn ai_cancel(args: CancelArgs) -> CmdResult<bool> {
    ops::ai_cancel(args)
}

#[tauri::command]
pub async fn ai_image(dandipost: State<'_, Dandipost>, args: ImageArgs) -> CmdResult<Media> {
    ops::ai_image(&dandipost, args).await
}
