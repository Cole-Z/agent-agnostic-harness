use agent_agnostic_harness::{
    a2a::{self, Remote, Version},
    agent::{Agent, Conversation, Reply, Thread},
    transport,
};
use anyhow::Result;
use async_trait::async_trait;
use serde_json::{json, Value};
use std::{sync::Arc, time::Duration};

struct Example;
#[async_trait]
impl Agent for Example {
    async fn respond(&self, conv: &Conversation) -> Result<Reply> {
        match conv.prompt()? {
            "slow" => tokio::time::sleep(Duration::from_secs(10)).await,
            prompt @ ("ask" | "large question") => {
                return Ok(Reply {
                    needs_input: true,
                    ..Reply::text(if prompt == "large question" {
                        "x".repeat(500 * 1024)
                    } else {
                        "Which color?".into()
                    })?
                })
            }
            "fail" => anyhow::bail!("private diagnostics"),
            _ => {}
        }
        Reply::text(format!("{} turns: {}", conv.messages.len(), conv.prompt()?))
    }
}
async fn setup(v: Version) -> Result<(a2a::Hosted, Remote)> {
    let server = a2a::serve("test".into(), "Test".into(), Arc::new(Example), 0, None).await?;
    let client = Remote::new(transport::client()?, &server.url, v, None)?;
    Ok((server, client))
}

#[tokio::test]
async fn discover_send_resume_and_follow_up() -> Result<()> {
    for v in [Version::V03, Version::V1] {
        let (_server, client) = setup(v).await?;
        let card = client.discover().await?;
        assert_eq!(card["name"], "test");
        assert_eq!(card["capabilities"]["streaming"], true);
        let first = a2a::reply(&client.send("ask", &Thread::default(), true).await?)?;
        assert!(first.needs_input);
        assert_eq!(first.text, "Which color?");
        let id = first.remote.task_id.as_ref().unwrap();
        let wrong = Thread {
            context_id: Some("different".into()),
            ..first.remote.clone()
        };
        assert!(client.send("wrong", &wrong, true).await.is_err());
        let second = a2a::reply(&client.send("blue", &first.remote, true).await?)?;
        assert_eq!(second.text, "3 turns: blue");
        assert_eq!(second.remote.context_id, first.remote.context_id);
        assert_eq!(second.remote.task_id, None);
        assert_eq!(a2a::state(&client.get(id).await?), "completed");
        assert!(client.send("again", &first.remote, true).await.is_err());
        assert!(client.cancel(id).await.is_err());
        let third = a2a::reply(&client.send("again", &second.remote, true).await?)?;
        assert_eq!(third.text, "5 turns: again");
        if v == Version::V1 {
            assert_eq!(
                client
                    .list(first.remote.context_id.as_deref(), None)
                    .await?["totalSize"],
                2
            );
        }
    }
    Ok(())
}

#[tokio::test]
async fn invalid_continuation_does_not_consume_the_pending_task() -> Result<()> {
    for v in [Version::V03, Version::V1] {
        let (_server, client) = setup(v).await?;
        let first = a2a::reply(
            &client
                .send("large question", &Thread::default(), true)
                .await?,
        )?;
        let id = first.remote.task_id.as_deref().unwrap();
        // The request fits the HTTP limit, but this continuation would put the
        // whole conversation over 512 KiB. A shorter response must still work.
        assert!(client
            .send(&"a".repeat(16 * 1024), &first.remote, true)
            .await
            .is_err());
        assert_eq!(a2a::state(&client.get(id).await?), "input-required");
        let next = a2a::reply(&client.send("blue", &first.remote, true).await?)?;
        assert_eq!(next.text, "3 turns: blue");
    }
    Ok(())
}

#[tokio::test]
async fn poll_stream_and_cancel() -> Result<()> {
    for v in [Version::V03, Version::V1] {
        let (_server, client) = setup(v).await?;
        let task = client.send("slow", &Thread::default(), false).await?;
        let id = a2a::unwrap_response(&task)["id"].as_str().unwrap();
        assert_eq!(a2a::state(&client.get(id).await?), "working");
        assert_eq!(a2a::state(&client.cancel(id).await?), "canceled");
        assert_eq!(a2a::state(&client.get(id).await?), "canceled");
        let task = client.send("done", &Thread::default(), false).await?;
        assert_eq!(a2a::reply(&client.wait(task).await?)?.text, "1 turns: done");
        let mut events = Vec::new();
        client
            .stream("test", &Thread::default(), |v| events.push(v))
            .await?;
        assert_eq!(events.len(), 3);
        assert!(events[1].to_string().contains("1 turns: test"));
        assert!(events[2].to_string().to_lowercase().contains("completed"));
        let failed = client.send("fail", &Thread::default(), true).await?;
        assert!(!failed.to_string().contains("private"));
        assert!(a2a::reply(&failed).is_err());
    }
    Ok(())
}
#[tokio::test]
async fn duplicate_request_and_browser_rejection() -> Result<()> {
    let (server, _) = setup(Version::V03).await?;
    let http = transport::client()?;
    let mut payload = json!({"jsonrpc":"2.0","id":3,"method":"message/send","params":{"message":{
        "role":"user","messageId":"repeat","parts":[{"kind":"text","text":"test"}]},"configuration":{"blocking":true}}});
    let send = |v: &Value| http.post(&server.url).json(v);
    let first = transport::json(send(&payload)).await?;
    assert_eq!(first["result"]["status"]["state"], "completed");
    let again = transport::json(send(&payload)).await?;
    assert_eq!(first, again);
    payload["params"]["message"]["parts"][0]["text"] = json!("changed");
    assert_eq!(
        transport::json(send(&payload)).await?["error"]["code"],
        -32602
    );
    assert_eq!(
        send(&payload)
            .header("origin", "https://example.org")
            .send()
            .await?
            .status(),
        403
    );
    assert_eq!(
        send(&payload)
            .header("host", "example.org")
            .send()
            .await?
            .status(),
        403
    );
    assert_eq!(
        transport::json(send(&payload).header("A2A-Version", "99.0")).await?["error"]["code"],
        -32009
    );
    Ok(())
}
#[tokio::test]
async fn private_agent_requires_bearer() -> Result<()> {
    let server = a2a::serve(
        "private".into(),
        "Test".into(),
        Arc::new(Example),
        0,
        Some("example".into()),
    )
    .await?;
    let http = transport::client()?;
    let call = || {
        http.post(&server.url)
            .json(&json!({"jsonrpc":"2.0","id":1,"method":"tasks/get","params":{"id":"a"}}))
    };
    assert_eq!(call().send().await?.status(), 401);
    assert_eq!(call().bearer_auth("wrong").send().await?.status(), 401);
    assert_eq!(
        transport::json(call().bearer_auth("example")).await?["error"]["code"],
        -32001
    );
    Ok(())
}
