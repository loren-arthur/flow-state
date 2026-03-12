use anyhow::Result;

pub async fn run(port: Option<u16>, enable_graph: bool, data_dir: Option<String>) -> Result<()> {
    temper_mcp::run_stdio_server(temper_mcp::McpConfig {
        temper_port: port,
        temper_url: None,
        agent_id: None,
        agent_type: None,
        session_id: None,
        api_key: None,
        graph_data_dir: data_dir.map(|d| d.into()),
    })
    .await
}
