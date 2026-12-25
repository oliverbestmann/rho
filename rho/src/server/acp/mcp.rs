//! MCP servers from the client (Zed sends its context servers with
//! `session/new`, `session/load` and `session/resume`), handed to the `Mcp`
//! extension as `ClientMcpServers` in the `mcps` config format.

use agent_client_protocol::v1::schema::McpServer;
use serde_json::{Map, Value, json};

use crate::engine::extension::{ClientMcpServers, Context};

/// Replaces the session's client servers with `servers`. The `Mcp`
/// extension applies them before the next prompt. SSE servers are not
/// offered in `initialize`, so they do not come. None keeps those of
/// another client: the web client never sends any.
pub(super) fn set(ctx: &Context, servers: Vec<McpServer>) {
    if servers.is_empty() {
        return;
    }
    let pairs = |p: Vec<(String, String)>| -> Map<String, Value> {
        p.into_iter().map(|(k, v)| (k, v.into())).collect()
    };
    let servers = servers.into_iter().filter_map(|s| match s {
        McpServer::Http(h) => {
            let headers = pairs(h.headers.into_iter().map(|h| (h.name, h.value)).collect());
            Some((
                h.name,
                json!({"type": "http", "url": h.url, "headers": headers}),
            ))
        }
        McpServer::Stdio(s) => {
            let env = pairs(s.env.into_iter().map(|e| (e.name, e.value)).collect());
            let config = json!({"type": "stdio", "command": s.command, "args": s.args, "env": env});
            Some((s.name, config))
        }
        _ => None,
    });
    *ctx.state::<ClientMcpServers>().0.lock().unwrap() = servers.collect();
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use agent_client_protocol::v1::schema::{
        EnvVariable, HttpHeader, McpServerHttp, McpServerStdio,
    };

    use super::*;

    #[test]
    fn converts_to_the_config_format() {
        let ctx = Context::new(
            crate::store::SessionId::new("s"),
            "/tmp",
            Arc::new(crate::engine::extension::NoFrontend),
            Default::default(),
        );
        set(
            &ctx,
            vec![
                McpServer::Http(
                    McpServerHttp::new("h", "https://x/mcp")
                        .headers(vec![HttpHeader::new("Authorization", "Bearer t")]),
                ),
                McpServer::Stdio(
                    McpServerStdio::new("s", "/bin/srv")
                        .args(vec!["-v".into()])
                        .env(vec![EnvVariable::new("K", "V")]),
                ),
            ],
        );
        set(&ctx, vec![]);
        let got = ctx.state::<ClientMcpServers>().0.lock().unwrap().clone();
        assert_eq!(
            Value::Object(got),
            json!({
                "h": {"type": "http", "url": "https://x/mcp", "headers": {"Authorization": "Bearer t"}},
                "s": {"type": "stdio", "command": "/bin/srv", "args": ["-v"], "env": {"K": "V"}},
            })
        );
    }
}
