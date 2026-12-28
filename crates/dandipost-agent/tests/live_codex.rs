//! A real turn with the Codex signed in on this computer. Not run by
//! default: `cargo test -p dandipost-agent --test live_codex -- --ignored --nocapture`.

use std::sync::Arc;

use dandipost_agent::{Agent, DandipostServer, ImportRules, Item};
use dandipost_core::providers::mock::MockProvider;
use dandipost_core::{
    AiProvider, AiSettingsInput, Dandipost, DandipostOptions, FileSecretStore, ProviderRegistry,
    SchedulerConfig,
};
use serde_json::json;

#[tokio::test]
#[ignore = "runs the real Codex"]
async fn codex_proposes_a_scheduled_post() {
    let dir = tempfile::tempdir().unwrap();
    let mut registry = ProviderRegistry::new();
    registry.register(Arc::new(MockProvider::new()));
    let dandipost = Dandipost::open_with(
        dir.path(),
        DandipostOptions {
            clock: Arc::new(dandipost_core::SystemClock),
            secrets: Box::new(FileSecretStore::new(dir.path().join("secrets.json"))),
            registry,
            config: SchedulerConfig::default(),
        },
    )
    .unwrap();
    let mut f = dandipost_core::Fields::new();
    f.insert("name".into(), json!("Shop"));
    dandipost.add_channel("mock", f).await.unwrap();
    dandipost
        .set_ai_settings(AiSettingsInput {
            provider: AiProvider::Codex,
            ..Default::default()
        })
        .await
        .unwrap();

    let agent = Agent::start(DandipostServer::new(
        dandipost.clone(),
        ImportRules::default(),
    ))
    .await
    .unwrap();
    let zone = dandipost.zone();
    let now = chrono::Utc::now().with_timezone(&zone);
    let context = format!(
        "NOW\n{} ({}), time zone {}.",
        now.format("%A %-d %B %Y, %H:%M"),
        now.format("%Y-%m-%dT%H:%M:%S%:z"),
        zone.name()
    );
    let later = (now + chrono::Duration::hours(2))
        .format("%-I%P")
        .to_string();
    let history = vec![Item::User {
        text: format!(
            "Write this and schedule it on Shop later today at {later}: This portfolio is awesome https://pafolios.com/pablo-martinez-diaz"
        ),
    }];
    let new = agent
        .turn(&dandipost, &history, &context, &|p| {
            eprintln!("progress: {}", serde_json::to_string(&p).unwrap())
        })
        .await
        .unwrap();
    for it in &new {
        eprintln!("ITEM {}", serde_json::to_string(it).unwrap());
    }
    assert!(
        new.iter()
            .any(|i| matches!(i, Item::Proposal { name, .. } if name == "create_post")),
        "{new:#?}"
    );
}
