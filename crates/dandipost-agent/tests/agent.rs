//! The assistant against the real Dandipost tools (in-process MCP server, mock
//! provider, temporary data folder) with a scripted AI.

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use dandipost_agent::{
    Agent, Brain, DandipostServer, ImportRules, Item, Progress, ProposalStatus, parse_reply,
};
use dandipost_core::providers::mock::MockProvider;
use dandipost_core::{
    Dandipost, DandipostOptions, FileSecretStore, ProviderRegistry, SchedulerConfig,
};
use serde_json::{Value, json};

/// One scripted answer, given the instructions and the prompt.
type Step = Box<dyn Fn(&str, &str) -> String + Send>;

/// Answers from a list, one per call, each seeing the prompt it answers.
struct Script {
    steps: Mutex<Vec<Step>>,
    prompts: Mutex<Vec<String>>,
}

impl Script {
    fn new(steps: Vec<Step>) -> Self {
        Self {
            steps: Mutex::new(steps.into_iter().rev().collect()),
            prompts: Mutex::new(Vec::new()),
        }
    }
}

#[async_trait]
impl Brain for Script {
    async fn answer(&self, system: &str, user: &str) -> Result<String, String> {
        self.prompts.lock().unwrap().push(user.to_string());
        let step = self
            .steps
            .lock()
            .unwrap()
            .pop()
            .ok_or("the script ran out")?;
        Ok(step(system, user))
    }
}

async fn setup(dir: &std::path::Path) -> (Dandipost, String) {
    let mut registry = ProviderRegistry::new();
    registry.register(Arc::new(MockProvider::new()));
    let dandipost = Dandipost::open_with(
        dir,
        DandipostOptions {
            clock: Arc::new(dandipost_core::SystemClock),
            secrets: Box::new(FileSecretStore::new(dir.join("secrets.json"))),
            registry,
            config: SchedulerConfig::default(),
        },
    )
    .unwrap();
    let mut f = dandipost_core::Fields::new();
    f.insert("name".into(), json!("Shop"));
    let id = dandipost.add_channel("mock", f).await.unwrap().id;
    (dandipost, id)
}

async fn agent(dandipost: &Dandipost) -> Agent {
    Agent::start(DandipostServer::new(
        dandipost.clone(),
        ImportRules::default(),
    ))
    .await
    .unwrap()
}

#[tokio::test]
async fn reads_at_once_and_proposes_changes() {
    let dir = tempfile::tempdir().unwrap();
    let (dandipost, channel) = setup(dir.path()).await;
    let agent = agent(&dandipost).await;

    // The tool list is Dandipost's MCP tools, with read and change marked.
    let system = agent.system_prompt("Now: test");
    assert!(system.contains("- list_channels [read]"), "{system}");
    assert!(system.contains("- create_post [change]"), "{system}");
    assert!(system.contains("describe_tool [read]"));

    let ch = channel.clone();
    let brain = Script::new(vec![
        Box::new(|system, user| {
            // The instructions, tools and time travel in the message itself.
            assert_eq!(system, dandipost_agent::SYSTEM);
            assert!(user.contains("- create_post [change]"), "{user}");
            assert!(user.contains("USER: Post hello on Shop"), "{user}");
            assert!(
                user.trim_end()
                    .ends_with("Now: test\nUse this date and time, not any other clock."),
                "{user}"
            );
            r#"{"text":"","toolCalls":[{"name":"list_channels","arguments":{}}]}"#.into()
        }),
        Box::new(move |_, user| {
            // The read tool's result came back.
            assert!(user.contains("TOOL RESULT (ok)"), "{user}");
            assert!(user.contains(&ch), "{user}");
            format!(
                "Here is the plan.\n```json\n{}\n```",
                json!({
                    "text": "I can post this now. Apply the card below.",
                    "toolCalls": [{
                        "name": "create_post",
                        "arguments": {"channelIds": [ch], "content": "Hello from the assistant", "mode": "now"},
                        "summary": "Publish the post on Shop now"
                    }]
                })
            )
        }),
    ]);

    let seen = Mutex::new(Vec::new());
    let history = vec![Item::User {
        text: "Post hello on Shop".into(),
    }];
    let new = agent
        .turn(&brain, &history, "Now: test", &|p: Progress| {
            seen.lock().unwrap().push(
                serde_json::to_value(&p).unwrap()["kind"]
                    .as_str()
                    .unwrap()
                    .to_string(),
            );
        })
        .await
        .unwrap();

    assert!(
        matches!(&new[0], Item::Tool { name, ok: true, .. } if name == "list_channels"),
        "{new:?}"
    );
    let Item::Proposal {
        name,
        status,
        arguments,
        summary,
        ..
    } = &new[1]
    else {
        panic!("{new:?}")
    };
    assert_eq!(name, "create_post");
    assert_eq!(*status, ProposalStatus::Pending);
    assert_eq!(summary, "Publish the post on Shop now");
    assert!(matches!(&new[2], Item::Assistant { text } if text.contains("Apply")));
    let kinds = seen.lock().unwrap().clone();
    assert!(
        kinds.contains(&"thinking".to_string()) && kinds.contains(&"running".to_string()),
        "{kinds:?}"
    );

    // Nothing was saved before Apply.
    let before = agent.apply("list_posts", &json!({})).await;
    assert!(
        !before.result.contains("Hello from the assistant"),
        "{}",
        before.result
    );

    // Apply answers the server's confirmation itself.
    let done = agent.apply(name, arguments).await;
    assert!(done.ok, "{}", done.result);
    let after = agent.apply("list_posts", &json!({})).await;
    assert!(
        after.result.contains("Hello from the assistant"),
        "{}",
        after.result
    );
}

