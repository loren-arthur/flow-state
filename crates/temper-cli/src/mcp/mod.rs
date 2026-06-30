use anyhow::Result;

pub async fn run(port: Option<u16>, enable_graph: bool, data_dir: Option<String>) -> Result<()> {
    // Graph mode is on when `--graph` is passed or a `--data` dir is given.
    // When enabled without an explicit `--data`, default to `.flow/`.
    let graph_data_dir = match (enable_graph, data_dir) {
        (_, Some(dir)) => Some(dir.into()),
        (true, None) => Some(".flow/".into()),
        (false, None) => None,
    };
    temper_mcp::run_stdio_server(temper_mcp::McpConfig {
        temper_port: port,
        temper_url: None,
        agent_id: None,
        agent_type: None,
        session_id: None,
        api_key: None,
        graph_data_dir,
    })
    .await
}
