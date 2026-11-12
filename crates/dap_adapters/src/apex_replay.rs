use anyhow::{Result, bail};
use async_trait::async_trait;
use collections::HashMap;
use dap::{StartDebuggingRequestArguments, adapters::DebugTaskDefinition};
use gpui::AsyncApp;
use std::{ffi::OsStr, path::PathBuf};
use task::{DebugScenario, ZedDebugConfig};

use crate::*;

const BINARY_NAME: &str = "apex_replay_dap";

#[derive(Default)]
pub(crate) struct ApexReplayDebugAdapter;

impl ApexReplayDebugAdapter {
    pub(crate) const ADAPTER_NAME: &'static str = "ApexReplay";
}

fn sibling_binary() -> Option<PathBuf> {
    let candidate = std::env::current_exe().ok()?.parent()?.join(BINARY_NAME);
    candidate.is_file().then_some(candidate)
}

#[async_trait(?Send)]
impl DebugAdapter for ApexReplayDebugAdapter {
    fn name(&self) -> DebugAdapterName {
        DebugAdapterName(Self::ADAPTER_NAME.into())
    }

    async fn config_from_zed_format(&self, _: ZedDebugConfig) -> Result<DebugScenario> {
        bail!("ApexReplay replays an Apex debug log: start it with Debug in the Apex Tests menu")
    }

    fn dap_schema(&self) -> serde_json::Value {
        json!({
            "type": "object",
            "required": ["request", "logFile"],
            "properties": {
                "request": {
                    "type": "string",
                    "enum": ["launch"],
                    "description": "Replays a log; attaching is not supported"
                },
                "logFile": {
                    "type": "string",
                    "description": "Path of the Apex debug log to replay"
                },
                "sources": {
                    "type": "object",
                    "description": "Maps a class name (or __sfdc_trigger/Name) to the file shown for its frames",
                    "additionalProperties": { "type": "string" }
                },
                "stopOnEntry": {
                    "type": "boolean",
                    "description": "Stop on the first executed line instead of the first breakpoint",
                    "default": false
                }
            }
        })
    }

    async fn get_binary(
        &self,
        delegate: &Arc<dyn DapDelegate>,
        config: &DebugTaskDefinition,
        user_installed_path: Option<PathBuf>,
        user_args: Option<Vec<String>>,
        user_env: Option<HashMap<String, String>>,
        _: &mut AsyncApp,
    ) -> Result<DebugAdapterBinary> {
        let command = match user_installed_path
            .filter(|path| path.exists())
            .or_else(sibling_binary)
        {
            Some(path) => path,
            None => match delegate.which(OsStr::new(BINARY_NAME)).await {
                Some(path) => path,
                None => bail!("Could not find {BINARY_NAME} next to Zed or in PATH"),
            },
        };
        let mut envs = delegate.shell_env().await;
        envs.extend(user_env.unwrap_or_default());
        Ok(DebugAdapterBinary {
            command: Some(command.to_string_lossy().into_owned()),
            arguments: user_args.unwrap_or_default(),
            envs,
            cwd: Some(delegate.worktree_root_path().to_path_buf()),
            connection: None,
            request_args: StartDebuggingRequestArguments {
                request: self.request_kind(&config.config).await?,
                configuration: config.config.clone(),
            },
        })
    }
}