#[tokio::test]
async fn unknown_tools_and_describe_go_back_to_the_ai() {
    let dir = tempfile::tempdir().unwrap();
    let (dandipost, _) = setup(dir.path()).await;
    let agent = agent(&dandipost).await;
    let brain = Script::new(vec![
        Box::new(|_, _| {
            r#"{"text":"","toolCalls":[{"name":"make_coffee","arguments":{}},{"name":"describe_tool","arguments":{"name":"create_post"}}]}"#.into()
        }),
        Box::new(|_, user| {
            assert!(
                user.contains("Dandipost has no tool named make_coffee"),
                "{user}"
            );
            assert!(user.contains("\"channelIds\""), "{user}");
            r#"{"text":"Done looking.","toolCalls":[]}"#.into()
        }),
    ]);
    let new = agent
        .turn(&brain, &[Item::User { text: "hi".into() }], "", &|_| {})
        .await
        .unwrap();
    assert_eq!(new.len(), 3, "{new:?}");
    assert!(matches!(new.last(), Some(Item::Assistant { text }) if text == "Done looking."));
}

#[tokio::test]
async fn stops_after_the_step_limit() {
    let dir = tempfile::tempdir().unwrap();
    let (dandipost, _) = setup(dir.path()).await;
    let agent = agent(&dandipost).await;
    let steps: Vec<Step> = (0..dandipost_agent::MAX_STEPS)
        .map(|_| {
            Box::new(|_: &str, _: &str| r#"{"toolCalls":[{"name":"list_channels"}]}"#.to_string())
                as Step
        })
        .collect();
    let brain = Script::new(steps);
    let new = agent
        .turn(
            &brain,
            &[Item::User {
                text: "loop".into(),
            }],
            "",
            &|_| {},
        )
        .await
        .unwrap();
    assert!(
        matches!(new.last(), Some(Item::Assistant { text }) if text.contains("too many steps"))
    );
    let prompts = brain.prompts.lock().unwrap();
    assert!(prompts.last().unwrap().contains("last step"));
}

#[test]
fn reads_replies_in_any_wrapping() {
    let plain = parse_reply("Sure, here you go: no JSON at all.");
    assert_eq!(plain.text, "Sure, here you go: no JSON at all.");
    assert!(plain.calls.is_empty());

    let fenced = parse_reply("```json\n{\"text\":\"Hi\",\"toolCalls\":[]}\n```");
    assert_eq!(fenced.text, "Hi");

    // Braces in prose before the object are skipped; string arguments are read.
    let messy = parse_reply(
        r#"Use {curly} braces. {"text":"","toolCalls":[{"name":"get_post","arguments":"{\"id\":\"p1\"}"}]} trailing"#,
    );
    assert_eq!(messy.calls.len(), 1);
    assert_eq!(messy.calls[0].arguments, json!({"id": "p1"}));
    assert_eq!(
        messy.calls[0].arguments.get("id").and_then(Value::as_str),
        Some("p1")
    );
}

#[test]
fn keeps_the_newest_conversation_within_budget() {
    let mut items = Vec::new();
    for i in 0..200 {
        items.push(Item::User {
            text: format!("message {i} {}", "x".repeat(200)),
        });
    }
    let out = dandipost_agent::render_conversation(&items, 5_000, false);
    assert!(out.chars().count() <= 5_200, "{}", out.len());
    assert!(out.contains("message 199"));
    assert!(!out.contains("message 0 "));
    assert!(out.contains("earlier entries left out"));
}

#[tokio::test]
async fn instructions_leave_room_for_the_conversation() {
    let dir = tempfile::tempdir().unwrap();
    let (dandipost, _) = setup(dir.path()).await;
    let agent = agent(&dandipost).await;
    let n = agent.system_prompt("").chars().count();
    eprintln!(
        "instructions: {n} characters, {} tools",
        agent.tools().len()
    );
    assert!(n < 24_000, "{n}");
}

#[tokio::test]
async fn words_written_while_looking_wait_for_the_end() {
    let dir = tempfile::tempdir().unwrap();
    let (dandipost, _) = setup(dir.path()).await;
    let agent = agent(&dandipost).await;
    // Words with a read call are held; the final answer replaces them.
    let brain = Script::new(vec![
        Box::new(|_, _| {
            r#"{"text":"Apply the card below.","toolCalls":[{"name":"list_channels"}]}"#.into()
        }),
        Box::new(|_, _| r#"{"text":"You have one channel, Shop.","toolCalls":[]}"#.into()),
    ]);
    let new = agent
        .turn(&brain, &[Item::User { text: "hi".into() }], "", &|_| {})
        .await
        .unwrap();
    let texts: Vec<&str> = new
        .iter()
        .filter_map(|i| match i {
            Item::Assistant { text } => Some(text.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(texts, ["You have one channel, Shop."], "{new:?}");

    // With nothing said at the end, the held words are shown.
    let brain = Script::new(vec![
        Box::new(|_, _| {
            r#"{"text":"Looking at your channels.","toolCalls":[{"name":"list_channels"}]}"#.into()
        }),
        Box::new(|_, _| r#"{"text":"","toolCalls":[]}"#.into()),
    ]);
    let new = agent
        .turn(&brain, &[Item::User { text: "hi".into() }], "", &|_| {})
        .await
        .unwrap();
    assert!(
        matches!(new.last(), Some(Item::Assistant { text }) if text == "Looking at your channels."),
        "{new:?}"
    );
}
