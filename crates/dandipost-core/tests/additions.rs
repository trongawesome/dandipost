//! Facade additions: the change counter, field defaults, error messages and
//! the provider registry.

mod common;

use std::sync::Arc;

use async_trait::async_trait;
use common::*;
use dandipost_core::providers::http::HttpClient;
use dandipost_core::providers::{AccountDetails, Connected, ProviderEnv, Secrets};
use dandipost_core::*;
use serde_json::{Value, json};

#[tokio::test]
async fn change_seq_moves_on_writes_only() {
    let e = env();
    let s0 = e.dandipost.change_seq();
    assert_eq!(e.dandipost.change_seq(), s0, "reads don't move it");
    let ch = e.channel("A").await;
    let s1 = e.dandipost.change_seq();
    assert!(s1 > s0);
    let p = e
        .schedule(&ch.id, "x", t0() + chrono::Duration::minutes(5))
        .await;
    let s2 = e.dandipost.change_seq();
    assert!(s2 > s1);
    e.dandipost.list_posts(None, None, None).await.unwrap();
    e.dandipost.scheduler_status().await.unwrap();
    assert_eq!(e.dandipost.change_seq(), s2);
    e.dandipost
        .update_post(
            &p.id,
            PostPatch {
                content: Some("y".into()),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    let s3 = e.dandipost.change_seq();
    assert!(s3 > s2);
    // The scheduler publishing counts.
    e.advance_min(5);
    e.dandipost.tick().await.unwrap();
    let s4 = e.dandipost.change_seq();
    assert!(s4 > s3);
    // Nothing due: no change.
    e.dandipost.tick().await.unwrap();
    assert_eq!(e.dandipost.change_seq(), s4);
    e.dandipost.delete_post(&p.id).await.unwrap();
    assert!(e.dandipost.change_seq() > s4);
}

#[tokio::test]
async fn change_seq_sees_other_processes() {
    let e = env();
    let other = open_at(
        e.dir.path(),
        e.clock.clone(),
        e.mock.clone(),
        SchedulerConfig::default(),
    );
    let s0 = e.dandipost.change_seq();
    other.set_late_window_minutes(30).await.unwrap();
    assert!(
        e.dandipost.change_seq() > s0,
        "a write through another connection counts"
    );
}

/// A fields provider whose connect echoes the fields it got.
struct Echo;

#[async_trait]
impl Provider for Echo {
    fn info(&self) -> ProviderInfo {
        ProviderInfo {
            id: "echo".into(),
            name: "Echo".into(),
            fields: vec![
                FieldSpec::new("service", "Service", FieldKind::Text, None)
                    .with_default("https://default.example")
                    .optional(),
                FieldSpec::new("name", "Name", FieldKind::Text, None),
            ],
            max_length: 10,
            ..Default::default()
        }
    }
    async fn connect(&self, fields: &Fields) -> Result<Connected, ProviderError> {
        Ok(Connected {
            account: AccountDetails {
                external_id: fields["service"].as_str().unwrap().into(),
                name: fields["name"].as_str().unwrap().into(),
                username: None,
                avatar_url: None,
            },
            secrets: Secrets::new(),
        })
    }
}

#[tokio::test]
async fn field_defaults_are_declared_and_applied() {
    let dir = tempfile::tempdir().unwrap();
    let mut registry = ProviderRegistry::new();
    registry.register(Arc::new(Echo));
    let dandipost = Dandipost::open_with(
        dir.path(),
        DandipostOptions {
            clock: Arc::new(MockClock::new(t0())),
            secrets: Box::new(MemorySecretStore::default()),
            registry,
            config: SchedulerConfig::default(),
        },
    )
    .unwrap();
    let info = dandipost.providers().await.remove(0);
    let v = serde_json::to_value(&info.fields[0]).unwrap();
    assert_eq!(v["defaultValue"], json!("https://default.example"));
    assert_eq!(v["required"], json!(false));
    assert_eq!(info.editor, "normal");
    assert_eq!(info.auth_kind, AuthKind::Fields);

    let mut f = Fields::new();
    f.insert("name".into(), json!("n"));
    f.insert("service".into(), json!(" "));
    let ch = dandipost.add_channel("echo", f).await.unwrap();
    assert_eq!(ch.name, "n");
    // external_id came from the default.
    let mut f = Fields::new();
    f.insert("name".into(), json!("n2"));
    let ch2 = dandipost.add_channel("echo", f).await.unwrap();
    assert_eq!(
        ch2.id, ch.id,
        "same account (default service) = same channel"
    );
}

#[test]
fn bluesky_declares_its_service_default() {
    let info = providers::describe(&providers::bluesky::Bluesky::new(HttpClient::default()));
    let service = info.fields.iter().find(|f| f.key == "service").unwrap();
    assert_eq!(
        service.default_value.as_deref(),
        Some("https://bsky.social")
    );
    assert!(!service.required);
}

#[tokio::test]
async fn errors_read_as_sentences_and_have_codes() {
    let e = env();
    let err = e
        .dandipost
        .create_post(NewPost::default())
        .await
        .unwrap_err();
    assert_eq!(err.to_string(), "Pick at least one channel");
    assert_eq!(err.code(), "invalid");
    let err = e.dandipost.get_post("nope").await.unwrap_err();
    assert_eq!(
        err.to_string(),
        "Could not find post nope. It may have been deleted."
    );
    assert_eq!(err.code(), "not_found");
    let err = Error::from(ProviderError::BadBody("text too long".into()));
    assert_eq!(err.to_string(), "Text too long");
    assert_eq!(err.code(), "provider_bad_body");
    assert_eq!(
        Error::from(ProviderError::RefreshToken).to_string(),
        "The sign-in for this channel has expired"
    );
    assert_eq!(
        serde_json::to_value(Error::Invalid("x".into())).unwrap(),
        Value::String("X".into())
    );
}

#[test]
fn registry_lists_builtins_and_mocks_on_request() {
    // Derived from the `providers!` list, so adding a provider needs no edit
    // here: every module registers (none depends on the environment), its id
    // is the module name with `-` for `_`, and the test providers (`mock*`)
    // appear only when asked for.
    let http = HttpClient::default();
    let ids = |mock| {
        let mut v = ProviderRegistry::with_env(&ProviderEnv {
            http: http.clone(),
            mock_enabled: mock,
        })
        .all()
        .map(|p| p.info().id)
        .collect::<Vec<_>>();
        v.sort();
        v
    };
    let mut expected: Vec<String> = dandipost_core::providers::BUILTIN_MODULES
        .iter()
        .map(|m| m.replace('_', "-"))
        .collect();
    // One module, two ways to connect.
    expected.push("pinterest-sandbox".into());
    expected.sort();
    assert_eq!(ids(true), expected);
    let real: Vec<String> = expected
        .iter()
        .filter(|id| !id.starts_with("mock"))
        .cloned()
        .collect();
    assert_eq!(ids(false), real);
    assert!(!real.is_empty());
    // The five priority platforms are always listed, whatever is configured.
    for id in ["x", "linkedin", "facebook", "instagram", "tiktok"] {
        assert!(real.iter().any(|r| r == id), "{id} missing from {real:?}");
    }
}

#[tokio::test]
async fn existing_providers_still_publish_through_the_new_path() {
    // The mock provider implements only `publish`/`comment`/`refresh`; the
    // scheduler calls `publish_with`/`refresh_with`, whose defaults delegate.
    let e = env();
    let ch = e.channel("A").await;
    let p = e
        .schedule(&ch.id, "<p>Hi <strong>you</strong></p>", t0())
        .await;
    e.mock.fail_next(ProviderError::RefreshToken);
    e.dandipost.tick().await.unwrap();
    assert_eq!(e.post(&p.id).await.status, PostStatus::Published);
    assert_eq!(e.mock.refreshes(), 1);
    let call = &e.mock.published()[0];
    assert_eq!(
        call.content, "Hi 𝘆𝗼𝘂",
        "converted with the default `normal` editor"
    );
    assert_eq!(call.token.as_deref(), Some("refreshed-1"));
}
